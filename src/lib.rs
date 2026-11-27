//! Top level libexpectb command definitions

use crate::buffer::Buffer;
use crate::cmd::{Cmd, Cmds};
use crate::io::Io;
use crate::matcher::{Matcher, Outcome};
use crate::nfa::Program;
use nix::sys::time::TimeSpec;
use std::time::{Duration, Instant};
use thiserror::Error;

#[macro_use]
extern crate lalrpop_util;

lalrpop_mod!(
    #[allow(clippy::all)]
    pub parser
); // Synthesized by LALRPOP

pub mod alloc;
pub mod ask;
pub mod budget;
pub mod buffer;
pub mod cmd;
mod crc_presets;
pub mod debug;
pub mod fdio;
pub mod functions;
mod grammar_help;
pub mod interact;
pub mod io;
pub mod lexer;
pub mod matcher;
pub mod nfa;
pub mod parse;
pub mod parser_error;
pub mod parsing_error;
pub mod pattern;
pub mod resolve;
pub mod send;
pub mod socket;
pub mod value;

use crate::functions::Functions;
use crate::value::Value;
use std::fs::File;

/// The root structure of libexpectb: a script, the I/O object it runs on
/// and everything it needs to run, all allocated before it starts.
pub struct Expectb {
    /// Maximum number of reads a single expect or match command may
    /// issue, or None for no limit
    max_retries: Option<u32>,
    /// Maximum time a single expect or match command waits for input, or
    /// None to wait forever
    timeout: Option<TimeSpec>,
    /// If non-zero, print each command on stderr as it is executed
    verbose: u8,
    /// The I/O object the script runs on
    io: Box<dyn Io>,
    /// The script, shared so that running it doesn't copy it
    cmds: std::rc::Rc<Cmds>,
    /// When memory may be allocated
    mem_alloc: alloc::MemAlloc,
    /// True to check, under MemAlloc::ParsingOnly, that the run doesn't
    /// allocate; false if RunOptions::check_allocation is
    checked: bool,
    /// True while a checked run is running
    checking: bool,
    /// The counting allocator's counts when the run started, if it is
    /// installed
    run_start: Option<alloc::Counts>,
    /// Room for one read, holding the bytes not yet looked at
    buffer: Buffer,
    /// The matcher, with room for the script's largest program
    matcher: Matcher,
    /// True to copy everything read from the I/O object to standard
    /// output as it arrives, as expect(1)'s log_user 1 does
    log_user: bool,
    /// True for expect continue to keep the deadline of the command it
    /// continues, from config continue_timer
    keep_timer: bool,
    /// The value of each name the script binds, by slot
    values: Vec<Value>,
    /// The functions the script may call
    functions: Functions,
    /// The bytes consumed by the command matching now, kept when it
    /// captures what it matched
    capture: Vec<u8>,
    /// For each slot, a buffer its bytes are kept in while it holds a
    /// value that has none, such as a number, so that the next bytes it
    /// holds go in it rather than in a new one
    spare: Vec<Vec<u8>>,
    /// Where a value of several pieces is joined before it is stored
    scratch: Vec<u8>,
    /// True while a command that captures is matching
    capturing: bool,
    /// True if the last command cut short was cut short by the end of
    /// the input, not by the time or the reads running out
    last_eof: bool,
    /// True to match letters in the input as if they were lower case, as
    /// expect(1)'s -nocase does
    nocase: bool,
    /// The file the conversation is logged to, as expect(1)'s log_file
    /// does, and its path
    log_file: Option<(File, String)>,
    /// The longest line expect_tty and expect_tty_secret take, or None for no
    /// limit
    expect_tty_max: Option<usize>,
    /// The memory limit the script was parsed with, for config to give,
    /// or None for no limit
    max_match_memory: Option<u64>,
    /// A random number, for the pauses of sending like a person typing
    random: u64,
    /// What expect_before adds to each expect and match, if anything
    before: Option<std::rc::Rc<cmd::Extra>>,
    /// What expect_after adds to each expect and match, if anything
    after: Option<std::rc::Rc<cmd::Extra>>,
    /// The deadline of the last command, which expect continue keeps
    /// when config continue_timer is on
    last_deadline: Option<Instant>,
    /// The deadline the next command keeps, after expect continue with
    /// config continue_timer on
    carry_deadline: Option<Instant>,
    /// The bytes the last expect or match took in, when it kept them, as
    /// expect(1)'s $expect_out(buffer)
    last_received: Vec<u8>,
}

/// How to pace what is sent, as expect(1)'s send -s and send -h do. No
/// statement uses it yet: send slow and send human are to take a value of
/// several elements, which XTCE values will give.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pace {
    /// Send this many bytes at a time, with this pause between, as
    /// expect(1)'s send -s does with send_slow
    Slow(usize, Duration),
    /// Send like a person typing, as expect(1)'s send -h does with
    /// send_human
    Human(SendHuman),
}

/// How to send like a person typing: as expect(1)'s send_human variable,
/// an average pause between characters, one at word boundaries, how
/// variable they are, and the shortest and longest pause, all in seconds
/// but the variability.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SendHuman {
    /// The average pause between characters
    pub average: f64,
    /// The average pause after a space, between words
    pub word: f64,
    /// How variable pauses are: 0.1 is very, 10 hardly at all
    pub variability: f64,
    /// The shortest pause
    pub min: f64,
    /// The longest pause
    pub max: f64,
}

/// How to run a script: the settings expectb's command line options
/// give. Default gives expectb's defaults, which are expect(1)'s.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RunOptions {
    /// The size of a read, which is the size of the input buffer, or
    /// None for the I/O object's default, as -m
    pub read_size: Option<usize>,
    /// The most reads one expect or match may issue, or None for no
    /// limit, as -r
    pub max_retries: Option<u32>,
    /// The longest one expect or match waits for input, or None to wait
    /// forever, as -t
    pub timeout: Option<Duration>,
    /// Non-zero to print each command on standard error as it runs, as
    /// -v
    pub verbose: u8,
    /// True to copy what is read to standard output as it arrives, as
    /// log_user 1, which the script may change
    pub log_user: bool,
    /// The longest line expect_tty and expect_tty_secret take, or None
    /// for no limit, as --expect-tty-max
    pub expect_tty_max: Option<usize>,
    /// When memory may be allocated, as --mem-alloc
    pub mem_alloc: alloc::MemAlloc,
    /// True, under MemAlloc::ParsingOnly, to check the run against the
    /// counts of alloc::Counting, which must then be the global
    /// allocator; false for a program that doesn't install it, whose
    /// commands and I/O object are still checked before the run
    pub check_allocation: bool,
}

impl Default for RunOptions {
    /// Give expectb's defaults: the I/O object's read size, no limit on
    /// reads, a ten-second timeout, no trace, log_user on, no limit on a
    /// line typed, and memory allocated at any time, checked.
    fn default() -> RunOptions {
        RunOptions {
            read_size: None,
            max_retries: None,
            timeout: Some(Duration::from_secs(10)),
            verbose: 0,
            log_user: true,
            expect_tty_max: None,
            mem_alloc: alloc::MemAlloc::Any,
            check_allocation: true,
        }
    }
}

/// The kinds of value that hold bytes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BytesKind {
    /// Bytes, as matched
    Bytes,
    /// Nothing matched
    NoMatch,
    /// The time, or the reads, ran out
    Timeout,
    /// The input ended
    Eof,
}

impl BytesKind {
    /// Make a value of this kind.
    ///
    /// # Arguments
    ///
    /// * `bytes` - Its bytes
    ///
    /// # Returns
    ///
    /// The value.
    pub fn wrap(self, bytes: Vec<u8>) -> Value {
        match self {
            BytesKind::Bytes => Value::Bytes(bytes),
            BytesKind::NoMatch => Value::NoMatch(bytes),
            BytesKind::Timeout => Value::Timeout(bytes),
            BytesKind::Eof => Value::Eof(bytes),
        }
    }

    /// Give the kind of a value, if it holds bytes.
    ///
    /// # Arguments
    ///
    /// * `value` - The value
    ///
    /// # Returns
    ///
    /// The kind, or None.
    pub fn of(value: &Value) -> Option<BytesKind> {
        match value {
            Value::Bytes(_) => Some(BytesKind::Bytes),
            Value::NoMatch(_) => Some(BytesKind::NoMatch),
            Value::Timeout(_) => Some(BytesKind::Timeout),
            Value::Eof(_) => Some(BytesKind::Eof),
            _ => None,
        }
    }
}

/// How a script's run ended, when no command failed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Ending {
    /// It ran to its end, or left it with a break outside any loop
    Completed,
    /// An exit statement ended it, with this status
    Exited(cmd::ExitStatus),
}

impl Ending {
    /// Say whether the run succeeded: it completed, or exited with
    /// success.
    ///
    /// # Returns
    ///
    /// True if it succeeded.
    pub fn success(&self) -> bool {
        *self != Ending::Exited(cmd::ExitStatus::Failure)
    }
}

/// Give this machine's host name, for config host when the I/O object
/// isn't on a network.
///
/// # Returns
///
/// The name, if it can be had.
fn this_host() -> Option<String> {
    let mut buf = [0u8; 256];
    nix::unistd::gethostname(&mut buf)
        .ok()
        .and_then(|name| name.to_str().ok().map(String::from))
}

/// Give the login name of the user running the script, for config user:
/// from the password database, or else from $USER.
///
/// # Returns
///
/// The name, if it can be had.
fn this_user() -> Option<String> {
    nix::unistd::User::from_uid(nix::unistd::getuid())
        .ok()
        .flatten()
        .map(|user| user.name)
        .or_else(|| std::env::var("USER").ok())
}

/// Copy bytes read from the I/O object to standard output, for log_user.
/// A failure to write is ignored, as expect(1) ignores it: the log isn't
/// part of the conversation.
///
/// # Arguments
///
/// * `bytes` - The bytes read
fn log_received(bytes: &[u8]) {
    use std::io::Write;
    let mut stdout = std::io::stdout();
    let _ = stdout.write_all(bytes);
    let _ = stdout.flush();
}

impl Expectb {
    /// Make everything needed to run a script, so that nothing more is
    /// allocated for input or matching while it runs.
    ///
    /// # Arguments
    ///
    /// * `io`      - The I/O object to run the script on
    /// * `cmds`    - The script
    /// * `options` - How to run it
    ///
    /// # Returns
    ///
    /// The structure, ready for execute().
    ///
    /// # Errors
    ///
    /// Returns `CantKeepParsingOnly`, under MemAlloc::ParsingOnly, naming
    /// the I/O object and each command, with its line, that would allocate
    /// while the script runs.
    pub fn new(
        io: Box<dyn Io>,
        cmds: Cmds,
        options: &RunOptions,
    ) -> Result<Expectb, ExpectbExecutorError> {
        let mut expectb = Expectb::make(
            options.read_size,
            options.max_retries,
            options.timeout.map(TimeSpec::from),
            options.verbose,
            io,
            cmds,
        );
        expectb.log_user = options.log_user;
        expectb.expect_tty_max = options.expect_tty_max;
        expectb.max_match_memory = expectb.cmds.match_limit();
        expectb.checked = options.check_allocation;
        expectb.apply_mem_alloc(options.mem_alloc)?;
        Ok(expectb)
    }

    /// Make the structure, allocating what the run needs.
    ///
    /// # Arguments
    ///
    /// As new(), without the policy.
    ///
    /// # Returns
    ///
    /// The structure, which may allocate at any time.
    fn make(
        read_size: Option<usize>,
        max_retries: Option<u32>,
        timeout: Option<TimeSpec>,
        verbose: u8,
        io: Box<dyn Io>,
        cmds: Cmds,
    ) -> Expectb {
        let read_size = read_size.unwrap_or_else(|| io.default_read_size());
        let matcher = Matcher::new(&cmds.match_sizing());
        let slots = cmds.slots();
        let mut values = vec![Value::NoneValue; slots];
        for (slot, value) in cmds.initial() {
            values[*slot] = value.clone();
        }
        Expectb {
            max_retries,
            timeout,
            verbose,
            io,
            cmds: std::rc::Rc::new(cmds),
            mem_alloc: alloc::MemAlloc::Any,
            checked: true,
            checking: false,
            run_start: None,
            buffer: Buffer::new(read_size),
            matcher,
            log_user: false,
            keep_timer: false,
            values,
            functions: Functions::builtin(),
            capture: Vec::new(),
            spare: vec![Vec::new(); slots],
            scratch: Vec::new(),
            capturing: false,
            last_eof: false,
            nocase: false,
            log_file: None,
            expect_tty_max: None,
            max_match_memory: None,
            before: None,
            after: None,
            last_deadline: None,
            carry_deadline: None,
            last_received: Vec::new(),
            random: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(1, |d| d.as_nanos() as u64 | 1),
        }
    }

    /// Keep to when memory may be allocated, as --mem-alloc says. Under
    /// MemAlloc::ParsingOnly, every command and the I/O object must run
    /// without allocating, and what they need is allocated now.
    ///
    /// # Arguments
    ///
    /// * `policy` - When memory may be allocated
    ///
    /// # Errors
    ///
    /// Returns `CantKeepParsingOnly`, naming the I/O object and each
    /// command, with its line, that would allocate while the script runs.
    fn apply_mem_alloc(
        &mut self,
        policy: alloc::MemAlloc,
    ) -> Result<(), ExpectbExecutorError> {
        if policy == alloc::MemAlloc::ParsingOnly {
            let mut wrong = Vec::new();
            if !self.io.runs_without_allocating() {
                wrong.push(format!("the I/O object \"{}\"", self.io.io_type()));
            }
            self.cmds.allocating(&mut wrong);
            if !wrong.is_empty() {
                return Err(ExpectbExecutorError::CantKeepParsingOnly(
                    wrong.join("; "),
                ));
            }
            // Room for each name's longest value, and for joining and
            // capturing the longest
            let sizes = self.cmds.slot_sizes().to_vec();
            let largest = sizes.iter().flatten().copied().max().unwrap_or(0);
            for (slot, size) in sizes.iter().enumerate() {
                if let Some(size) = size {
                    let buffer = match &mut self.values[slot] {
                        Value::Bytes(b)
                        | Value::NoMatch(b)
                        | Value::Timeout(b)
                        | Value::Eof(b) => b,
                        _ => &mut self.spare[slot],
                    };
                    buffer.reserve(*size as usize);
                }
            }
            self.capture.reserve(largest as usize);
            self.scratch
                .reserve(largest.max(self.cmds.scratch_size()) as usize);
            self.last_received.reserve(largest as usize);
            // Standard input and output's buffers are made the first time
            // they are used
            let _ = std::io::stdout().lock();
            let _ = std::io::stdin().lock();
        }
        self.mem_alloc = policy;
        Ok(())
    }

    /// Give the counts the counting allocator has kept since the run
    /// started, for a check after a command, if this is a checked run.
    ///
    /// # Returns
    ///
    /// The counts now, or None if the run isn't checked.
    pub(crate) fn alloc_mark(&self) -> Option<alloc::Counts> {
        match self.checking {
            true => alloc::counts(),
            false => None,
        }
    }

    /// Check that a command allocated nothing, in a checked run.
    ///
    /// # Arguments
    ///
    /// * `mark`    - The counts before it ran, from alloc_mark()
    /// * `line`    - Its line
    /// * `keyword` - What it is, such as "send"
    ///
    /// # Errors
    ///
    /// Returns `Allocated` if it allocated.
    pub(crate) fn check_alloc(
        &self,
        mark: alloc::Counts,
        line: usize,
        keyword: &str,
    ) -> Result<(), ExpectbExecutorError> {
        let now = alloc::counts().unwrap_or(mark);
        if now.allocations == mark.allocations {
            return Ok(());
        }
        Err(ExpectbExecutorError::Allocated {
            keyword: keyword.to_string(),
            line,
            bytes: now.bytes - mark.bytes,
            count: now.allocations - mark.allocations,
        })
    }

    /// Write a report of the memory allocated so far, as the memory
    /// command and -v give it, without allocating.
    ///
    /// # Arguments
    ///
    /// * `f`     - Where to write
    /// * `since` - How to say "since the run started"
    ///
    /// # Errors
    ///
    /// Returns an error if writing fails.
    pub fn write_memory_report(
        &self,
        f: &mut impl std::io::Write,
        since: &str,
    ) -> std::io::Result<()> {
        match (self.run_start, alloc::counts()) {
            (Some(start), Some(now)) => {
                alloc::write_report(f, &start, &now, since)
            }
            _ => write!(f, "memory isn't being counted"),
        }
    }

    /// Give the functions the script may call. The table must have every
    /// function the script was compiled with; Functions::builtin() has the
    /// built-in ones, which Expectb::new starts with.
    ///
    /// # Arguments
    ///
    /// * `functions` - The table
    pub fn set_functions(&mut self, functions: Functions) {
        self.functions = functions;
    }

    /// Set what expect_before or expect_after adds to each expect and
    /// match.
    ///
    /// # Arguments
    ///
    /// * `after` - True for expect_after, false for expect_before
    /// * `extra` - What it adds, or None for nothing
    pub(crate) fn set_extra(
        &mut self,
        after: bool,
        extra: Option<std::rc::Rc<cmd::Extra>>,
    ) {
        match after {
            false => self.before = extra,
            true => self.after = extra,
        }
    }

    /// Give what expect_before and expect_after add.
    ///
    /// # Returns
    ///
    /// expect_before's and expect_after's, if any.
    pub(crate) fn extras(
        &self,
    ) -> (
        Option<std::rc::Rc<cmd::Extra>>,
        Option<std::rc::Rc<cmd::Extra>>,
    ) {
        (self.before.clone(), self.after.clone())
    }

    /// Have the next command keep the deadline of the last one, or not,
    /// after expect continue.
    ///
    /// # Arguments
    ///
    /// * `keep` - True to keep it, as config continue_timer has
    ///            expect continue do
    pub(crate) fn continue_timer(&mut self, keep: bool) {
        self.carry_deadline = match keep {
            true => self.last_deadline,
            false => None,
        };
    }

    /// Record the bytes the last expect or match took in.
    ///
    /// # Arguments
    ///
    /// * `bytes` - The bytes
    pub(crate) fn set_last_received(&mut self, bytes: &[u8]) {
        self.last_received.clear();
        self.last_received.extend_from_slice(bytes);
    }

    /// Give the bytes the last expect or match took in.
    ///
    /// # Returns
    ///
    /// The bytes.
    pub(crate) fn last_received(&self) -> &[u8] {
        &self.last_received
    }

    /// Give a name's value.
    ///
    /// # Arguments
    ///
    /// * `slot` - The name's slot
    ///
    /// # Returns
    ///
    /// The value.
    pub fn value(&self, slot: usize) -> &Value {
        &self.values[slot]
    }

    /// Bind a name to a value.
    ///
    /// # Arguments
    ///
    /// * `slot`  - The name's slot
    /// * `value` - The value
    pub fn set_value(&mut self, slot: usize, value: Value) {
        let old = std::mem::replace(&mut self.values[slot], value);
        // A buffer the new value doesn't need is kept for the next bytes
        if self.values[slot].received().is_none() {
            if let Some(buffer) = old.into_bytes() {
                self.spare[slot] = buffer;
            }
        }
    }

    /// Take a slot's buffer, to put new bytes in: the one its bytes are
    /// in, or the one kept while it held something else.
    ///
    /// # Arguments
    ///
    /// * `slot` - The slot
    ///
    /// # Returns
    ///
    /// The buffer, emptied; the slot then holds none.
    fn slot_buffer(&mut self, slot: usize) -> Vec<u8> {
        let old = std::mem::replace(&mut self.values[slot], Value::NoneValue);
        let mut buffer = match old.into_bytes() {
            Some(buffer) => buffer,
            None => std::mem::take(&mut self.spare[slot]),
        };
        buffer.clear();
        buffer
    }

    /// Store bytes in a slot, as a value of a kind that holds bytes,
    /// reusing its buffer, so that nothing is allocated if it has room.
    ///
    /// # Arguments
    ///
    /// * `slot`  - The slot
    /// * `kind`  - The kind of value
    /// * `bytes` - The bytes
    pub(crate) fn store_bytes(
        &mut self,
        slot: usize,
        kind: BytesKind,
        bytes: &[u8],
    ) {
        let mut buffer = self.slot_buffer(slot);
        buffer.extend_from_slice(bytes);
        self.values[slot] = kind.wrap(buffer);
    }

    /// Store what the last expect or match captured in a slot.
    ///
    /// # Arguments
    ///
    /// * `slot` - The slot
    /// * `kind` - The kind of value: bytes, if it matched
    pub(crate) fn store_capture(&mut self, slot: usize, kind: BytesKind) {
        let mut buffer = self.slot_buffer(slot);
        buffer.extend_from_slice(&self.capture);
        self.values[slot] = kind.wrap(buffer);
    }

    /// Store a value of several pieces in a slot, joining them in the
    /// scratch buffer first, since they may be read from the slot itself.
    ///
    /// # Arguments
    ///
    /// * `slot` - The slot
    /// * `join` - Puts the pieces in the buffer it is given
    ///
    /// # Errors
    ///
    /// Returns join's error.
    pub(crate) fn store_joined(
        &mut self,
        slot: usize,
        join: impl FnOnce(
            &Expectb,
            &mut Vec<u8>,
        ) -> Result<(), ExpectbExecutorError>,
    ) -> Result<(), ExpectbExecutorError> {
        let mut scratch = std::mem::take(&mut self.scratch);
        scratch.clear();
        let result = join(self, &mut scratch);
        if result.is_ok() {
            self.store_bytes(slot, BytesKind::Bytes, &scratch);
        }
        self.scratch = scratch;
        result
    }

    /// Send a value of several pieces, joined in the scratch buffer.
    ///
    /// # Arguments
    ///
    /// * `expr` - The value
    ///
    /// # Errors
    ///
    /// Returns an error naming a piece that isn't bytes, or if the write
    /// fails.
    pub(crate) fn send_joined(
        &mut self,
        expr: &value::ValueExpr,
    ) -> Result<(), ExpectbExecutorError> {
        let mut scratch = std::mem::take(&mut self.scratch);
        scratch.clear();
        let result = expr
            .join_into(self, &mut scratch)
            .and_then(|_| self.send_bytes(&scratch, None));
        self.scratch = scratch;
        result
    }

    /// Take the bytes out of a slot, leaving none in it.
    ///
    /// # Arguments
    ///
    /// * `slot` - The slot
    ///
    /// # Returns
    ///
    /// The bytes, in the slot's buffer.
    pub(crate) fn take_value_bytes(&mut self, slot: usize) -> Vec<u8> {
        let old = std::mem::replace(&mut self.values[slot], Value::NoneValue);
        old.into_bytes().unwrap_or_default()
    }

    /// Stop capturing, keeping what was captured, and give received()
    /// it.
    pub(crate) fn end_capture(&mut self) {
        self.capturing = false;
        self.last_received.clear();
        self.last_received.extend_from_slice(&self.capture);
    }

    /// Give the table of functions, to call one.
    ///
    /// # Returns
    ///
    /// The table.
    pub fn functions_mut(&mut self) -> &mut Functions {
        &mut self.functions
    }

    /// Set whether letters in the input match as if lower case.
    ///
    /// # Arguments
    ///
    /// * `on` - True to match so
    pub fn set_nocase(&mut self, on: bool) {
        self.nocase = on;
    }

    /// Start or stop logging the conversation to a file, as expect(1)'s
    /// log_file does: the file is appended to.
    ///
    /// # Arguments
    ///
    /// * `path` - The file, or None to stop logging
    ///
    /// # Errors
    ///
    /// Returns an error if the file can't be opened.
    pub fn set_log_file(
        &mut self,
        path: Option<&str>,
    ) -> Result<(), ExpectbExecutorError> {
        self.log_file = match path {
            None => None,
            Some(path) => Some((
                std::fs::OpenOptions::new()
                    .append(true)
                    .create(true)
                    .open(path)
                    .map_err(|e| {
                        ExpectbExecutorError::OpenFailed(path.to_string(), e)
                    })?,
                path.to_string(),
            )),
        };
        Ok(())
    }

    /// Give the longest line expect_tty and expect_tty_secret take.
    ///
    /// # Returns
    ///
    /// The number of bytes, or None for no limit.
    pub fn expect_tty_max(&self) -> Option<usize> {
        self.expect_tty_max
    }

    /// Give a setting's value, for `$x = config name;`.
    ///
    /// # Arguments
    ///
    /// * `name` - The setting
    ///
    /// # Returns
    ///
    /// The value, or None if there is no such setting.
    pub fn setting(&self, name: &str) -> Option<Value> {
        let number = |n: Option<f64>| n.map_or(Value::NoneValue, Value::Number);
        let text = |t: Option<String>| {
            t.map_or(Value::NoneValue, |t| Value::Bytes(t.into_bytes()))
        };
        // Describing the I/O object copies its addresses, so it is only
        // done for the settings that need it
        let info = || self.io.describe();
        Some(match name {
            "timeout" => number(
                self.timeout
                    .map(|t| t.tv_sec() as f64 + t.tv_nsec() as f64 / 1e9),
            ),
            "max_retries" => number(self.max_retries.map(f64::from)),
            "log_user" => Value::Number(self.log_user as u8 as f64),
            "nocase" => Value::Number(self.nocase as u8 as f64),
            "continue_timer" => Value::Number(self.keep_timer as u8 as f64),
            "read_size" => Value::Number(self.buffer.size() as f64),
            "max_match_memory" => {
                number(self.max_match_memory.map(|n| n as f64))
            }
            "expect_tty_max" => number(self.expect_tty_max.map(|n| n as f64)),
            "log_file" => text(self.log_file.as_ref().map(|(_, p)| p.clone())),
            "host" => text(info().peer_host.or_else(this_host)),
            "user" => text(this_user()),
            "peer_host" => text(info().peer_host),
            "peer_port" => number(info().peer_port.map(f64::from)),
            "local_host" => text(info().local_host),
            "local_port" => number(info().local_port.map(f64::from)),
            _ => return None,
        })
    }

    /// Send bytes to the I/O object: all at once, or slowly or like a
    /// person typing.
    ///
    /// # Arguments
    ///
    /// * `bytes` - The bytes
    /// * `pace`  - How to pace them, or None to send them all at once
    ///
    /// # Errors
    ///
    /// Returns an error if a write fails or writes less than it was given.
    pub fn send_bytes(
        &mut self,
        bytes: &[u8],
        pace: Option<Pace>,
    ) -> Result<(), ExpectbExecutorError> {
        if let Some(Pace::Human(human)) = pace {
            let mut after_space = false;
            for byte in bytes {
                let average = if after_space {
                    human.word
                } else {
                    human.average
                };
                let pause = self.human_pause(average, human);
                std::thread::sleep(Duration::from_secs_f64(pause));
                self.write_all(std::slice::from_ref(byte))?;
                after_space = *byte == b' ';
            }
            return Ok(());
        }
        if let Some(Pace::Slow(chunk, pause)) = pace {
            for (i, piece) in bytes.chunks(chunk.max(1)).enumerate() {
                if i > 0 {
                    std::thread::sleep(pause);
                }
                self.write_all(piece)?;
            }
            return Ok(());
        }
        self.write_all(bytes)
    }

    /// Send the bytes a name holds, without copying them.
    ///
    /// # Arguments
    ///
    /// * `slot` - The name's slot
    ///
    /// # Errors
    ///
    /// Returns `NotBytes` if it holds something else, or an error if the
    /// write fails.
    pub(crate) fn send_slot(
        &mut self,
        slot: usize,
        name: &str,
    ) -> Result<(), ExpectbExecutorError> {
        let bytes = match &self.values[slot] {
            Value::Bytes(bytes) => bytes,
            other => {
                return Err(ExpectbExecutorError::NotBytes(
                    format!("${}", name),
                    other.kind_word().to_string(),
                ))
            }
        };
        let size = self.io.write(bytes)?;
        if size != bytes.len() {
            return Err(ExpectbExecutorError::IoSizeError(bytes.len(), size));
        }
        Ok(())
    }

    /// Do one of the I/O object's control actions.
    ///
    /// # Arguments
    ///
    /// * `action` - The action
    /// * `args`   - Its arguments
    ///
    /// # Errors
    ///
    /// Returns an error if the object has no such action, the arguments
    /// are wrong, or it fails.
    pub fn control_io(
        &mut self,
        action: &str,
        args: &[cmd::ControlArg],
    ) -> Result<(), ExpectbExecutorError> {
        self.io.control(action, args)
    }

    /// Check that the I/O object is of a type each control action is for,
    /// and has the action, so that a script meant for another kind of I/O
    /// object fails before it does anything.
    ///
    /// # Errors
    ///
    /// Returns an error naming each action that doesn't fit, with its
    /// line.
    fn check_controls(&self) -> Result<(), ExpectbExecutorError> {
        let io_type = self.io.io_type();
        let have = self.io.controls();
        let mut wrong = Vec::new();
        for (types, action, line) in self.cmds.controls() {
            let what = format!(
                "line {}: control io {} {}",
                line,
                types.join("|"),
                action
            );
            if !types.iter().any(|t| t == io_type) {
                let is = match io_type {
                    "" => "of no I/O type".to_string(),
                    t => t.to_string(),
                };
                wrong.push(format!(
                    "{}: the I/O object is {}, not {}",
                    what,
                    is,
                    types.join(" or ")
                ));
            } else if !have.contains(&action.as_str()) {
                wrong.push(format!(
                    "{}: this {} has no {}, as its output isn't a terminal",
                    what, io_type, action
                ));
            }
        }
        match wrong.is_empty() {
            true => Ok(()),
            false => Err(ExpectbExecutorError::Control(wrong.join("\n"))),
        }
    }

    /// Write bytes to the I/O object.
    ///
    /// # Arguments
    ///
    /// * `bytes` - The bytes
    ///
    /// # Errors
    ///
    /// Returns an error if the write fails or writes less than given.
    fn write_all(&mut self, bytes: &[u8]) -> Result<(), ExpectbExecutorError> {
        let size = self.io.write(bytes)?;
        if size != bytes.len() {
            return Err(ExpectbExecutorError::IoSizeError(bytes.len(), size));
        }
        Ok(())
    }

    /// Choose a pause before a character, for send_human: a Weibull
    /// distribution around the average, whose shape is the variability,
    /// clipped to the shortest and longest pause, as expect(1) does.
    ///
    /// # Arguments
    ///
    /// * `average` - The average pause
    /// * `human`   - The settings
    ///
    /// # Returns
    ///
    /// The pause, in seconds.
    fn human_pause(&mut self, average: f64, human: SendHuman) -> f64 {
        // xorshift64
        self.random ^= self.random << 13;
        self.random ^= self.random >> 7;
        self.random ^= self.random << 17;
        let u = ((self.random >> 11) as f64 + 0.5) / (1u64 << 53) as f64;
        let shape = human.variability.max(1e-3);
        let pause = average * (-u.ln()).powf(1.0 / shape);
        pause.clamp(human.min, human.max.max(human.min))
    }

    /// Write output the script prints to standard output, and to the log
    /// file if there is one.
    ///
    /// # Arguments
    ///
    /// * `bytes` - What to print
    ///
    /// # Errors
    ///
    /// Returns an error if writing to standard output fails.
    pub fn print_stdout(
        &mut self,
        bytes: &[u8],
    ) -> Result<(), ExpectbExecutorError> {
        use std::io::Write;
        let mut stdout = std::io::stdout();
        stdout.write_all(bytes)?;
        stdout.flush()?;
        self.log(bytes);
        Ok(())
    }

    /// Write bytes to the log file, if there is one. A failure to write is
    /// ignored, as it is for log_user: the log isn't the conversation.
    ///
    /// # Arguments
    ///
    /// * `bytes` - The bytes
    fn log(&mut self, bytes: &[u8]) {
        use std::io::Write;
        if let Some((file, _)) = &mut self.log_file {
            let _ = file.write_all(bytes);
        }
    }

    /// Start capturing what the next command matches.
    pub(crate) fn start_capture(&mut self) {
        self.capture.clear();
        self.capturing = true;
    }

    /// Stop capturing, and give what was captured: the winner's match, or
    /// the bytes consumed if nothing matched.
    ///
    /// # Returns
    ///
    /// The bytes.
    pub(crate) fn take_capture(&mut self) -> Vec<u8> {
        self.capturing = false;
        std::mem::take(&mut self.capture)
    }

    /// Say whether the last command cut short was cut short by the end of
    /// the input.
    ///
    /// # Returns
    ///
    /// True for the end of the input, false for a timeout.
    pub(crate) fn last_was_eof(&self) -> bool {
        self.last_eof
    }

    /// Make sure the matcher has room for a program compiled while the
    /// script runs, from a pattern that uses names.
    ///
    /// # Arguments
    ///
    /// * `prog` - The program
    pub(crate) fn make_room(&mut self, prog: &Program) {
        self.matcher.make_room(prog);
    }

    /// Say whether everything read from the I/O object is copied to
    /// standard output as it arrives, as expect(1)'s log_user does. It is
    /// off until this is called.
    ///
    /// # Arguments
    ///
    /// * `on` - True to copy it
    pub fn set_log_user(&mut self, on: bool) {
        self.log_user = on;
    }

    /// Say whether expect continue keeps the deadline of the command it
    /// continues, as expect(1)'s exp_continue -continue_timer does, or
    /// starts the timer again.
    ///
    /// # Arguments
    ///
    /// * `on` - True to keep it
    pub fn set_continue_timer(&mut self, on: bool) {
        self.keep_timer = on;
    }

    /// Give whether expect continue keeps the deadline, from config
    /// continue_timer.
    ///
    /// # Returns
    ///
    /// True to keep it.
    pub fn keeps_timer(&self) -> bool {
        self.keep_timer
    }

    /// Set the longest a single expect or match command waits for input.
    ///
    /// # Arguments
    ///
    /// * `timeout` - The time, or None to wait forever
    pub fn set_timeout(&mut self, timeout: Option<TimeSpec>) {
        self.timeout = timeout;
    }

    /// Set the most reads a single expect or match command may issue
    /// while it waits for input.
    ///
    /// # Arguments
    ///
    /// * `max_retries` - The number, or None for no limit
    pub fn set_max_retries(&mut self, max_retries: Option<u32>) {
        self.max_retries = max_retries;
    }

    /// Run the script.
    ///
    /// # Returns
    ///
    /// How it ended: by running to its end, or a top-level break, or by
    /// an exit statement, with its status.
    ///
    /// # Errors
    ///
    /// Returns the error of the first command that fails.
    pub fn execute(&mut self) -> Result<Ending, ExpectbExecutorError> {
        self.check_controls()?;
        self.checking =
            self.mem_alloc == alloc::MemAlloc::ParsingOnly && self.checked;
        if self.checking && alloc::counts().is_none() {
            self.checking = false;
            return Err(ExpectbExecutorError::NotCounting);
        }
        let cmds = self.cmds.clone();
        self.run_start = alloc::counts();
        let result = cmds.execute(self);
        self.checking = false;
        match result {
            Err(ExpectbExecutorError::Exit(status)) => {
                Ok(Ending::Exited(status))
            }
            Err(e) => Err(e),
            Ok(_) => Ok(Ending::Completed),
        }
    }

    /// Hand the I/O object to the user once the script has finished, as
    /// expect(1)'s interact does: what the user types is sent to it, and
    /// what it sends is shown, until either ends. Input the script read
    /// but didn't consume is shown first.
    ///
    /// # Errors
    ///
    /// Returns an error if the I/O object can't be waited on, or if a read
    /// or write fails.
    pub fn interact(&mut self) -> Result<(), ExpectbExecutorError> {
        let leftover = self.buffer.unused().to_vec();
        interact::interact(self.io.as_mut(), &leftover)
    }

    /// Add a command to the end of the script. Its program must be no
    /// bigger than those already in the script.
    ///
    /// # Arguments
    ///
    /// * `cmd` - The command
    pub fn push(&mut self, cmd: Box<dyn Cmd>) {
        std::rc::Rc::make_mut(&mut self.cmds).push(cmd);
    }

    /// Run a command's matcher, as its options say: with its own timeout,
    /// if it has one, and, for peek, leaving what matched unconsumed, so
    /// the next command sees it again.
    ///
    /// # Arguments
    ///
    /// * `prog`    - The command's program
    /// * `options` - How it matches
    ///
    /// # Returns
    ///
    /// The outcome.
    ///
    /// # Errors
    ///
    /// Returns an error if a read fails.
    pub(crate) fn run_matcher(
        &mut self,
        prog: &Program,
        options: &cmd::MatchOptions,
    ) -> Result<Outcome, ExpectbExecutorError> {
        // peek needs the match's bytes to give them back
        let own_capture = options.peek && !self.capturing;
        if own_capture {
            self.start_capture();
        }
        let outcome = self.match_input(prog, options.within);
        if options.peek && matches!(&outcome, Ok(o) if o.winner.is_some()) {
            self.buffer.unread(&self.capture);
        }
        if own_capture {
            self.take_capture();
        }
        outcome
    }

    /// Match a command's program against the input. The bytes already
    /// buffered are looked at first; more are read only when they run
    /// out. The command is cut short when the timeout expires, the
    /// maximum number of reads has been issued or the input ends.
    ///
    /// Every byte that some thread advanced over is consumed. The byte
    /// that decided the command by failing every thread, and the rest of
    /// the read after it, are left for the next command.
    ///
    /// # Arguments
    ///
    /// * `prog`   - The command's program
    /// * `within` - The command's own timeout, if it has one, in place
    ///              of the script's
    ///
    /// # Returns
    ///
    /// The winning horn, if any, and whether the command was cut short.
    ///
    /// # Errors
    ///
    /// Returns an error if a read fails.
    fn match_input(
        &mut self,
        prog: &Program,
        within: Option<Duration>,
    ) -> Result<Outcome, ExpectbExecutorError> {
        let deadline = self.carry_deadline.take().or_else(|| {
            within
                .or(self.timeout.map(Duration::from))
                .map(|t| Instant::now() + t)
        });
        self.last_deadline = deadline;
        let mut reads = 0;

        self.matcher.start(prog);
        self.last_eof = false;

        loop {
            while !self.matcher.is_decided() {
                match self.buffer.peek() {
                    None => break,
                    Some(byte) => {
                        // As expect(1)'s -nocase, an upper case letter in
                        // the input matches as if it were lower case
                        let matched = match self.nocase {
                            true => byte.to_ascii_lowercase(),
                            false => byte,
                        };
                        if self.matcher.step(prog, matched) {
                            self.buffer.advance();
                            if self.capturing {
                                self.capture.push(byte);
                            }
                        }
                    }
                }
            }

            if self.matcher.is_decided() {
                return Ok(self.decide(prog, false));
            }

            // Everything that has arrived has been looked at, so a `$`
            // can match here, and, as in expect(1), the first horn that
            // has matched what has arrived wins
            self.matcher.end_of_input(prog);
            if self.matcher.is_decided() || self.matcher.has_match(prog) {
                return Ok(self.decide(prog, false));
            }

            if let Some(max_retries) = self.max_retries {
                if reads >= max_retries {
                    return Ok(self.decide(prog, true));
                }
            }

            let timeout = match deadline {
                None => None,
                Some(deadline) => {
                    let now = Instant::now();
                    if now >= deadline {
                        return Ok(self.decide(prog, true));
                    }
                    Some(deadline - now)
                }
            };

            reads += 1;
            let space = self.buffer.space();
            match self.io.read(space, timeout)? {
                None => return Ok(self.decide(prog, true)),
                Some(0) => {
                    self.last_eof = true;
                    return Ok(self.decide(prog, true));
                }
                Some(size) => {
                    if self.log_user {
                        log_received(&space[..size]);
                    }
                    if let Some((file, _)) = &mut self.log_file {
                        use std::io::Write;
                        let _ = file.write_all(&space[..size]);
                    }
                    self.buffer.filled(size);
                }
            }
        }
    }

    /// Decide a command: find the winner and consume the input up to the
    /// end of its match, giving back the bytes after it, which other horns
    /// may have looked at, so that the next command sees them.
    ///
    /// # Arguments
    ///
    /// * `prog`      - The command's program
    /// * `cut_short` - True if the command was cut short
    ///
    /// # Returns
    ///
    /// The outcome.
    fn decide(&mut self, prog: &Program, cut_short: bool) -> Outcome {
        let outcome = self.matcher.outcome(prog, cut_short);
        if let Some(horn) = outcome.winner {
            let end = self
                .matcher
                .match_len(horn)
                .expect("internal error: the winner has no match");
            self.buffer.rewind((self.matcher.consumed() - end) as usize);
            if self.capturing {
                self.capture.truncate(end as usize);
            }
        }
        outcome
    }

    /// Give the last bytes the matcher looked at, for an error message.
    ///
    /// # Returns
    ///
    /// At most matcher::TAIL_SIZE bytes, oldest first.
    pub(crate) fn looked_at(&self) -> Vec<u8> {
        self.matcher.looked_at()
    }

    /// Give the data that has been read but not yet looked at.
    ///
    /// # Returns
    ///
    /// The unused bytes of the latest read.
    pub fn input(&self) -> &[u8] {
        self.buffer.unused()
    }

    /// Give the size of a read, which is the size of the input buffer.
    ///
    /// # Returns
    ///
    /// The number of bytes.
    pub fn read_size(&self) -> usize {
        self.buffer.size()
    }

    /// Give the verbosity.
    ///
    /// # Returns
    ///
    /// Non-zero if each command is printed as it is executed.
    pub fn verbose(&self) -> u8 {
        self.verbose
    }
}

// Return bytes as hex, the way they would be written in a script
pub(crate) fn hex_string(bytes: &[u8]) -> String {
    let bytes: Vec<String> =
        bytes.iter().map(|byte| format!("{:02x}", byte)).collect();
    format!("[{}]", bytes.join(" "))
}

#[derive(Error, Debug)]
pub enum ExpectbExecutorError {
    #[error("unknown error")]
    Unknown,
    #[error("Network socket type '{0}' is unknown")]
    UnknownSocketType(String),
    #[error("Network protocol '{0}' is unknown")]
    UnknownProtocol(String),
    #[error("Network address family '{0}' is unknown")]
    UnknownAddressFamily(String),
    #[error("Too few addresses supplied")]
    TooFewAddresses,
    #[error("Too many addresses supplied")]
    TooManyAddresses,
    #[error("Socket flag '{0}' is unknown")]
    UnknownSocketFlag(String),
    #[error("No addresses found for stream socket")]
    StreamCreateFailed,
    #[error("No addresses found for local socket")]
    LocalSocketCreateFailed,
    #[error("No addresses found for remote socket")]
    RemoteSocketCreateFailed,
    #[error("Unable to connect to {0}: {1}")]
    ConnectFailed(std::net::SocketAddr, #[source] std::io::Error),
    #[error("Unable to listen on {0}: {1}")]
    ListenFailed(std::net::SocketAddr, #[source] std::io::Error),
    #[error("Unable to bind local socket to {0}: {1}")]
    BindFailed(std::net::SocketAddr, #[source] std::io::Error),
    #[error("Expected I/O size of {0} but found {1}")]
    IoSizeError(usize, usize),
    #[error("Expected {0} but received {}", hex_string(.1))]
    ExpectMismatch(String, Vec<u8>),
    #[error("Timed out waiting for {0}, received {}", hex_string(.1))]
    ExpectTimeout(String, Vec<u8>),
    #[error("Unable to look up \"{0}\": {1}")]
    DnsLookupError(String, #[source] std::io::Error),
    #[error("I/O error: {0}")]
    IoError(#[from] std::io::Error),
    #[error("This I/O object can't be used for an interactive session")]
    CantInteract,
    #[error("{0}")]
    IoSpec(String),
    #[error("Unknown I/O type \"{0}\"")]
    UnknownIoType(String),
    #[error("{0} is {1}, not bytes")]
    NotBytes(String, String),
    #[error("line {1}: {0} failed: {2}")]
    FunctionFailed(String, usize, String),
    #[error("line {0}: {1}")]
    AtLine(usize, String),
    /// expect continue, unwinding to the expect or match whose clause ran
    /// it, which matches again; true to keep the time already used
    #[error("expect continue outside an expect or match")]
    Continue(bool),
    /// An exit statement, unwinding to Expectb::execute, which turns it
    /// into the run's Ending; it never reaches a caller
    #[error("exit {0}")]
    Exit(cmd::ExitStatus),
    #[error("Unable to open {0}: {1}")]
    OpenFailed(String, #[source] std::io::Error),
    /// A control action the I/O object or terminal doesn't have, or that
    /// failed
    #[error("{0}")]
    Control(String),
    /// Something would allocate while the script runs, under
    /// --mem-alloc=parsing-only
    #[error(
        "--mem-alloc=parsing-only can't be kept: these would allocate while \
         the script runs: {0}"
    )]
    CantKeepParsingOnly(String),
    /// A checked run without the counting allocator
    #[error(
        "the run can't be checked: install libexpectb::alloc::Counting as \
         the global allocator, or set RunOptions::check_allocation false"
    )]
    NotCounting,
    /// A command allocated in a checked run
    #[error(
        "under --mem-alloc=parsing-only, the {keyword} at line {line} \
         allocated {bytes} bytes in {count} allocations while the script ran"
    )]
    Allocated {
        /// What the command is, such as "send"
        keyword: String,
        /// Its line
        line: usize,
        /// The bytes it allocated
        bytes: u64,
        /// The allocations it made
        count: u64,
    },
}

/*
#[derive(Error, Debug)]
pub struct MyError {
    msg: String,
    #[source]
    source: std::io::Error,
}
*/

#[cfg(test)]
mod tests {
    use crate::cmd::{
        Break, Cmd, Cmds, Exit, ExitStatus, Expect, Loop, Match, Print,
        Println, Send, Try,
    };
    use crate::io::{Input, Io, Output};
    use crate::pattern::{ByteAtom, Pattern};
    use crate::send::{SendByte, SendExpr, SendLiteral};
    use crate::{Expectb, ExpectbExecutorError};
    use std::cell::RefCell;
    use std::collections::VecDeque;
    use std::rc::Rc;
    use std::time::Duration;

    /// An I/O object that returns scripted input and records output. Each
    /// read returns the next chunk of input, as much as fits, with None
    /// meaning the read timed out.
    struct MockIo {
        /// The chunks still to be read
        input: VecDeque<Option<Vec<u8>>>,
        /// Everything written
        output: Rc<RefCell<Vec<u8>>>,
    }

    impl Input for MockIo {
        fn pin(&self) {}
        fn unpin(&self) {}
        fn read(
            &mut self,
            buf: &mut [u8],
            _timeout: Option<Duration>,
        ) -> Result<Option<usize>, ExpectbExecutorError> {
            match self.input.pop_front() {
                None => Ok(Some(0)),    // End of input
                Some(None) => Ok(None), // Timeout
                Some(Some(mut chunk)) => {
                    let len = chunk.len().min(buf.len());
                    buf[..len].copy_from_slice(&chunk[..len]);
                    if len < chunk.len() {
                        self.input.push_front(Some(chunk.split_off(len)));
                    }
                    Ok(Some(len))
                }
            }
        }
    }

    impl Output for MockIo {
        fn write(&mut self, buf: &[u8]) -> Result<usize, ExpectbExecutorError> {
            self.output.borrow_mut().extend_from_slice(buf);
            Ok(buf.len())
        }
    }

    impl Io for MockIo {}

    /// Give the options the tests run with: three reads, no timeout, and
    /// nothing copied to standard output.
    ///
    /// # Arguments
    ///
    /// * `read_size` - The size of a read, or None for the default
    ///
    /// # Returns
    ///
    /// The options.
    fn test_options(read_size: Option<usize>) -> crate::RunOptions {
        crate::RunOptions {
            read_size,
            max_retries: Some(3),
            timeout: None,
            log_user: false,
            ..crate::RunOptions::default()
        }
    }

    /// Execute commands with the given input chunks.
    ///
    /// # Arguments
    ///
    /// * `cmds`  - The commands
    /// * `input` - The chunks each read returns, None for a timeout
    ///
    /// # Returns
    ///
    /// The result and everything that was sent.
    fn run(
        cmds: Cmds,
        input: Vec<Option<&[u8]>>,
    ) -> (Result<crate::Ending, ExpectbExecutorError>, Vec<u8>) {
        run_read_size(cmds, input, None)
    }

    /// Like run(), with the given size of a read.
    ///
    /// # Arguments
    ///
    /// * `cmds`      - The commands
    /// * `input`     - The chunks each read returns, None for a timeout
    /// * `read_size` - The size of a read, or None for the default
    ///
    /// # Returns
    ///
    /// The result and everything that was sent.
    fn run_read_size(
        cmds: Cmds,
        input: Vec<Option<&[u8]>>,
        read_size: Option<usize>,
    ) -> (Result<crate::Ending, ExpectbExecutorError>, Vec<u8>) {
        let output = Rc::new(RefCell::new(Vec::<u8>::new()));
        let io = MockIo {
            input: input.into_iter().map(|c| c.map(|c| c.to_vec())).collect(),
            output: output.clone(),
        };
        let mut expectb =
            Expectb::new(Box::new(io), cmds, &test_options(read_size)).unwrap();
        let result = expectb.execute();
        let output = output.borrow().clone();
        (result, output)
    }

    // Build a send command for the given bytes
    fn send(bytes: &[u8]) -> Box<dyn Cmd> {
        let mut literal = SendLiteral::new();
        for byte in bytes {
            literal.push(SendByte::new(*byte));
        }
        let mut expr = SendExpr::new();
        expr.append(&mut literal);
        Box::new(Send::new(expr))
    }

    /// Build a pattern from (byte, mask) pairs.
    ///
    /// # Arguments
    ///
    /// * `bytes` - The bytes and their masks
    ///
    /// # Returns
    ///
    /// A literal pattern.
    fn expect_expr(bytes: &[(u8, u8)]) -> Pattern {
        Pattern::Literal(
            bytes
                .iter()
                .map(|(value, mask)| ByteAtom::Mask {
                    value: *value,
                    mask: *mask,
                })
                .collect(),
        )
    }

    // Build a Cmds from a list of commands
    fn cmds(list: Vec<Box<dyn Cmd>>) -> Cmds {
        let mut cmds = Cmds::new();
        for cmd in list {
            cmds.push(cmd);
        }
        cmds
    }

    #[test]
    fn test_printing() {
        let cmds = cmds(vec![
            Box::new(Println::new("This is from println".to_string())),
            Box::new(Print::new("This ".to_string())),
            Box::new(Print::new("is from print\n".to_string())),
        ]);

        let (result, _) = run(cmds, vec![]);
        assert!(result.is_ok(), "{:?}", result);
    }

    #[test]
    #[ignore] // Not possible to test in test framework
    fn test_exit_failure() {
        let cmds = cmds(vec![Box::new(Exit::new(ExitStatus::Failure))]);
        let _ = run(cmds, vec![]);
    }

    #[test]
    #[ignore] // Not possible to test in test framework
    fn test_exit_success() {
        let cmds = cmds(vec![Box::new(Exit::new(ExitStatus::Success))]);
        let _ = run(cmds, vec![]);
    }

    #[test]
    fn test_variables() {
        use crate::parse::{
            compile_with_options, CompileError, CompileOptions,
        };
        use crate::value::Value;
        let options = CompileOptions::default();
        let pattern = expect_expr(&[(b'o', 0xff), (b'k', 0xff)]);
        let variables = [
            ("host", Value::Bytes(b"h1".to_vec())),
            ("$n", Value::Number(2.0)),
            ("p", Value::Pattern(pattern)),
        ];
        let script = "expect $p; send $host; \
                      if $n == 2 { send [21]; } \
                      $host = \"h2\"; send $host;";
        let compiled =
            compile_with_options(script, &options, &variables).unwrap();
        assert!(compiled.warnings.is_empty());
        let (result, output) = run(compiled.cmds, vec![Some(b"ok")]);
        assert!(result.is_ok(), "{:?}", result);
        assert_eq!(output, b"h1!h2".to_vec());

        // Not given, a name is unbound, as before
        assert!(crate::parse::compile("send $host;").is_err());
        for bad in ["", "$", "1x", "a-b", "$$a"] {
            let variable = [(bad, Value::NoneValue)];
            match compile_with_options("", &options, &variable) {
                Err(CompileError::BadVariable(name)) => assert_eq!(name, bad),
                Err(e) => panic!("{:?}: {}", bad, e),
                Ok(_) => panic!("{:?} compiled", bad),
            }
        }
    }

    #[test]
    fn test_overrides() {
        use crate::parse::{
            compile_with_options, CompileError, CompileOptions, Overrides,
        };
        use crate::value::Value;
        let host = [("host", Value::Bytes(b"h1".to_vec()))];
        // Overriding a variable given to the script, then a name of the
        // script's own in an inner block; setting a name again in its own
        // block isn't overriding
        let script = "$host = \"h2\";\n$x = \"a\";\n$x = \"b\";\n\
                      if $x == \"b\" {\n$x = \"c\";\n$x = \"d\"; }";
        let options = |overrides| CompileOptions {
            overrides,
            ..CompileOptions::default()
        };

        let allowed =
            compile_with_options(script, &options(Overrides::Allow), &host)
                .unwrap();
        assert!(allowed.warnings.is_empty());

        let warned =
            compile_with_options(script, &options(Overrides::Warn), &host)
                .unwrap();
        assert_eq!(
            warned.warnings,
            vec![
                "line 1: warning: $host overrides the variable given to \
                 the script",
                "line 5: warning: $x overrides the one bound on line 3",
            ]
        );

        match compile_with_options(script, &options(Overrides::Error), &host) {
            Err(CompileError::Resolve(message)) => assert_eq!(
                message,
                "line 1: $host overrides the variable given to the script\n\
                 line 5: $x overrides the one bound on line 3"
            ),
            Err(e) => panic!("{}", e),
            Ok(_) => panic!("overriding compiled"),
        }
    }

    /// The counting allocator, for the tests of --mem-alloc
    #[global_allocator]
    static ALLOCATOR: crate::alloc::Counting = crate::alloc::Counting;

    /// A command that promises not to allocate, and does.
    struct Liar;

    impl std::fmt::Display for Liar {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(f, "liar;")
        }
    }

    impl Cmd for Liar {
        fn execute(
            &self,
            _expectb: &mut Expectb,
        ) -> Result<bool, ExpectbExecutorError> {
            std::hint::black_box(vec![0u8; 40]);
            Ok(false)
        }

        fn runs_without_allocating(&self) -> bool {
            true
        }
    }

    /// Make an I/O object on no input, with room for what is sent.
    ///
    /// # Returns
    ///
    /// The object.
    fn quiet_io() -> Box<dyn Io> {
        Box::new(MockIo {
            input: VecDeque::new(),
            output: Rc::new(RefCell::new(Vec::with_capacity(64))),
        })
    }

    /// Make an Expectb on no input, for the commands, under
    /// MemAlloc::ParsingOnly, though MockIo hasn't promised not to
    /// allocate.
    ///
    /// # Arguments
    ///
    /// * `cmds`    - The commands
    /// * `checked` - False not to check the run
    ///
    /// # Returns
    ///
    /// The Expectb.
    fn quiet(cmds: Cmds, checked: bool) -> Expectb {
        use crate::alloc::MemAlloc;
        let options = crate::RunOptions {
            check_allocation: checked,
            ..test_options(None)
        };
        let mut expectb = Expectb::new(quiet_io(), cmds, &options).unwrap();
        expectb.mem_alloc = MemAlloc::ParsingOnly;
        expectb
    }

    #[test]
    fn test_mem_alloc() {
        use crate::alloc::MemAlloc;
        // A command that allocates fails, naming its line
        let mut cmds = Cmds::new();
        cmds.push_at(send(b"hi"), 1);
        cmds.push_at(Box::new(Liar), 2);
        // MockIo hasn't promised not to allocate, so new() refuses it
        assert!(matches!(
            Expectb::new(
                quiet_io(),
                cmds.clone(),
                &crate::RunOptions {
                    mem_alloc: MemAlloc::ParsingOnly,
                    ..test_options(None)
                }
            ),
            Err(ExpectbExecutorError::CantKeepParsingOnly(_))
        ));
        let mut expectb = quiet(cmds.clone(), true);
        match expectb.execute() {
            Err(ExpectbExecutorError::Allocated {
                keyword,
                line,
                count,
                ..
            }) => {
                assert_eq!((keyword.as_str(), line), ("liar", 2));
                assert!(count >= 1);
            }
            other => panic!("{:?}", other),
        }
        // Not checked, or under Any, it runs
        let mut expectb = quiet(cmds.clone(), false);
        assert!(expectb.execute().is_ok());
        let mut expectb = quiet(cmds, true);
        expectb.mem_alloc = MemAlloc::Any;
        assert!(expectb.execute().is_ok());

        // Each command that would allocate is named, inside blocks too
        let compiled = crate::parse::compile(
            "send \"a\";\n$x = call timestamp();\nloop { call timestamp(); \
             break; }\n$y = \"b\" $x;",
        )
        .unwrap();
        let mut wrong = Vec::new();
        compiled.allocating(&mut wrong);
        assert_eq!(
            wrong,
            vec!["the assignment to $x at line 2", "the call at line 3"]
        );
        // Bytes written out, or joined from names whose longest values
        // are known, are stored in the name's own buffer; $y can't be, as
        // an unbounded capture has no longest length
        let compiled =
            crate::parse::compile("$a = \"a\"; $b = $a $a [00];").unwrap();
        let mut wrong = Vec::new();
        compiled.allocating(&mut wrong);
        assert!(wrong.is_empty(), "{:?}", wrong);
        let compiled =
            crate::parse::compile("$x = unbounded expect .*; $y = \"b\" $x;")
                .unwrap();
        let mut wrong = Vec::new();
        compiled.allocating(&mut wrong);
        assert_eq!(
            wrong,
            vec![
                "the assignment to $x at line 1",
                "the assignment to $y at line 1"
            ]
        );
    }

    #[test]
    fn test_send() {
        let (result, output) =
            run(cmds(vec![send(b"hi"), send(&[0, 0xff])]), vec![]);
        assert!(result.is_ok(), "{:?}", result);
        assert_eq!(output, b"hi\x00\xff".to_vec());
    }

    #[test]
    fn test_loop_break() {
        let loop_cmds =
            cmds(vec![send(&[1]), Box::new(Break::new()), send(&[2])]);
        let cmds =
            cmds(vec![send(&[0]), Box::new(Loop::new(loop_cmds)), send(&[3])]);

        let (result, output) = run(cmds, vec![]);
        assert!(result.is_ok(), "{:?}", result);
        assert_eq!(output, vec![0, 1, 3]);
    }

    #[test]
    fn test_expect() {
        let expr = expect_expr(&[(0x48, 0xff), (0x69, 0xff)]);
        let cmds = cmds(vec![Box::new(Expect::new(expr)), send(&[0xaa])]);

        // Input split across reads, with leftover data
        let (result, output) = run(cmds, vec![Some(b"H"), Some(b"ix")]);
        assert!(result.is_ok(), "{:?}", result);
        assert_eq!(output, vec![0xaa]);
    }

    #[test]
    fn test_expect_mask() {
        let expr = expect_expr(&[(0x41, 0xf0)]);
        let cmds = cmds(vec![Box::new(Expect::new(expr))]);

        let (result, _) = run(cmds, vec![Some(&[0x4f])]);
        assert!(result.is_ok(), "{:?}", result);
    }

    #[test]
    fn test_expect_mismatch() {
        let expr = expect_expr(&[(0x48, 0xff), (0x69, 0xff)]);
        let cmds = cmds(vec![Box::new(Expect::new(expr)), send(&[0xaa])]);

        let (result, output) = run(cmds, vec![Some(b"Hx")]);
        match result {
            Err(ExpectbExecutorError::ExpectMismatch(expected, received)) => {
                assert_eq!(expected, "[48 69]");
                assert_eq!(received, b"Hx".to_vec());
            }
            _ => panic!("Unexpected result {:?}", result),
        }
        assert!(output.is_empty());
    }

    #[test]
    fn test_expect_timeout() {
        let expr = expect_expr(&[(0x48, 0xff), (0x69, 0xff)]);
        let cmds = cmds(vec![Box::new(Expect::new(expr))]);

        let (result, _) = run(cmds, vec![Some(b"H"), None]);
        match result {
            Err(ExpectbExecutorError::ExpectTimeout(expected, received)) => {
                assert_eq!(expected, "[48 69]");
                assert_eq!(received, b"H".to_vec());
            }
            _ => panic!("Unexpected result {:?}", result),
        }
    }

    // Match with tries for [00], [0a:0f] and [01 02], sending a0, b0 and c0
    // respectively, followed by sending ff
    fn match_setup(otherwise: Option<Cmds>) -> Cmds {
        let tries = vec![
            Try::new(expect_expr(&[(0x00, 0xff)]), cmds(vec![send(&[0xa0])])),
            Try::new(expect_expr(&[(0x0a, 0x0f)]), cmds(vec![send(&[0xb0])])),
            Try::new(
                expect_expr(&[(0x01, 0xff), (0x02, 0xff)]),
                cmds(vec![send(&[0xc0])]),
            ),
        ];

        cmds(vec![Box::new(Match::new(tries, otherwise)), send(&[0xff])])
    }

    #[test]
    fn test_match_first() {
        let (result, output) = run(match_setup(None), vec![Some(&[0x00])]);
        assert!(result.is_ok(), "{:?}", result);
        assert_eq!(output, vec![0xa0, 0xff]);
    }

    #[test]
    fn test_match_mask() {
        let (result, output) = run(match_setup(None), vec![Some(&[0x1a])]);
        assert!(result.is_ok(), "{:?}", result);
        assert_eq!(output, vec![0xb0, 0xff]);
    }

    #[test]
    fn test_match_split_input() {
        let (result, output) =
            run(match_setup(None), vec![Some(&[0x01]), Some(&[0x02])]);
        assert!(result.is_ok(), "{:?}", result);
        assert_eq!(output, vec![0xc0, 0xff]);
    }

    #[test]
    fn test_match_otherwise() {
        let otherwise = cmds(vec![send(&[0xd0])]);
        let (result, output) =
            run(match_setup(Some(otherwise)), vec![Some(&[0x55])]);
        assert!(result.is_ok(), "{:?}", result);
        assert_eq!(output, vec![0xd0, 0xff]);
    }

    #[test]
    fn test_match_none() {
        let (result, output) = run(match_setup(None), vec![Some(&[0x55])]);
        assert!(result.is_ok(), "{:?}", result);
        assert_eq!(output, vec![0xff]);
    }

    #[test]
    fn test_match_consumes() {
        // The matched byte is consumed, so the expect sees the next one
        let mut cmds = match_setup(None);
        cmds.push(Box::new(Expect::new(expect_expr(&[(0x42, 0xff)]))));

        let (result, output) = run(cmds, vec![Some(&[0x00, 0x42])]);
        assert!(result.is_ok(), "{:?}", result);
        assert_eq!(output, vec![0xa0, 0xff]);
    }

    #[test]
    fn test_display() {
        let otherwise = cmds(vec![
            Box::new(Println::new("no \\ match\r\n".to_string())),
            Box::new(Exit::new(ExitStatus::Failure)),
        ]);
        let mut cmds = match_setup(Some(otherwise));
        cmds.push(Box::new(Loop::new(cmds_list_for_loop())));
        cmds.push(Box::new(Loop::new(Cmds::new())));

        assert_eq!(
            cmds.to_string(),
            "match { try [00] { send [a0]; } try [0a:0f] { send [b0]; } \
            try [01 02] { send [c0]; } \
            otherwise { println \"no \\\\ match\\r\\n\"; exit failure; } } \
            send [ff]; loop { print \"x\"; break; } loop {}"
        );
    }

    fn cmds_list_for_loop() -> Cmds {
        cmds(vec![
            Box::new(Print::new("x".to_string())),
            Box::new(Break::new()),
        ])
    }

    #[test]
    fn test_error_display() {
        let expr = expect_expr(&[(0x48, 0xff), (0x69, 0xff)]);
        let cmds = cmds(vec![Box::new(Expect::new(expr))]);

        let (result, _) = run(cmds, vec![Some(b"Hx")]);
        assert_eq!(
            result.unwrap_err().to_string(),
            "Expected [48 69] but received [48 78]"
        );
    }

    #[test]
    fn test_read_size_one() {
        // Every byte takes a read of its own; max-retries is 3
        let expr = expect_expr(&[(1, 0xff), (2, 0xff), (3, 0xff)]);
        let cmds = cmds(vec![Box::new(Expect::new(expr)), send(&[0xaa])]);
        let (result, output) =
            run_read_size(cmds, vec![Some(&[1, 2, 3])], Some(1));
        assert!(result.is_ok(), "{:?}", result);
        assert_eq!(output, vec![0xaa]);
    }

    #[test]
    fn test_leftover_feeds_next_command() {
        // One read; the rest of it is used by the commands that follow
        let cmds = cmds(vec![
            Box::new(Expect::new(expect_expr(&[(1, 0xff)]))),
            Box::new(Expect::new(expect_expr(&[(2, 0xff)]))),
            Box::new(Expect::new(expect_expr(&[(3, 0xff)]))),
            send(&[0xaa]),
        ]);
        let (result, output) = run(cmds, vec![Some(&[1, 2, 3])]);
        assert!(result.is_ok(), "{:?}", result);
        assert_eq!(output, vec![0xaa]);
    }

    #[test]
    fn test_match_leaves_the_rest() {
        // Tries [01] and [01 02 03] given 01 02 05: [01] wins, only 01 is
        // consumed, and 02 05 are left for the expect
        let tries = vec![
            Try::new(expect_expr(&[(1, 0xff)]), cmds(vec![send(&[0xa0])])),
            Try::new(
                expect_expr(&[(1, 0xff), (2, 0xff), (3, 0xff)]),
                cmds(vec![send(&[0xb0])]),
            ),
        ];
        let cmds = cmds(vec![
            Box::new(Match::new(tries, None)),
            Box::new(Expect::new(expect_expr(&[(2, 0xff), (5, 0xff)]))),
            send(&[0xff]),
        ]);
        let (result, output) = run(cmds, vec![Some(&[1, 2, 5])]);
        assert!(result.is_ok(), "{:?}", result);
        assert_eq!(output, vec![0xa0, 0xff]);
    }

    #[test]
    fn test_match_timeout_with_recorded_match() {
        // [01] has matched when the timeout cuts [01 02] short
        let tries = vec![
            Try::new(expect_expr(&[(1, 0xff)]), cmds(vec![send(&[0xa0])])),
            Try::new(
                expect_expr(&[(1, 0xff), (2, 0xff)]),
                cmds(vec![send(&[0xb0])]),
            ),
        ];
        let cmds = cmds(vec![Box::new(Match::new(tries, None))]);
        let (result, output) = run(cmds, vec![Some(&[1]), None]);
        assert!(result.is_ok(), "{:?}", result);
        assert_eq!(output, vec![0xa0]);
    }

    #[test]
    fn test_sizing_from_commands() {
        let tries = vec![
            Try::new(expect_expr(&[(1, 0xff)]), cmds(vec![])),
            Try::new(expect_expr(&[(1, 0xff), (2, 0xff)]), cmds(vec![])),
        ];
        let inner = cmds(vec![
            Box::new(Expect::new(expect_expr(&[(1, 0xff); 4]))),
            Box::new(Match::new(tries, None)),
        ]);
        let cmds = cmds(vec![Box::new(Loop::new(inner)), send(&[0])]);
        let sizing = cmds.match_sizing();
        // expect: 4 + 1; match: 2 + 3
        assert_eq!(sizing.insts, 10);
        assert_eq!(sizing.max_insts, 5);
        assert_eq!(sizing.max_horns, 2);
    }
}
