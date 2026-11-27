//! The C interface to libexpectb, declared for C and C++ in
//! `include/expectb.h`.
//!
//! A program parses a script once, with eb_script_parse(), and runs it as
//! often as it likes, each time on an I/O object written as on expectb's
//! command line, with eb_run(). Errors are reported by return values, and
//! eb_error() gives the message of the latest one on the calling thread.
//!
//! No Rust panic unwinds into C: every function catches one and reports
//! it as an error.

#![allow(non_camel_case_types)]

use libexpectb::alloc::MemAlloc;
use libexpectb::parse::{
    compile_with_options, CompileOptions, Overrides, DEFAULT_MAX_MATCH_MEMORY,
};
use libexpectb::value::Value;
use libexpectb::{cmd::Cmds, Ending, Expectb, RunOptions, DEFAULT_MATCH_MAX};
use std::cell::RefCell;
use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_double, c_int};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::time::Duration;

/// The script succeeded
pub const EB_OK: c_int = 0;
/// The script ran `exit failure`
pub const EB_FAILURE: c_int = 1;
/// Something went wrong; eb_error() says what
pub const EB_ERROR: c_int = -1;

thread_local! {
    /// The message of the latest error on this thread
    static LAST_ERROR: RefCell<CString> = RefCell::new(CString::default());
}

/// Record an error's message for eb_error().
///
/// # Arguments
///
/// * `message` - The message
fn set_error(message: &str) {
    let message =
        CString::new(message.replace('\0', "\\0")).unwrap_or_default();
    LAST_ERROR.with(|last| *last.borrow_mut() = message);
}

/// Run a function, turning a panic into an error, so that no panic
/// unwinds into C.
///
/// # Arguments
///
/// * `failed` - What to return if it panics
/// * `f`      - The function
///
/// # Returns
///
/// What the function returns, or `failed`.
fn guard<T>(failed: T, f: impl FnOnce() -> T) -> T {
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(value) => value,
        Err(panic) => {
            let what = panic
                .downcast_ref::<&str>()
                .map(|s| s.to_string())
                .or_else(|| panic.downcast_ref::<String>().cloned())
                .unwrap_or_default();
            set_error(&format!("internal error: {}", what));
            failed
        }
    }
}

/// Turn a C string into a Rust one.
///
/// # Arguments
///
/// * `s`    - The C string
/// * `what` - What it is, for the error message
///
/// # Returns
///
/// The string, or None, with the error set, if it is NULL or not UTF-8.
///
/// # Safety
///
/// `s` must be NULL or point to a NUL-terminated string.
unsafe fn string<'a>(s: *const c_char, what: &str) -> Option<&'a str> {
    if s.is_null() {
        set_error(&format!("{} is NULL", what));
        return None;
    }
    match CStr::from_ptr(s).to_str() {
        Ok(s) => Some(s),
        Err(_) => {
            set_error(&format!("{} isn't UTF-8", what));
            None
        }
    }
}

/// The settings for running a script, which a program sets as expectb's
/// command line options do.
#[repr(C)]
pub struct eb_options {
    /// The size of a read, or 0 for the I/O object's default, as -m
    pub read_size: usize,
    /// The seconds one expect or match waits, or a negative number to wait
    /// forever, as -t
    pub timeout: c_double,
    /// The most reads one expect or match may issue, or a negative number
    /// for no limit, as -r
    pub max_retries: i64,
    /// Non-zero to copy what is read to standard output, as log_user 1
    pub log_user: c_int,
    /// Non-zero to print each command on standard error as it runs, as -v
    pub verbose: c_int,
    /// Non-zero to connect the terminal to the I/O object once a script
    /// has run to its end, as --interact
    pub interact: c_int,
    /// When memory may be allocated: EB_MEM_ALLOC_ANY, or
    /// EB_MEM_ALLOC_PARSING_ONLY, as --mem-alloc=parsing-only, under which
    /// a script whose commands or I/O object would allocate while it runs
    /// is refused; the run itself isn't checked
    pub mem_alloc: c_int,
    /// The most an expect or match keeps of what came, unless it gives
    /// its own max, or a negative number for no limit, as --match-max
    pub match_max: i64,
    /// The longest line expect_tty and expect_tty_secret take, unless
    /// they give their own max, or a negative number for no limit, as
    /// --expect-tty-max
    pub expect_tty_max: i64,
}

/// Memory may be allocated at any time
pub const EB_MEM_ALLOC_ANY: c_int = 0;
/// Memory may only be allocated until the script starts running
pub const EB_MEM_ALLOC_PARSING_ONLY: c_int = 1;

// What an eb_value holds, the eb_value_kind of the header: one of the
// kinds of value a variable a script sets itself can hold, but a pattern.
// They are numbers, not a Rust enum, as C may give any int.

/// Bytes, in bytes and len
pub const EB_VALUE_BYTES: c_int = 0;
/// A number, in number
pub const EB_VALUE_NUMBER: c_int = 1;
/// No value, as `none`
pub const EB_VALUE_NONE: c_int = 2;
/// Nothing matched, after the bytes in bytes and len, as `nomatch`
pub const EB_VALUE_NOMATCH: c_int = 3;
/// The time ran out, after the bytes in bytes and len, as `timeout`
pub const EB_VALUE_TIMEOUT: c_int = 4;
/// The input ended, after the bytes in bytes and len, as `eof`
pub const EB_VALUE_EOF: c_int = 5;

/// A value, as a variable of a script holds.
#[repr(C)]
pub struct eb_value {
    /// What it holds, an EB_VALUE_ kind
    pub kind: c_int,
    /// Its bytes, for the kinds that have them; may be NULL if len is 0
    pub bytes: *const u8,
    /// The number of bytes
    pub len: usize,
    /// Its number, for EB_VALUE_NUMBER
    pub number: c_double,
}

/// A variable a script starts with.
#[repr(C)]
pub struct eb_variable {
    /// Its name, which the script writes with a `$` in front; the `$`
    /// may be given or not
    pub name: *const c_char,
    /// The value it starts with
    pub value: eb_value,
}

/// Turn a C value into a Rust one.
///
/// # Arguments
///
/// * `value` - The value
///
/// # Returns
///
/// The value, or None, with the error set, if its kind isn't one, or its
/// bytes are NULL but their length isn't 0.
///
/// # Safety
///
/// `value.bytes` must be NULL or point to `value.len` bytes.
unsafe fn value(value: &eb_value) -> Option<Value> {
    let bytes = || -> Option<Vec<u8>> {
        match (value.bytes.is_null(), value.len) {
            (true, 0) => Some(Vec::new()),
            (true, _) => {
                set_error("a variable's bytes are NULL");
                None
            }
            (false, len) => {
                Some(std::slice::from_raw_parts(value.bytes, len).to_vec())
            }
        }
    };
    Some(match value.kind {
        EB_VALUE_BYTES => Value::Bytes(bytes()?),
        EB_VALUE_NUMBER => Value::Number(value.number),
        EB_VALUE_NONE => Value::NoneValue,
        EB_VALUE_NOMATCH => Value::NoMatch(bytes()?),
        EB_VALUE_TIMEOUT => Value::Timeout(bytes()?),
        EB_VALUE_EOF => Value::Eof(bytes()?),
        kind => {
            set_error(&format!("{} isn't a kind of value", kind));
            return None;
        }
    })
}

/// Set options to their defaults, which are expectb's, and expect(1)'s:
/// the I/O object's read size, a ten-second timeout, no limit on reads,
/// log_user on, no trace or interactive session, 2000 bytes kept of what
/// came and no limit on a line typed.
///
/// # Safety
///
/// `options` must point to an eb_options.
#[no_mangle]
pub unsafe extern "C" fn eb_options_init(options: *mut eb_options) {
    if let Some(options) = options.as_mut() {
        *options = eb_options {
            read_size: 0,
            timeout: 10.0,
            max_retries: -1,
            log_user: 1,
            verbose: 0,
            interact: 0,
            mem_alloc: EB_MEM_ALLOC_ANY,
            match_max: DEFAULT_MATCH_MAX as i64,
            expect_tty_max: -1,
        };
    }
}

/// A parsed script, ready to run any number of times.
pub struct eb_script {
    /// The commands
    cmds: Cmds,
    /// The memory the matcher needs for them, in bytes
    match_memory: u64,
    /// The warnings parsing it gave, one to a line
    warnings: CString,
}

/// Overriding a name is allowed without a word
pub const EB_OVERRIDES_ALLOW: c_int = 0;
/// Overriding a name gives a warning
pub const EB_OVERRIDES_WARN: c_int = 1;
/// Overriding a name is an error
pub const EB_OVERRIDES_ERROR: c_int = 2;

/// How to parse a script.
#[repr(C)]
pub struct eb_parse_options {
    /// The most memory, in bytes, its expect and match commands may use:
    /// 0 for expectb's default, or a negative number for no limit
    pub max_match_memory: i64,
    /// What to do when a name is bound in a block inside one where it is
    /// already bound, overriding it: an EB_OVERRIDES_ value
    pub overrides: c_int,
}

/// Set parse options to their defaults: expectb's limit on the matcher's
/// memory, and overriding allowed.
///
/// # Safety
///
/// `options` must point to an eb_parse_options.
#[no_mangle]
pub unsafe extern "C" fn eb_parse_options_init(options: *mut eb_parse_options) {
    if let Some(options) = options.as_mut() {
        *options = eb_parse_options {
            max_match_memory: 0,
            overrides: EB_OVERRIDES_ALLOW,
        };
    }
}

/// Turn C parse options into Rust ones.
///
/// # Arguments
///
/// * `options` - The options
///
/// # Returns
///
/// The options, or None, with the error set, if overrides isn't one.
fn compile_options(options: &eb_parse_options) -> Option<CompileOptions> {
    let overrides = match options.overrides {
        EB_OVERRIDES_ALLOW => Overrides::Allow,
        EB_OVERRIDES_WARN => Overrides::Warn,
        EB_OVERRIDES_ERROR => Overrides::Error,
        n => {
            set_error(&format!("{} isn't an overrides setting", n));
            return None;
        }
    };
    Some(CompileOptions {
        max_match_memory: match options.max_match_memory {
            0 => Some(DEFAULT_MAX_MATCH_MEMORY),
            n if n < 0 => None,
            n => Some(n as u64),
        },
        overrides,
    })
}

/// Parse a script.
///
/// # Safety
///
/// `text` must be a NUL-terminated string.
#[no_mangle]
pub unsafe extern "C" fn eb_script_parse(
    text: *const c_char,
    max_match_memory: i64,
) -> *mut eb_script {
    let options = eb_parse_options {
        max_match_memory,
        overrides: EB_OVERRIDES_ALLOW,
    };
    eb_script_parse_with(text, &options, std::ptr::null(), 0)
}

/// Parse a script, with options, that starts with variables already set.
///
/// # Safety
///
/// `text` must be a NUL-terminated string, `options` NULL or point to
/// eb_parse_options, and `variables` NULL or point to `count` variables,
/// each with a NUL-terminated name and bytes as its len says.
#[no_mangle]
pub unsafe extern "C" fn eb_script_parse_with(
    text: *const c_char,
    options: *const eb_parse_options,
    variables: *const eb_variable,
    count: usize,
) -> *mut eb_script {
    guard(std::ptr::null_mut(), || {
        let text = match string(text, "the script") {
            Some(text) => text,
            None => return std::ptr::null_mut(),
        };
        let defaults = eb_parse_options {
            max_match_memory: 0,
            overrides: EB_OVERRIDES_ALLOW,
        };
        let options =
            match compile_options(options.as_ref().unwrap_or(&defaults)) {
                Some(options) => options,
                None => return std::ptr::null_mut(),
            };
        if variables.is_null() && count != 0 {
            set_error("the variables are NULL");
            return std::ptr::null_mut();
        }
        let mut list = Vec::with_capacity(count);
        for i in 0..count {
            let variable = &*variables.add(i);
            let name = match string(variable.name, "a variable's name") {
                Some(name) => name,
                None => return std::ptr::null_mut(),
            };
            match value(&variable.value) {
                Some(v) => list.push((name, v)),
                None => return std::ptr::null_mut(),
            }
        }
        match compile_with_options(text, &options, &list) {
            Ok(compiled) => Box::into_raw(Box::new(eb_script {
                cmds: compiled.cmds,
                match_memory: compiled.budget.bytes(),
                // Messages are made from the script's text, which has no NUL
                warnings: CString::new(compiled.warnings.join("\n"))
                    .unwrap_or_default(),
            })),
            Err(e) => {
                set_error(&e.to_string());
                std::ptr::null_mut()
            }
        }
    })
}

/// Give the memory a script's matching needs.
///
/// # Safety
///
/// `script` must be a script from eb_script_parse().
#[no_mangle]
pub unsafe extern "C" fn eb_script_match_memory(
    script: *const eb_script,
) -> u64 {
    script.as_ref().map_or(0, |script| script.match_memory)
}

/// Give the warnings parsing a script gave.
///
/// # Safety
///
/// `script` must be a script from eb_script_parse().
#[no_mangle]
pub unsafe extern "C" fn eb_script_warnings(
    script: *const eb_script,
) -> *const c_char {
    match script.as_ref() {
        Some(script) => script.warnings.as_ptr(),
        None => c"".as_ptr(),
    }
}

/// Free a script.
///
/// # Safety
///
/// `script` must be NULL or a script from eb_script_parse() that hasn't
/// been freed.
#[no_mangle]
pub unsafe extern "C" fn eb_script_free(script: *mut eb_script) {
    if !script.is_null() {
        drop(Box::from_raw(script));
    }
}

/// Run a script on an I/O object.
///
/// # Safety
///
/// `script` must be from eb_script_parse(), `io` a NUL-terminated string,
/// `args` an array of `nargs` NUL-terminated strings (NULL if `nargs` is
/// 0), and `options` NULL or an eb_options.
#[no_mangle]
pub unsafe extern "C" fn eb_run(
    script: *const eb_script,
    io: *const c_char,
    args: *const *const c_char,
    nargs: usize,
    options: *const eb_options,
) -> c_int {
    guard(EB_ERROR, || {
        let script = match script.as_ref() {
            Some(script) => script,
            None => {
                set_error("the script is NULL");
                return EB_ERROR;
            }
        };
        let io = match string(io, "the I/O type") {
            Some(io) => io,
            None => return EB_ERROR,
        };
        let mut io_args = Vec::with_capacity(nargs);
        for i in 0..nargs {
            match string(*args.add(i), "an I/O argument") {
                Some(arg) => io_args.push(arg),
                None => return EB_ERROR,
            }
        }
        let mut defaults = std::mem::MaybeUninit::<eb_options>::uninit();
        let options = match options.as_ref() {
            Some(options) => options,
            None => {
                eb_options_init(defaults.as_mut_ptr());
                defaults.assume_init_ref()
            }
        };
        match run(script, io, &io_args, options) {
            Ok(true) => EB_OK,
            Ok(false) => EB_FAILURE,
            Err(message) => {
                set_error(&message);
                EB_ERROR
            }
        }
    })
}

/// Run a script, once its arguments are Rust's.
///
/// # Arguments
///
/// * `script`  - The script
/// * `io`      - The I/O type and its attributes
/// * `args`    - The I/O object's arguments
/// * `options` - The settings
///
/// # Returns
///
/// True if the script succeeded, false if it ran exit failure.
///
/// # Errors
///
/// Returns the message of what went wrong.
fn run(
    script: &eb_script,
    io: &str,
    args: &[&str],
    options: &eb_options,
) -> Result<bool, String> {
    let timeout = match options.timeout {
        t if t < 0.0 => None,
        t => Some(
            Duration::try_from_secs_f64(t)
                .ok()
                .filter(|d| !d.is_zero())
                .ok_or_else(|| format!("invalid timeout {}", t))?,
        ),
    };
    let max_retries = match options.max_retries {
        n if n < 0 => None,
        n => Some(u32::try_from(n).map_err(|_| "max_retries is too big")?),
    };
    let read_size = match options.read_size {
        0 => None,
        n => Some(n),
    };
    let io_object =
        libexpectb::io::open(io, args).map_err(|e| e.to_string())?;
    let mem_alloc = match options.mem_alloc {
        EB_MEM_ALLOC_ANY => MemAlloc::Any,
        EB_MEM_ALLOC_PARSING_ONLY => MemAlloc::ParsingOnly,
        n => return Err(format!("{} isn't a mem_alloc setting", n)),
    };
    let run_options = RunOptions {
        read_size,
        max_retries,
        timeout,
        verbose: (options.verbose != 0) as u8,
        log_user: options.log_user != 0,
        match_max: usize::try_from(options.match_max).ok(),
        expect_tty_max: usize::try_from(options.expect_tty_max).ok(),
        mem_alloc,
        // A C program doesn't install the counting allocator, so the run
        // isn't checked
        check_allocation: false,
    };
    let mut expectb =
        Expectb::new(io_object, script.cmds.clone(), &run_options)
            .map_err(|e| e.to_string())?;
    let ending = expectb.execute().map_err(|e| e.to_string())?;
    if options.interact != 0 && ending == Ending::Completed {
        expectb.interact().map_err(|e| e.to_string())?;
    }
    Ok(ending.success())
}

/// Give the message of the latest error on this thread.
///
/// # Returns
///
/// The message, valid until the next call on this thread that fails, or
/// an empty string if there has been no error.
#[no_mangle]
pub extern "C" fn eb_error() -> *const c_char {
    LAST_ERROR.with(|last| last.borrow().as_ptr())
}
