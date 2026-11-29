//! Counting the memory allocated, so that a run can be kept free of
//! allocation, as --mem-alloc=parsing-only asks, and memory reported.
//!
//! A program installs the counting allocator as its global allocator:
//!
//! ```ignore
//! #[global_allocator]
//! static ALLOCATOR: libexpectb::alloc::Counting = libexpectb::alloc::Counting;
//! ```
//!
//! It passes every request to the system allocator and counts what it
//! does on the thread that makes it. The counts are thread-local, with a
//! constant initialiser and no destructor, so keeping them allocates
//! nothing.
//!
//! Handling an error may allocate, as a message for it, though it is
//! better not to: what a failed call allocated is moved, with
//! handling_error(), into a count of its own, which
//! --mem-alloc=parsing-only allows, while every other allocation is
//! still refused, a call that succeeds included.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::atomic::{AtomicBool, Ordering};

/// When libexpectb may allocate memory.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum MemAlloc {
    /// At any time
    #[default]
    Any,
    /// Only until the script starts running: everything a run needs is
    /// allocated before its first command
    ParsingOnly,
}

/// What the counting allocator has counted on a thread.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Counts {
    /// The allocations made, reallocations included
    pub allocations: u64,
    /// The bytes they asked for
    pub bytes: u64,
    /// The frees made
    pub frees: u64,
    /// The bytes in use now
    pub in_use: u64,
    /// The most bytes ever in use at once
    pub peak: u64,
    /// The allocations made by calls that failed, while handling the
    /// error, which handling_error() moved out of `allocations`
    pub error_allocations: u64,
    /// The bytes they asked for, moved out of `bytes`
    pub error_bytes: u64,
}

impl Counts {
    /// No allocations at all.
    const ZERO: Counts = Counts {
        allocations: 0,
        bytes: 0,
        frees: 0,
        in_use: 0,
        peak: 0,
        error_allocations: 0,
        error_bytes: 0,
    };

    /// Record an allocation.
    ///
    /// # Arguments
    ///
    /// * `size` - Its size
    fn allocated(&mut self, size: usize) {
        self.allocations += 1;
        self.bytes += size as u64;
        self.in_use += size as u64;
        self.peak = self.peak.max(self.in_use);
    }

    /// Record a free.
    ///
    /// # Arguments
    ///
    /// * `size` - The size of what was freed
    fn freed(&mut self, size: usize) {
        self.frees += 1;
        self.in_use = self.in_use.saturating_sub(size as u64);
    }
}

thread_local! {
    /// The counts of the current thread
    static COUNTS: Cell<Counts> = const { Cell::new(Counts::ZERO) };
}

/// Set the first time the counting allocator is used, so that a program
/// can tell it is installed
static INSTALLED: AtomicBool = AtomicBool::new(false);

/// Change the current thread's counts.
///
/// # Arguments
///
/// * `change` - What to do to them
fn count(change: impl FnOnce(&mut Counts)) {
    INSTALLED.store(true, Ordering::Relaxed);
    // While the thread is being torn down there are no counts to keep
    let _ = COUNTS.try_with(|cell| {
        let mut counts = cell.get();
        change(&mut counts);
        cell.set(counts);
    });
}

/// A global allocator that passes every request to the system allocator
/// and counts it.
pub struct Counting;

// SAFETY: every request goes to the system allocator unchanged; counting
// only adds to thread-local numbers, which neither allocates nor panics
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let ptr = System.alloc(layout);
        if !ptr.is_null() {
            count(|c| c.allocated(layout.size()));
        }
        ptr
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        let ptr = System.alloc_zeroed(layout);
        if !ptr.is_null() {
            count(|c| c.allocated(layout.size()));
        }
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        System.dealloc(ptr, layout);
        count(|c| c.freed(layout.size()));
    }

    unsafe fn realloc(
        &self,
        ptr: *mut u8,
        layout: Layout,
        new_size: usize,
    ) -> *mut u8 {
        let new = System.realloc(ptr, layout, new_size);
        if !new.is_null() {
            count(|c| {
                c.freed(layout.size());
                c.allocated(new_size);
            });
        }
        new
    }
}

/// Give the current thread's counts, if the counting allocator is the
/// global allocator.
///
/// # Returns
///
/// The counts, or None if it isn't installed.
pub fn counts() -> Option<Counts> {
    match INSTALLED.load(Ordering::Relaxed) {
        true => Some(COUNTS.with(|cell| cell.get())),
        false => None,
    }
}

/// Run a call whose failure may allocate, as for a message saying why it
/// failed, and if it fails, count what it allocated as allocated while
/// handling an error, which --mem-alloc=parsing-only allows. If it
/// succeeds, what it allocated is counted as any other allocation is.
///
/// # Arguments
///
/// * `call` - The call
///
/// # Returns
///
/// What the call returned.
pub fn handling_error<T, E>(
    call: impl FnOnce() -> Result<T, E>,
) -> Result<T, E> {
    let before = counts();
    let result = call();
    if let (Err(_), Some(before)) = (&result, before) {
        count(|c| {
            let n = c.allocations.saturating_sub(before.allocations);
            let bytes = c.bytes.saturating_sub(before.bytes);
            c.allocations -= n;
            c.bytes -= bytes;
            c.error_allocations += n;
            c.error_bytes += bytes;
        });
    }
    result
}

/// Write a count of allocations as a report gives it: "none", or "48
/// bytes in 2 allocations".
///
/// # Arguments
///
/// * `f`           - Where to write
/// * `bytes`       - The bytes
/// * `allocations` - The allocations
///
/// # Errors
///
/// Returns an error if writing fails.
pub fn write_amount(
    f: &mut impl std::io::Write,
    bytes: u64,
    allocations: u64,
) -> std::io::Result<()> {
    match allocations {
        0 => write!(f, "none"),
        1 => write!(f, "{} bytes in 1 allocation", bytes),
        n => write!(f, "{} bytes in {} allocations", bytes, n),
    }
}

/// Write a report of the memory allocated, before a run and since it
/// started: "70412 bytes in 214 allocations before the run, none since;
/// 69800 bytes in use, at most 71020", with ", and 3 bytes in 1
/// allocation handling errors" after "since" if handling an error
/// allocated.
///
/// # Arguments
///
/// * `f`      - Where to write
/// * `start`  - The counts when the run started
/// * `now`    - The counts now
/// * `since`  - How to say "since the run started", as "since" or "while
///              it ran"
///
/// # Errors
///
/// Returns an error if writing fails.
pub fn write_report(
    f: &mut impl std::io::Write,
    start: &Counts,
    now: &Counts,
    since: &str,
) -> std::io::Result<()> {
    write_amount(f, start.bytes, start.allocations)?;
    write!(f, " before the run, ")?;
    write_amount(
        f,
        now.bytes - start.bytes,
        now.allocations - start.allocations,
    )?;
    write!(f, " {}", since)?;
    let errors = now.error_allocations - start.error_allocations;
    if errors > 0 {
        write!(f, ", and ")?;
        write_amount(f, now.error_bytes - start.error_bytes, errors)?;
        write!(f, " handling errors")?;
    }
    write!(f, "; {} bytes in use, at most {}", now.in_use, now.peak)
}
