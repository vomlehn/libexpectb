//! Top level libexpectb command definitions

use crate::buffer::Buffer;
use crate::cmd::{Cmd, Cmds};
use crate::io::Io;
use crate::matcher::{Matcher, Outcome};
use crate::nfa::Program;
use crate::resolve::Size;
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
pub mod debug;
pub mod exit_watch;
pub mod expr;
pub mod fdio;
pub mod functions;
mod grammar_help;
mod inject;
pub mod interact;
pub mod io;
pub mod lexer;
pub mod matcher;
pub mod nfa;
pub mod parse;
pub mod parser_error;
pub mod parsing_error;
pub mod pattern;
pub mod procs;
pub mod resolve;
pub mod script;
pub mod send;
pub mod settings;
pub mod socket;
pub mod stack;
mod syntax_error;
#[cfg(any(test, feature = "test-util"))]
pub mod test_util;
pub mod value;
pub mod xtce;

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
    cmds: std::sync::Arc<Cmds>,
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
    /// The bit errors injected into what is read, from config input_ber
    input_errors: inject::BitErrors,
    /// The bit errors injected into what is written, from config
    /// output_ber
    output_errors: inject::BitErrors,
    /// The link messages are judged to cross, from config link_overhead
    /// and the I/O object
    link: inject::Link,
    /// The seed of the errors' random numbers, from config ber_seed
    ber_seed: u64,
    /// The errors' random numbers
    rng: inject::Rng,
    /// The value of each name the script binds, by slot
    values: Vec<Value>,
    /// The XTCE the script's `${...}` names come from, if the program
    /// gave one
    xtce: Option<Box<dyn xtce::Xtce>>,
    /// The functions the script may call
    functions: Functions,
    /// The bytes consumed by the command matching now, kept when it
    /// captures what it matched
    capture: Vec<u8>,
    /// For each slot, a buffer its bytes are kept in while it holds a
    /// value that has none, such as a number, so that the next bytes it
    /// holds go in it rather than in a new one
    spare: Vec<Vec<u8>>,
    /// For each slot, the elements of an array it held, kept while it
    /// holds another value, so that the next array it holds goes in them
    spare_nums: Vec<Vec<expr::Num>>,
    /// Where an array is worked out before it is stored, as it may be
    /// made from the slot's own
    num_scratch: Vec<expr::Num>,
    /// Where a value of several pieces is joined before it is stored
    scratch: Vec<u8>,
    /// True while a command that captures is matching
    capturing: bool,
    /// What cut the last command cut short short: the time or the reads
    /// running out, the end of the input, or more coming than it keeps
    last_cut: BytesKind,
    /// The most the last command overrun could keep
    last_most: usize,
    /// True for letters to match in either case, from config anycase
    anycase: bool,
    /// True for config log_file to append to the file it opens, as
    /// expect(1)'s log_file does; false to empty it first, as its
    /// -noappend does
    log_append: bool,
    /// True to log what is read even while log_user is off, as
    /// expect(1)'s log_file -a does
    log_all: bool,
    /// The commands to run when the script ends, as expect(1)'s exit
    /// -onexit gives, from the last on_exit that ran
    on_exit: Option<std::sync::Arc<Cmds>>,
    /// How send slow paces what it sends, from config slow: bytes at a
    /// time and the pause between, or None until it is set
    slow: Option<(usize, Duration)>,
    /// How send human paces what it sends, from config human, or None
    /// until it is set
    human: Option<SendHuman>,
    /// The file the conversation is logged to, as expect(1)'s log_file
    /// does, and its path
    log_file: Option<(File, std::sync::Arc<str>)>,
    /// The longest line expect_tty and expect_tty_secret take, as the
    /// script was compiled with, or None for no limit
    expect_tty_max: Option<usize>,
    /// Room for the program of a pattern that uses names, or of a command
    /// that expect_before or expect_after add to, compiled as it runs
    program: Program,
    /// Room for each argument of a call that is joined
    call_args: Vec<Value>,
    /// Room for the result of a call
    call_out: Vec<u8>,
    /// What config gives for the settings that describe the run, worked
    /// out once, before the run under MemAlloc::ParsingOnly
    described: Option<Described>,
    /// The memory limit the script was parsed with, for config to give,
    /// or None for no limit
    max_match_memory: Option<u64>,
    /// A random number, for the pauses of sending like a person typing
    random: u64,
    /// What expect_before adds to each expect and match, if anything
    before: Option<std::sync::Arc<cmd::Extra>>,
    /// What expect_after adds to each expect and match, if anything
    after: Option<std::sync::Arc<cmd::Extra>>,
    /// The deadline of the last command, which expect continue keeps
    /// when config continue_timer is on
    last_deadline: Option<Instant>,
    /// The deadline the next command keeps, after expect continue with
    /// config continue_timer on
    carry_deadline: Option<Instant>,
    /// For each slot, true if its value lost its oldest bytes to the most
    /// an expect or match keeps
    truncated: Vec<bool>,
    /// How many calls of procedures are running, one inside another
    depth: usize,
    /// What an interact in the script needs while it runs, if it has one,
    /// made before the run; taken while an interact runs
    interact_room: Option<interact::InteractRoom>,
    /// The lowest address of the stack of the thread running the script,
    /// once it runs, if it can be found, to stop calls before they
    /// overflow it
    stack_low: Option<usize>,
    /// True to check, at each call of a procedure, that the thread's stack
    /// has room for it, as RunOptions::stack_check asks
    stack_check: bool,
    /// The most an expect or match keeps of what came, unless it says
    /// otherwise, as expect(1)'s match_max, or None for no limit
    match_max: Option<usize>,
    /// What the command capturing now keeps
    capture_keep: Keep,
    /// True once the command capturing now has a winner, whose match is
    /// then all that is captured
    capture_matched: bool,
    /// True if what is captured lost bytes it should have had, the oldest,
    /// to the window
    capture_truncated: bool,
    /// The bytes the command capturing now has dropped, the oldest, to
    /// keep to its limit
    capture_dropped: usize,
}

/// What config gives for the settings that describe the run: where the
/// I/O object talks to, and who and where this is.
#[derive(Clone, Debug, Default)]
struct Described {
    /// What the I/O object says
    info: io::IoInfo,
    /// This machine's host name, if it can be had
    this_host: Option<String>,
    /// The login name of the user running the script, if it can be had
    this_user: Option<String>,
}

/// Writes to standard output and to the log file, if there is one,
/// ignoring a failure to write the log, as log_user does.
struct Tee<'a> {
    /// Standard output
    out: std::io::Stdout,
    /// The log file, if there is one
    log: Option<&'a mut File>,
}

impl std::io::Write for Tee<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let size = self.out.write(buf)?;
        if let Some(log) = &mut self.log {
            let _ = log.write_all(&buf[..size]);
        }
        Ok(size)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.out.flush()
    }
}

/// What an expect or match keeps of what came while it matches, worked
/// out from its sizes and the limits once the script runs.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Keep {
    /// The most bytes kept as they come, the newest, so that the match
    /// and what came are among them, or None for all
    pub window: Option<usize>,
    /// The most bytes of a match stored, the newest, or None for all
    pub matched: Option<usize>,
    /// The most bytes of what came stored when nothing matched, the
    /// newest, or None for all
    pub came: Option<usize>,
    /// The most that may come with nothing matched before the command is
    /// cut short by an overrun, or None for no limit
    pub overrun: Option<usize>,
}

/// A setting's value, borrowed.
enum Setting<'a> {
    /// A number, or None for no limit
    Number(Option<f64>),
    /// A setting that is on or off
    Bool(bool),
    /// Text, or None if it isn't known
    Text(Option<&'a [u8]>),
}

/// How to pace what is sent, as expect(1)'s send -s and send -h do, and
/// as send slow and send human do with config slow and config human.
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
    /// The most an expect or match keeps of what came, for its value and
    /// captures, unless it gives its own max, or None for no limit, as
    /// --match-max and expect(1)'s match_max
    pub match_max: Option<usize>,
    /// The longest line expect_tty and expect_tty_secret take, unless they
    /// give their own max, or None for no limit, as --expect-tty-max
    pub expect_tty_max: Option<usize>,
    /// When memory may be allocated, as --mem-alloc
    pub mem_alloc: alloc::MemAlloc,
    /// True, under MemAlloc::ParsingOnly, to check the run against the
    /// counts of alloc::Counting, which must then be the global
    /// allocator; false for a program that doesn't install it, whose
    /// commands and I/O object are still checked before the run
    pub check_allocation: bool,
    /// True to check, at each call of a procedure, that the stack of the
    /// thread running the script has room for it, so that calls nested
    /// too deep fail with an error rather than overflow the stack, which
    /// aborts the process; false to leave it out, as --stack-check=false
    pub stack_check: bool,
}

impl Default for RunOptions {
    /// Give expectb's defaults, which are expect(1)'s where it has them:
    /// the I/O object's read size, no limit on reads, a ten-second
    /// timeout, no trace, log_user on, 2000 bytes kept of what came, a
    /// line typed of up to 2000 bytes, memory allocated only until the
    /// script runs, checked, and each call's room on the stack checked.
    /// The more restrictive choice is the
    /// default, as expectb is for places where memory is short.
    fn default() -> RunOptions {
        RunOptions {
            read_size: None,
            max_retries: None,
            timeout: Some(Duration::from_secs(10)),
            verbose: 0,
            log_user: true,
            match_max: Some(DEFAULT_MATCH_MAX),
            expect_tty_max: Some(DEFAULT_EXPECT_TTY_MAX),
            mem_alloc: alloc::MemAlloc::ParsingOnly,
            check_allocation: true,
            stack_check: true,
        }
    }
}

/// What a read from the I/O object gave.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Read {
    /// Nothing came in time
    Timeout,
    /// The input ended
    Eof,
    /// A message came, but was dropped, as an injected error would have
    /// spoilt it
    Dropped,
    /// Bytes came, which are in the input buffer
    Data,
}

/// What reading the rest of a packet whose size varies came to, after its
/// prefix matched.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Measured {
    /// The whole packet came, and is captured
    Whole,
    /// The bytes aren't a packet of the container
    Not,
    /// A timeout, the end of the input or a packet longer than can be
    /// kept cut it short, as last_cut says
    Cut,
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
    /// More came than the command keeps, with nothing matched
    Overrun,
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
            BytesKind::Overrun => Value::Overrun(bytes),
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
            Value::Overrun(_) => Some(BytesKind::Overrun),
            _ => None,
        }
    }
}

/// Check, when libexpectb is compiled, that a compiled script's commands
/// can be shared between threads, and that a run, the functions it calls,
/// its I/O object and its XTCE can be moved to another, as can a Script,
/// which may also be shared, its XTCE being behind a lock.
const _: () = {
    /// Accept a type that is Send and Sync.
    fn send_sync<T: Send + Sync>() {}
    /// Accept a type that is Send.
    fn send<T: Send>() {}
    let _ = send_sync::<cmd::Cmds>;
    let _ = send::<functions::Functions>;
    let _ = send::<Box<dyn io::Io>>;
    let _ = send::<Box<dyn xtce::Xtce>>;
    let _ = send::<xtce::Codec>;
    let _ = send_sync::<xtce::XtceDoc>;
    let _ = send::<Expectb>;
    let _ = send_sync::<script::Script>;
};

/// The most an expect or match keeps of what came, by default, as
/// expect(1)'s match_max
pub const DEFAULT_MATCH_MAX: usize = 2000;

/// The longest line expect_tty and expect_tty_secret take, by default:
/// expect(1)'s match_max, which limits its expect_user too
pub const DEFAULT_EXPECT_TTY_MAX: usize = 2000;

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
        expectb.match_max = options.match_max;
        expectb.max_match_memory = expectb.cmds.match_limit();
        expectb.checked = options.check_allocation;
        expectb.stack_check = options.stack_check;
        expectb.make_interact_room();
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
        // Injected errors differ from run to run unless config ber_seed
        // sets the seed
        let ber_seed = inject::default_seed();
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
            cmds: std::sync::Arc::new(cmds),
            mem_alloc: alloc::MemAlloc::Any,
            checked: true,
            checking: false,
            run_start: None,
            buffer: Buffer::new(read_size),
            matcher,
            log_user: false,
            keep_timer: false,
            input_errors: inject::BitErrors::default(),
            output_errors: inject::BitErrors::default(),
            link: inject::Link::default(),
            ber_seed,
            rng: inject::Rng::new(ber_seed),
            values,
            xtce: None,
            functions: Functions::builtin(),
            capture: Vec::new(),
            spare: vec![Vec::new(); slots],
            spare_nums: vec![Vec::new(); slots],
            num_scratch: Vec::new(),
            scratch: Vec::new(),
            capturing: false,
            last_cut: BytesKind::Timeout,
            last_most: 0,
            anycase: false,
            log_append: true,
            log_all: false,
            on_exit: None,
            slow: None,
            human: None,
            log_file: None,
            expect_tty_max: None,
            program: Program::default(),
            call_args: Vec::new(),
            call_out: Vec::new(),
            described: None,
            max_match_memory: None,
            before: None,
            after: None,
            last_deadline: None,
            carry_deadline: None,
            truncated: vec![false; slots],
            depth: 0,
            interact_room: None,
            stack_low: None,
            stack_check: true,
            match_max: Some(DEFAULT_MATCH_MAX),
            capture_keep: Keep::default(),
            capture_matched: false,
            capture_truncated: false,
            capture_dropped: 0,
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
            let match_max = self.sizing_match_max();
            wrong.extend(
                self.cmds
                    .parsing_only_problems(match_max, self.expect_tty_max),
            );
            let room = self.cmds.run_room().clone();
            if !wrong.is_empty() {
                let line = self
                    .cmds
                    .first_problem_line(match_max, self.expect_tty_max);
                return Err(ExpectbExecutorError::CantKeepParsingOnly(
                    wrong.join("; "),
                    line.unwrap_or(0),
                ));
            }
            // Room for each name's longest value, and for joining and
            // capturing the longest, now that the limits are known
            let (match_max, tty_max) = (
                match_max.map(|n| n as u64),
                self.expect_tty_max.map(|n| n as u64),
            );
            let bytes = |size: Size| {
                size.eval(match_max, tty_max).unwrap_or(0) as usize
            };
            let sizes: Vec<Option<usize>> = self
                .cmds
                .slot_sizes()
                .iter()
                .map(|size| size.map(bytes))
                .collect();
            let largest = sizes.iter().flatten().copied().max().unwrap_or(0);
            // Room for each array a slot holds, and for working one out
            let elems = self.cmds.slot_elems().to_vec();
            for (slot, n) in elems.iter().enumerate() {
                if *n > 0 {
                    self.spare_nums[slot].reserve(*n);
                }
            }
            self.num_scratch
                .reserve(elems.iter().copied().max().unwrap_or(0));
            for (slot, size) in sizes.iter().enumerate() {
                if let Some(size) = size {
                    let buffer = match &mut self.values[slot] {
                        Value::Bytes(b)
                        | Value::NoMatch(b)
                        | Value::Timeout(b)
                        | Value::Eof(b)
                        | Value::Overrun(b) => b,
                        _ => &mut self.spare[slot],
                    };
                    buffer.reserve(*size);
                }
            }
            // What a command keeps comes into a window that also holds a
            // read past a match, and drops the oldest bytes a block at a
            // time, so it needs room for twice that
            let window = bytes(room.capture) + self.buffer.size();
            self.capture.reserve(2 * window.max(largest));
            // A line typed is read into the scratch buffer, a byte past
            // the longest it may be before it is refused
            let tty = self.expect_tty_max.map_or(0, |n| n + 1);
            self.scratch
                .reserve(largest.max(bytes(self.cmds.scratch_size())).max(tty));
            let (insts, horns) =
                (bytes(room.program.insts), room.program.horns as usize);
            self.program.reserve(insts, horns);
            self.matcher.reserve(insts, horns);
            self.buffer.reserve(bytes(room.peek));
            self.call_out.reserve(bytes(room.call_out));
            self.call_args = room
                .call_args
                .iter()
                .map(|n| Value::Bytes(Vec::with_capacity(bytes(*n))))
                .collect();
            self.described = Some(self.describe());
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
        extra: Option<std::sync::Arc<cmd::Extra>>,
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
        Option<std::sync::Arc<cmd::Extra>>,
        Option<std::sync::Arc<cmd::Extra>>,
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

    /// Give every slot's value, for compiling a pattern that uses names.
    ///
    /// # Returns
    ///
    /// The values, by slot.
    pub(crate) fn values(&self) -> &[Value] {
        &self.values
    }

    /// Take the room for a program compiled as the script runs, to
    /// compile into; put_program() gives it back.
    ///
    /// # Returns
    ///
    /// The program.
    pub(crate) fn take_program(&mut self) -> Program {
        std::mem::take(&mut self.program)
    }

    /// Give back the room take_program() took.
    ///
    /// # Arguments
    ///
    /// * `program` - The program
    pub(crate) fn put_program(&mut self, program: Program) {
        self.program = program;
    }

    /// Take the scratch buffer, emptied; put_scratch() gives it back.
    ///
    /// # Returns
    ///
    /// The buffer.
    pub(crate) fn take_scratch(&mut self) -> Vec<u8> {
        let mut scratch = std::mem::take(&mut self.scratch);
        scratch.clear();
        scratch
    }

    /// Give back the buffer take_scratch() took.
    ///
    /// # Arguments
    ///
    /// * `scratch` - The buffer
    pub(crate) fn put_scratch(&mut self, scratch: Vec<u8>) {
        self.scratch = scratch;
    }

    /// Take the room for the arguments of a call that are joined;
    /// put_call_args() gives it back.
    ///
    /// # Returns
    ///
    /// The room, a value for each argument.
    pub(crate) fn take_call_args(&mut self) -> Vec<Value> {
        std::mem::take(&mut self.call_args)
    }

    /// Give back the room take_call_args() took.
    ///
    /// # Arguments
    ///
    /// * `args` - The room
    pub(crate) fn put_call_args(&mut self, args: Vec<Value>) {
        self.call_args = args;
    }

    /// Take the room for a call's result; put_call_out() gives it back.
    ///
    /// # Returns
    ///
    /// The buffer.
    pub(crate) fn take_call_out(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.call_out)
    }

    /// Give back the buffer take_call_out() took.
    ///
    /// # Arguments
    ///
    /// * `out` - The buffer
    pub(crate) fn put_call_out(&mut self, out: Vec<u8>) {
        self.call_out = out;
    }

    /// Take the table of functions, so that a function can be called with
    /// arguments borrowed from the script; put_functions() gives it back.
    ///
    /// # Returns
    ///
    /// The table.
    pub(crate) fn take_functions(&mut self) -> Functions {
        std::mem::take(&mut self.functions)
    }

    /// Say what kind of value a function in the table gives.
    ///
    /// # Arguments
    ///
    /// * `name` - The function's name
    ///
    /// # Returns
    ///
    /// What it gives, or None if it isn't in the table.
    pub(crate) fn function_gives(
        &self,
        name: &str,
    ) -> Option<functions::Gives> {
        self.functions.get(name).map(|f| f.gives)
    }

    /// Give back the table take_functions() took.
    ///
    /// # Arguments
    ///
    /// * `functions` - The table
    pub(crate) fn put_functions(&mut self, functions: Functions) {
        self.functions = functions;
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
    /// Give the script the XTCE its `${...}` names come from: the one it
    /// was compiled with.
    ///
    /// # Arguments
    ///
    /// * `xtce` - The XTCE
    pub fn set_xtce(&mut self, xtce: Box<dyn xtce::Xtce>) {
        self.xtce = Some(xtce);
    }

    /// Take back the XTCE given with set_xtce(), once the script has run,
    /// to run the script again with it: its current values are kept.
    ///
    /// # Returns
    ///
    /// The XTCE, or None if none was given.
    pub fn release_xtce(&mut self) -> Option<Box<dyn xtce::Xtce>> {
        self.xtce.take()
    }

    /// Give an XTCE parameter's current value.
    ///
    /// # Arguments
    ///
    /// * `id` - The parameter's handle
    ///
    /// # Returns
    ///
    /// The value, or None if it has none, or there is no XTCE.
    pub(crate) fn xtce_get(
        &self,
        id: xtce::XtceId,
    ) -> Option<xtce::XtceValue<'_>> {
        self.xtce.as_ref()?.get(id)
    }

    /// Take the XTCE out, to use it while the script's values are worked
    /// out; put_xtce() puts it back.
    ///
    /// # Arguments
    ///
    /// * `line` - The line using it, for the error
    ///
    /// # Returns
    ///
    /// The XTCE.
    ///
    /// # Errors
    ///
    /// Returns an error if the program gave none.
    pub(crate) fn take_xtce(
        &mut self,
        line: usize,
    ) -> Result<Box<dyn xtce::Xtce>, ExpectbExecutorError> {
        self.xtce.take().ok_or_else(|| {
            ExpectbExecutorError::AtLine(
                line,
                "the script uses XTCE, but no XTCE was given to run it with"
                    .to_string(),
            )
        })
    }

    /// Give the XTCE the script runs with, to look at.
    ///
    /// # Returns
    ///
    /// The XTCE, or None if there is none.
    pub(crate) fn xtce_ref(&self) -> Option<&dyn xtce::Xtce> {
        self.xtce.as_deref()
    }

    /// Put back the XTCE take_xtce() took.
    ///
    /// # Arguments
    ///
    /// * `xtce` - The XTCE
    pub(crate) fn put_xtce(&mut self, xtce: Box<dyn xtce::Xtce>) {
        self.xtce = Some(xtce);
    }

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
        self.truncated[slot] = false;
        let old = std::mem::replace(&mut self.values[slot], value);
        // A buffer the new value doesn't need is kept for the next bytes,
        // or the next array
        if let Value::Array(a) = old {
            if !matches!(self.values[slot], Value::Array(_)) {
                self.spare_nums[slot] = a.data;
            }
            return;
        }
        if self.values[slot].received().is_none() {
            if let Some(buffer) = old.into_bytes() {
                self.spare[slot] = buffer;
            }
        }
    }

    /// Store an array in a slot, in the room made for its elements, as
    /// it is worked out: in the scratch room first, as it may be made
    /// from the slot's own elements.
    ///
    /// # Arguments
    ///
    /// * `slot` - The slot
    /// * `elem` - The type of its elements
    /// * `fill` - Works out the elements, pushing each
    ///
    /// # Errors
    ///
    /// Returns the error fill gives.
    pub(crate) fn store_nums(
        &mut self,
        slot: usize,
        elem: expr::NumType,
        fill: impl FnOnce(
            &Expectb,
            &mut Vec<expr::Num>,
        ) -> Result<(), ExpectbExecutorError>,
    ) -> Result<(), ExpectbExecutorError> {
        let mut scratch = std::mem::take(&mut self.num_scratch);
        scratch.clear();
        let result = fill(self, &mut scratch);
        if result.is_ok() {
            let mut data = match std::mem::replace(
                &mut self.values[slot],
                Value::NoneValue,
            ) {
                Value::Array(a) => a.data,
                other => {
                    if let Some(buffer) = other.into_bytes() {
                        self.spare[slot] = buffer;
                    }
                    std::mem::take(&mut self.spare_nums[slot])
                }
            };
            data.clear();
            data.extend_from_slice(&scratch);
            self.values[slot] = Value::Array(value::ArrayValue { elem, data });
            self.truncated[slot] = false;
        }
        self.num_scratch = scratch;
        result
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
        self.truncated[slot] = false;
    }

    /// Store what the last expect or match captured in a slot.
    ///
    /// # Arguments
    ///
    /// * `slot` - The slot
    /// * `kind` - The kind of value: bytes, if it matched
    pub(crate) fn store_capture(&mut self, slot: usize, kind: BytesKind) {
        self.store_capture_at_most(slot, kind, None);
    }

    /// Store the newest of what the last expect or match captured in a
    /// slot, up to what the command keeps for a match, or for what came
    /// when nothing matched, marking it truncated if bytes were dropped.
    ///
    /// # Arguments
    ///
    /// * `slot` - The slot
    /// * `kind` - The kind of value: bytes, if it matched
    /// * `most` - The most bytes to store besides, or None
    pub(crate) fn store_capture_at_most(
        &mut self,
        slot: usize,
        kind: BytesKind,
        most: Option<usize>,
    ) {
        let keep = match kind {
            BytesKind::Bytes => self.capture_keep.matched,
            _ => self.capture_keep.came,
        };
        let most = match (keep, most) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        let skip =
            most.map_or(0, |most| self.capture.len().saturating_sub(most));
        let mut buffer = self.slot_buffer(slot);
        buffer.extend_from_slice(&self.capture[skip..]);
        self.values[slot] = kind.wrap(buffer);
        self.truncated[slot] = self.capture_truncated || skip > 0;
    }

    /// Say whether a slot's value lost its oldest bytes to the most an
    /// expect or match keeps.
    ///
    /// # Arguments
    ///
    /// * `slot` - The slot
    ///
    /// # Returns
    ///
    /// True if it did.
    pub(crate) fn is_truncated(&self, slot: usize) -> bool {
        self.truncated[slot]
    }

    /// Mark a slot's value as truncated, or not, as a copy of a value
    /// that was is.
    ///
    /// # Arguments
    ///
    /// * `slot`      - The slot
    /// * `truncated` - True if it is
    pub(crate) fn set_truncated(&mut self, slot: usize, truncated: bool) {
        self.truncated[slot] = truncated;
    }

    /// Give the most an expect or match keeps of what came, unless it
    /// says otherwise.
    ///
    /// # Returns
    ///
    /// The number of bytes, or None for no limit.
    pub fn match_max(&self) -> Option<usize> {
        self.match_max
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
    /// * `pace` - How to pace it, or None to send it all at once
    ///
    /// # Errors
    ///
    /// Returns an error naming a piece that isn't bytes, or if the write
    /// fails.
    pub(crate) fn send_joined(
        &mut self,
        expr: &value::ValueExpr,
        pace: Option<Pace>,
    ) -> Result<(), ExpectbExecutorError> {
        let mut scratch = std::mem::take(&mut self.scratch);
        scratch.clear();
        let result = expr
            .join_into(self, &mut scratch)
            .and_then(|_| self.send_bytes(&scratch, pace));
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

    /// Stop capturing: what is captured is the winner's match, or, if
    /// nothing matched, what came, the newest within the window.
    /// Say whether what was captured, once a try has won, is the XTCE
    /// container its pattern is: bytes can match a container's pattern
    /// without being one, as a packet whose CRC is wrong does.
    ///
    /// # Arguments
    ///
    /// * `container` - The container's handle
    /// * `line`      - The line of the command, for an error
    ///
    /// # Returns
    ///
    /// True if the bytes decode as the container.
    ///
    /// # Errors
    ///
    /// Returns an error if the script has no XTCE to check with, or the
    /// container uses something expectb's XTCE can't handle.
    pub(crate) fn captured_decodes(
        &mut self,
        container: crate::xtce::XtceId,
        line: usize,
    ) -> Result<bool, ExpectbExecutorError> {
        let mut xtce = self.take_xtce(line)?;
        let checked = xtce.check(container, &self.capture);
        self.put_xtce(xtce);
        decodes(checked, line)
    }

    pub(crate) fn end_capture(&mut self) {
        self.capturing = false;
        if !self.capture_matched {
            self.capture_truncated = self.capture_dropped > 0;
        }
    }

    /// Give the table of functions, to call one.
    ///
    /// # Returns
    ///
    /// The table.
    pub fn functions_mut(&mut self) -> &mut Functions {
        &mut self.functions
    }

    /// Set whether letters match in either case, the input's or the
    /// pattern's, in every expect and match, as config anycase does.
    ///
    /// # Arguments
    ///
    /// * `on` - True to match so
    pub fn set_anycase(&mut self, on: bool) {
        self.anycase = on;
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
        self.open_log_file(path.map(std::sync::Arc::from))
    }

    /// Start or stop logging the conversation to a file, as config
    /// log_file does, sharing the path rather than copying it. Opening
    /// the file allocates nothing, for a path of the usual length.
    ///
    /// # Arguments
    ///
    /// * `path` - The file, or None to stop logging
    ///
    /// # Errors
    ///
    /// Returns an error if the file can't be opened.
    pub(crate) fn open_log_file(
        &mut self,
        path: Option<std::sync::Arc<str>>,
    ) -> Result<(), ExpectbExecutorError> {
        self.log_file = match path {
            None => None,
            Some(path) => {
                let file = std::fs::OpenOptions::new()
                    .append(self.log_append)
                    .write(true)
                    .truncate(!self.log_append)
                    .create(true)
                    .open(&*path)
                    .map_err(|e| {
                        ExpectbExecutorError::OpenFailed(path.to_string(), e)
                    })?;
                Some((file, path))
            }
        };
        Ok(())
    }

    /// Say whether config log_file appends to the file it opens, or
    /// empties it first, as expect(1)'s log_file -noappend does.
    ///
    /// # Arguments
    ///
    /// * `on` - True to append, false to empty it
    pub fn set_log_append(&mut self, on: bool) {
        self.log_append = on;
    }

    /// Say whether what is read is logged even while log_user is off, as
    /// expect(1)'s log_file -a does.
    ///
    /// # Arguments
    ///
    /// * `on` - True to log it all, false to log what log_user shows
    pub fn set_log_all(&mut self, on: bool) {
        self.log_all = on;
    }

    /// Set the most an expect or match keeps of what came, for those that
    /// give no max of their own, as expect(1)'s match_max does.
    ///
    /// # Arguments
    ///
    /// * `max` - The bytes, or None for no limit
    pub fn set_match_max(&mut self, max: Option<usize>) {
        self.match_max = max;
    }

    /// Give the match_max memory is sized for: the largest the run starts
    /// with or any config match_max in the script sets, or None if any of
    /// them is none.
    ///
    /// # Returns
    ///
    /// The bytes, or None for no limit.
    fn sizing_match_max(&self) -> Option<usize> {
        self.cmds.most_match_max(self.match_max)
    }

    /// Record the commands to run when the script ends, in place of any
    /// recorded before, as expect(1)'s exit -onexit does.
    ///
    /// # Arguments
    ///
    /// * `cmds` - The commands
    pub(crate) fn set_on_exit(&mut self, cmds: std::sync::Arc<Cmds>) {
        self.on_exit = Some(cmds);
    }

    /// Make what an interact in the script needs while it runs, if it has
    /// one, so that it allocates nothing then.
    fn make_interact_room(&mut self) {
        let Some(needs) = self.cmds.run_room().interact else {
            return;
        };
        let limit = self.sizing_match_max().map(|n| n as u64);
        let tty = self.expect_tty_max.map(|n| n as u64);
        let size = |s: resolve::Size, default: usize| {
            s.eval(limit, tty).map_or(default, |n| n as usize)
        };
        self.interact_room = Some(interact::InteractRoom::new(
            &needs.input,
            &needs.output,
            size(needs.held, 0),
            size(needs.window, DEFAULT_MATCH_MAX),
            self.buffer.size(),
        ));
    }

    /// Take what an interact needs while it runs.
    ///
    /// # Returns
    ///
    /// The room, or None if the script has no interact, or one is running.
    pub(crate) fn take_interact_room(
        &mut self,
    ) -> Option<interact::InteractRoom> {
        self.interact_room.take()
    }

    /// Put back what take_interact_room() gave.
    ///
    /// # Arguments
    ///
    /// * `room` - The room
    pub(crate) fn put_interact_room(&mut self, room: interact::InteractRoom) {
        self.interact_room = Some(room);
    }

    /// Give the file descriptor the I/O object's input arrives on.
    ///
    /// # Returns
    ///
    /// The descriptor, or None if it has none to wait on.
    pub(crate) fn io_fd(&self) -> Option<std::os::unix::io::RawFd> {
        self.io.raw_fd()
    }

    /// Say whether the I/O object is standard input and output.
    ///
    /// # Returns
    ///
    /// True if it is.
    pub(crate) fn io_is_stdio(&self) -> bool {
        self.io.is_stdio()
    }

    /// Say whether Enter reaches the I/O object as a newline in an
    /// interactive session.
    ///
    /// # Returns
    ///
    /// True if it does.
    pub(crate) fn io_enter_is_newline(&self) -> bool {
        self.io.enter_is_newline()
    }

    /// Say whether config anycase is on.
    ///
    /// # Returns
    ///
    /// True if it is.
    pub(crate) fn anycase(&self) -> bool {
        self.anycase
    }

    /// Give the bytes read from the I/O object that nothing has used yet.
    ///
    /// # Returns
    ///
    /// The bytes.
    pub(crate) fn unused_input(&self) -> &[u8] {
        self.buffer.unused()
    }

    /// Mark bytes read from the I/O object as used.
    ///
    /// # Arguments
    ///
    /// * `n` - How many, from the first unused
    pub(crate) fn use_input(&mut self, n: usize) {
        for _ in 0..n {
            self.buffer.advance();
        }
    }

    /// Send bytes to the I/O object, all of them.
    ///
    /// # Arguments
    ///
    /// * `bytes` - The bytes
    ///
    /// # Errors
    ///
    /// Returns an error if a write fails.
    pub(crate) fn io_send(
        &mut self,
        mut bytes: &[u8],
    ) -> Result<(), ExpectbExecutorError> {
        while !bytes.is_empty() {
            let n = self.io.write(bytes)?;
            bytes = &bytes[n..];
        }
        Ok(())
    }

    /// Give the script, shared, for a call to find a procedure's body in
    /// while the script runs.
    ///
    /// # Returns
    ///
    /// The script.
    pub(crate) fn script(&self) -> std::sync::Arc<Cmds> {
        std::sync::Arc::clone(&self.cmds)
    }

    /// Start a call of a procedure, inside any running.
    ///
    /// # Arguments
    ///
    /// * `name` - The procedure
    /// * `line` - The line of the call
    ///
    /// # Errors
    ///
    /// Returns TooDeep if calls would nest deeper than procs::MAX_DEPTH,
    /// or StackShort if, with the stack checked, the call would leave less
    /// than stack::MARGIN of the thread's stack.
    pub(crate) fn enter_call(
        &mut self,
        name: &str,
        line: usize,
    ) -> Result<(), ExpectbExecutorError> {
        if self.depth >= procs::MAX_DEPTH {
            return Err(ExpectbExecutorError::TooDeep(name.to_string(), line));
        }
        let short = self
            .stack_low
            .is_some_and(|low| stack::left(low) < stack::MARGIN);
        if short {
            return Err(ExpectbExecutorError::StackShort(
                name.to_string(),
                line,
            ));
        }
        self.depth += 1;
        Ok(())
    }

    /// End a call of a procedure.
    pub(crate) fn leave_call(&mut self) {
        self.depth = self.depth.saturating_sub(1);
    }

    /// Save the values of slots, as a call of a recursive procedure does
    /// with the slots its body binds. This allocates, which is why such a
    /// script doesn't run under MemAlloc::ParsingOnly.
    ///
    /// # Arguments
    ///
    /// * `slots` - The slots
    ///
    /// # Returns
    ///
    /// Their values and whether each is truncated.
    pub(crate) fn save_slots(
        &self,
        slots: std::ops::Range<usize>,
    ) -> Vec<(Value, bool)> {
        slots
            .map(|slot| (self.values[slot].clone(), self.truncated[slot]))
            .collect()
    }

    /// Put back the values of slots that save_slots() saved.
    ///
    /// # Arguments
    ///
    /// * `slots` - The slots
    /// * `saved` - What save_slots() gave
    pub(crate) fn restore_slots(
        &mut self,
        slots: std::ops::Range<usize>,
        saved: Vec<(Value, bool)>,
    ) {
        for (slot, (value, truncated)) in slots.zip(saved) {
            self.values[slot] = value;
            self.truncated[slot] = truncated;
        }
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
        let described;
        let described = match &self.described {
            Some(d) => d,
            None => {
                described = self.describe();
                &described
            }
        };
        Some(match self.setting_text(name, described)? {
            Setting::Number(n) => number(n),
            Setting::Bool(b) => Value::Num(expr::Num::bool(b)),
            Setting::Text(t) => {
                t.map_or(Value::NoneValue, |t| Value::Bytes(t.to_vec()))
            }
        })
    }

    /// Work out what config gives for the settings that describe the
    /// run: what the I/O object says, and the host and user. Copying the
    /// I/O object's addresses allocates, so it is done before the run
    /// under MemAlloc::ParsingOnly, and only when asked otherwise.
    ///
    /// # Returns
    ///
    /// What they are.
    fn describe(&self) -> Described {
        Described {
            info: self.io.describe(),
            this_host: this_host(),
            this_user: this_user(),
        }
    }

    /// Give a setting, without copying it.
    ///
    /// # Arguments
    ///
    /// * `name`      - The setting
    /// * `described` - The settings that describe the run
    ///
    /// # Returns
    ///
    /// The setting, or None if there is no such setting.
    fn setting_text<'a>(
        &'a self,
        name: &str,
        described: &'a Described,
    ) -> Option<Setting<'a>> {
        let text = |t: Option<&'a str>| Setting::Text(t.map(str::as_bytes));
        let info = &described.info;
        Some(match name {
            "timeout" => Setting::Number(
                self.timeout
                    .map(|t| t.tv_sec() as f64 + t.tv_nsec() as f64 / 1e9),
            ),
            "max_retries" => Setting::Number(self.max_retries.map(f64::from)),
            "log_user" => Setting::Bool(self.log_user),
            "anycase" => Setting::Bool(self.anycase),
            "log_append" => Setting::Bool(self.log_append),
            "log_all" => Setting::Bool(self.log_all),
            "slow.Bytes" => Setting::Number(self.slow.map(|(n, _)| n as f64)),
            "slow.Seconds" => {
                Setting::Number(self.slow.map(|(_, d)| d.as_secs_f64()))
            }
            "human.Average" => Setting::Number(self.human.map(|h| h.average)),
            "human.WordAverage" => Setting::Number(self.human.map(|h| h.word)),
            "human.Variability" => {
                Setting::Number(self.human.map(|h| h.variability))
            }
            "human.Min" => Setting::Number(self.human.map(|h| h.min)),
            "human.Max" => Setting::Number(self.human.map(|h| h.max)),
            "continue_timer" => Setting::Bool(self.keep_timer),
            "input_ber" => Setting::Number(Some(self.input_errors.ber())),
            "output_ber" => Setting::Number(Some(self.output_errors.ber())),
            "link_overhead" => {
                Setting::Number(self.link.setting().map(|n| n as f64))
            }
            "ber_seed" => Setting::Number(Some(self.ber_seed as f64)),
            "read_size" => Setting::Number(Some(self.buffer.size() as f64)),
            "max_match_memory" => {
                Setting::Number(self.max_match_memory.map(|n| n as f64))
            }
            "expect_tty_max" => {
                Setting::Number(self.expect_tty_max.map(|n| n as f64))
            }
            "match_max" => Setting::Number(self.match_max.map(|n| n as f64)),
            "log_file" => text(self.log_file.as_ref().map(|(_, p)| &**p)),
            "host" => text(
                info.peer_host.as_deref().or(described.this_host.as_deref()),
            ),
            "user" => text(described.this_user.as_deref()),
            "peer_host" => text(info.peer_host.as_deref()),
            "peer_port" => Setting::Number(info.peer_port.map(f64::from)),
            "local_host" => text(info.local_host.as_deref()),
            "local_port" => Setting::Number(info.local_port.map(f64::from)),
            _ => return None,
        })
    }

    /// Store a setting's value in a slot, for `$x = config name;`, reusing
    /// the slot's buffer for text, so that nothing is allocated if it has
    /// room.
    ///
    /// # Arguments
    ///
    /// * `slot` - The slot
    /// * `name` - The setting
    ///
    /// # Returns
    ///
    /// False if there is no such setting.
    pub(crate) fn store_setting(&mut self, slot: usize, name: &str) -> bool {
        if self.described.is_none() {
            self.described = Some(self.describe());
        }
        let described = self.described.take().unwrap_or_default();
        let mut buffer = std::mem::take(&mut self.scratch);
        buffer.clear();
        // The value, or None for text, which is put in the buffer
        let value = match self.setting_text(name, &described) {
            None => None,
            Some(Setting::Number(n)) => {
                Some(Some(n.map_or(Value::NoneValue, Value::Number)))
            }
            Some(Setting::Bool(b)) => {
                Some(Some(Value::Num(expr::Num::bool(b))))
            }
            Some(Setting::Text(None)) => Some(Some(Value::NoneValue)),
            Some(Setting::Text(Some(text))) => {
                buffer.extend_from_slice(text);
                Some(None)
            }
        };
        let found = value.is_some();
        match value {
            None => {}
            Some(Some(value)) => self.set_value(slot, value),
            Some(None) => self.store_bytes(slot, BytesKind::Bytes, &buffer),
        }
        self.scratch = buffer;
        self.described = Some(described);
        found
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
        let size = inject::write(
            &mut *self.io,
            &mut self.link,
            &mut self.output_errors,
            &mut self.rng,
            bytes,
        )?;
        if size != bytes.len() {
            return Err(ExpectbExecutorError::IoSizeError(bytes.len(), size));
        }
        Ok(())
    }

    /// Write bytes to the I/O object, with the errors config output_ber
    /// asks for.
    ///
    /// # Arguments
    ///
    /// * `bytes` - The bytes
    ///
    /// # Returns
    ///
    /// The number of bytes written.
    ///
    /// # Errors
    ///
    /// Returns an error if the write fails.
    fn write_io(
        &mut self,
        bytes: &[u8],
    ) -> Result<usize, ExpectbExecutorError> {
        inject::write(
            &mut *self.io,
            &mut self.link,
            &mut self.output_errors,
            &mut self.rng,
            bytes,
        )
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
        let size = self.write_io(bytes)?;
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

    /// Write output the script prints to standard output, and to the log
    /// file if there is one, a piece at a time, as a writer gives it.
    ///
    /// # Arguments
    ///
    /// * `write` - Writes the output, given the script and where to
    ///
    /// # Errors
    ///
    /// Returns an error if writing to standard output fails.
    pub(crate) fn print_stdout_with(
        &mut self,
        write: impl FnOnce(&Expectb, &mut dyn std::io::Write) -> std::io::Result<()>,
    ) -> Result<(), ExpectbExecutorError> {
        use std::io::Write;
        let mut log = self.log_file.take();
        let result = {
            let mut out = Tee {
                out: std::io::stdout(),
                log: log.as_mut().map(|(file, _)| file),
            };
            write(self, &mut out).and_then(|_| out.flush())
        };
        self.log_file = log;
        result?;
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

    /// Write output to the log file alone, if there is one, a piece at a
    /// time, as a writer gives it, as expect(1)'s send_log does. A failure
    /// to write is ignored, as it is for the rest of the log.
    ///
    /// # Arguments
    ///
    /// * `write` - Writes the output, given the script and where to
    pub(crate) fn log_with(
        &mut self,
        write: impl FnOnce(&Expectb, &mut dyn std::io::Write) -> std::io::Result<()>,
    ) {
        if let Some((mut file, path)) = self.log_file.take() {
            let _ = write(self, &mut file);
            self.log_file = Some((file, path));
        }
    }

    /// Start capturing what the next command takes in.
    ///
    /// # Arguments
    ///
    /// * `keep` - What it keeps
    pub(crate) fn start_capture(&mut self, keep: Keep) {
        self.capture.clear();
        self.capturing = true;
        self.capture_keep = keep;
        self.capture_matched = false;
        self.capture_truncated = false;
        self.capture_dropped = 0;
    }

    /// Give the size of a read, for the window of what is captured, which
    /// must also hold the bytes read after a match, until they are given
    /// back.
    ///
    /// # Returns
    ///
    /// The number of bytes.
    pub(crate) fn window_slack(&self) -> usize {
        self.buffer.size()
    }

    /// Work out a size the resolver gave in terms of the limits, now that
    /// they are known.
    ///
    /// # Arguments
    ///
    /// * `size` - The size
    ///
    /// # Returns
    ///
    /// The number of bytes, or None if it uses a limit that is none.
    pub(crate) fn size_bytes(&self, size: Size) -> Option<usize> {
        size.eval(
            self.match_max.map(|n| n as u64),
            self.expect_tty_max.map(|n| n as u64),
        )
        .map(|n| n as usize)
    }

    /// Add a byte to what is captured, dropping the oldest a block at a
    /// time once there are twice the limit, so that the buffer needs no
    /// more room than that.
    ///
    /// # Arguments
    ///
    /// * `byte` - The byte
    fn capture_byte(&mut self, byte: u8) {
        if let Some(limit) = self.capture_keep.window {
            if self.capture.len() >= 2 * limit.max(1) {
                let extra = self.capture.len() - limit;
                self.capture.copy_within(extra.., 0);
                self.capture.truncate(limit);
                self.capture_dropped += extra;
            }
        }
        self.capture.push(byte);
    }

    /// Read the rest of a packet of an XTCE container whose size varies,
    /// once its prefix has matched and is what was captured: ask the XTCE
    /// how long it is, take its bytes from the input, reading more as it
    /// needs, by the deadline of the command, and add them to the
    /// capture. A datagram is one packet, so what is left of it must be
    /// exactly the rest.
    ///
    /// # Arguments
    ///
    /// * `container` - The container's handle
    /// * `most`      - The most bytes a packet of it can have, if known
    /// * `line`      - The line of the command, for an error
    ///
    /// # Returns
    ///
    /// What came of it.
    ///
    /// # Errors
    ///
    /// Returns an error if the script has no XTCE, or a read fails.
    pub(crate) fn take_measured(
        &mut self,
        container: crate::xtce::XtceId,
        most: Option<usize>,
        line: usize,
    ) -> Result<Measured, ExpectbExecutorError> {
        use crate::xtce::Measure;
        // The command's own limit on what it keeps applies too
        let most = match (most, self.capture_keep.matched) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        loop {
            let mut xtce = self.take_xtce(line)?;
            let measure = xtce.measure(container, &self.capture);
            self.put_xtce(xtce);
            let have = self.capture.len();
            let left = self.buffer.unused().len();
            let need = match measure {
                Measure::Not => None,
                Measure::Length(n) if n < have => None,
                Measure::Length(n) => Some(n - have),
                Measure::Need(n) => Some(n),
            };
            if self.io.messages() {
                // The rest of the datagram is all there is of it; one
                // that isn't the container is taken whole, as it is one
                // packet
                match (measure, need) {
                    (Measure::Length(_), Some(need)) if need == left => {
                        self.take_unused(need);
                        return Ok(Measured::Whole);
                    }
                    (Measure::Need(_), Some(need)) if need <= left => {
                        self.take_unused(need);
                        continue;
                    }
                    _ => {
                        self.take_unused(left);
                        return Ok(Measured::Not);
                    }
                }
            }
            let Some(need) = need else {
                return Ok(Measured::Not);
            };
            if most.is_some_and(|most| have + need > most) {
                self.last_cut = BytesKind::Overrun;
                self.last_most = most.unwrap_or(0);
                return Ok(Measured::Cut);
            }
            if need == 0 {
                return Ok(Measured::Whole);
            }
            // What has come is taken first, then reads bring more
            if left > 0 {
                self.take_unused(need.min(left));
                continue;
            }
            let timeout = match self.last_deadline {
                None => None,
                Some(deadline) => {
                    let now = Instant::now();
                    if now >= deadline {
                        self.last_cut = BytesKind::Timeout;
                        return Ok(Measured::Cut);
                    }
                    Some(deadline - now)
                }
            };
            match self.read_input(timeout, self.log_user)? {
                Read::Timeout => {
                    self.last_cut = BytesKind::Timeout;
                    return Ok(Measured::Cut);
                }
                Read::Eof => {
                    self.last_cut = BytesKind::Eof;
                    return Ok(Measured::Cut);
                }
                Read::Dropped | Read::Data => {}
            }
        }
    }

    /// End a command's use of a datagram: drop what is left of it, as a
    /// datagram is one packet and the next command starts at the next
    /// one. On input that isn't read in messages, nothing is dropped.
    pub(crate) fn end_datagram(&mut self) {
        if self.io.messages() {
            self.buffer.discard();
        }
    }

    /// Take bytes from the input that has come and not been used, adding
    /// them to the capture.
    ///
    /// # Arguments
    ///
    /// * `n` - How many, no more than there are
    fn take_unused(&mut self, n: usize) {
        for _ in 0..n {
            if let Some(byte) = self.buffer.peek() {
                self.buffer.advance();
                self.capture.push(byte);
            }
        }
    }

    /// Say what cut the last command cut short short.
    ///
    /// # Returns
    ///
    /// Timeout, for the time or the reads running out; Eof, for the end
    /// of the input; Overrun, for more coming than it keeps.
    pub(crate) fn last_cut(&self) -> BytesKind {
        self.last_cut
    }

    /// Give the most the last command overrun could keep.
    ///
    /// # Returns
    ///
    /// The bytes.
    pub(crate) fn last_most(&self) -> usize {
        self.last_most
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

    /// Set the bit error rate of what is read: a message, such as a
    /// datagram, that would hold an error is dropped, and the bits of a
    /// stream are flipped.
    ///
    /// # Arguments
    ///
    /// * `ber` - The chance that a bit is wrong, from 0, for none, to 1
    pub fn set_input_ber(&mut self, ber: f64) {
        self.input_errors.set_ber(ber);
    }

    /// Set the bit error rate of what is written, as set_input_ber() does
    /// for what is read.
    ///
    /// # Arguments
    ///
    /// * `ber` - The chance that a bit is wrong, from 0, for none, to 1
    pub fn set_output_ber(&mut self, ber: f64) {
        self.output_errors.set_ber(ber);
    }

    /// Set the bytes the layers below IP, such as Ethernet, add to each
    /// message on the link, which count towards its chance of holding an
    /// error, as config link_overhead does.
    ///
    /// # Arguments
    ///
    /// * `bytes` - The bytes, or None, the default, for Ethernet's 18 on
    ///             an IP socket that doesn't use loopback, and 0 on
    ///             anything else
    pub fn set_link_overhead(&mut self, bytes: Option<usize>) {
        self.link.set(bytes);
    }

    /// Set how send slow paces what it sends, as config slow does.
    ///
    /// # Arguments
    ///
    /// * `slow` - Bytes at a time and the pause between, or None for no
    ///            setting, which makes send slow an error
    pub fn set_slow(&mut self, slow: Option<(usize, Duration)>) {
        self.slow = slow;
    }

    /// Give how send slow paces what it sends.
    ///
    /// # Returns
    ///
    /// Bytes at a time and the pause between, or None if it isn't set.
    pub fn slow(&self) -> Option<(usize, Duration)> {
        self.slow
    }

    /// Set how send human paces what it sends, as config human does.
    ///
    /// # Arguments
    ///
    /// * `human` - The pacing, or None for no setting, which makes send
    ///             human an error
    pub fn set_human(&mut self, human: Option<SendHuman>) {
        self.human = human;
    }

    /// Give how send human paces what it sends.
    ///
    /// # Returns
    ///
    /// The pacing, or None if it isn't set.
    pub fn human(&self) -> Option<SendHuman> {
        self.human
    }

    /// Seed the random numbers the injected errors come from, so that a
    /// run can be repeated.
    ///
    /// # Arguments
    ///
    /// * `seed` - The seed
    pub fn set_ber_seed(&mut self, seed: u64) {
        self.ber_seed = seed;
        self.rng = inject::Rng::new(seed);
        self.input_errors.restart();
        self.output_errors.restart();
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
        // The thread running the script may not be the one that made it;
        // with no bound, calls aren't checked against the stack
        self.stack_low = match self.stack_check {
            true => stack::low_bound(),
            false => None,
        };
        self.run_start = alloc::counts();
        self.on_exit = None;
        let result = cmds.execute(self);
        // However the script ended, what on_exit gave runs, once; an exit
        // in it gives the status, but a failure before it stays the error
        let result = match self.on_exit.take() {
            None => result,
            Some(on_exit) => match (result, on_exit.execute(self)) {
                (Err(e), _) if !matches!(e, ExpectbExecutorError::Exit(_)) => {
                    Err(e)
                }
                (_, Err(e)) => Err(e),
                (before, Ok(_)) => before,
            },
        };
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
        std::sync::Arc::make_mut(&mut self.cmds).push(cmd);
    }

    /// Run a command's matcher, as its options say: with its own timeout,
    /// if it has one, and, for peek, leaving what matched unconsumed, so
    /// the next command sees it again.
    ///
    /// # Arguments
    ///
    /// * `prog`    - The command's program
    /// * `options` - How it matches
    /// * `keep`    - What it keeps, for peek's own capture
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
        keep: Keep,
    ) -> Result<Outcome, ExpectbExecutorError> {
        // peek needs the match's bytes to give them back
        let own_capture = options.peek && !self.capturing;
        if own_capture {
            self.start_capture(keep);
        }
        let outcome = self.match_input(prog, options, keep.overrun);
        // With no winner, the command is over; a winner's is once its
        // match is settled
        if !options.peek
            && matches!(&outcome, Ok(o) if o.winner.is_none() && !o.cut_short)
        {
            self.end_datagram();
        }
        if options.peek && matches!(&outcome, Ok(o) if o.winner.is_some()) {
            self.buffer.unread(&self.capture);
        }
        if own_capture {
            // The buffer is kept for the next capture
            self.capturing = false;
        }
        outcome
    }

    /// Match a command's program against the input. The bytes already
    /// buffered are looked at first; more are read only when they run
    /// out. The command is cut short when the timeout expires, the
    /// maximum number of reads has been issued or the input ends, or by
    /// an overrun, when a byte comes that would make what came more than
    /// it keeps; that byte is left for the next command.
    ///
    /// Every byte that some thread advanced over is consumed. The byte
    /// that decided the command by failing every thread, and the rest of
    /// the read after it, are left for the next command; for a datagram,
    /// run_matcher() and settle() then drop the rest of it.
    ///
    /// # Arguments
    ///
    /// * `prog`    - The command's program
    /// * `options` - How it matches: its own timeout, if it has one, in
    ///               place of the script's, and whether letters match in
    ///               either case
    /// * `most`    - The most that may come with nothing matched, or None
    ///               for no limit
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
        options: &cmd::MatchOptions,
        most: Option<usize>,
    ) -> Result<Outcome, ExpectbExecutorError> {
        let (within, anycase) = (options.within, options.anycase);
        let deadline = self.carry_deadline.take().or_else(|| {
            within
                .or(self.timeout.map(Duration::from))
                .map(|t| Instant::now() + t)
        });
        self.last_deadline = deadline;
        let mut reads = 0;

        self.matcher.start(prog);
        self.last_cut = BytesKind::Timeout;
        // What has come since the command started, to find an overrun
        let mut came = 0;

        loop {
            while !self.matcher.is_decided() {
                match self.buffer.peek() {
                    None => break,
                    Some(byte) => {
                        if let Some(most) = most.filter(|&most| came >= most) {
                            self.last_cut = BytesKind::Overrun;
                            self.last_most = most;
                            return Ok(self.decide(prog, true));
                        }
                        // With anycase, a letter matches in either case
                        let anycase = anycase || self.anycase;
                        if self.matcher.step(prog, byte, anycase) {
                            came += 1;
                            self.buffer.advance();
                            if self.capturing {
                                self.capture_byte(byte);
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
            match self.read_input(timeout, self.log_user)? {
                Read::Timeout => return Ok(self.decide(prog, true)),
                Read::Eof => {
                    self.last_cut = BytesKind::Eof;
                    return Ok(self.decide(prog, true));
                }
                Read::Dropped | Read::Data => {}
            }
        }
    }

    /// Read from the I/O object into the input buffer, which must have no
    /// unused bytes: inject errors as config input_ber asks, show what came
    /// if asked, and log it.
    ///
    /// # Arguments
    ///
    /// * `timeout` - The longest to wait, or None to wait as long as it
    ///               takes
    /// * `show`    - True to copy what came to standard output, as
    ///               log_user does
    ///
    /// # Returns
    ///
    /// What the read gave.
    ///
    /// # Errors
    ///
    /// Returns an error if the read fails.
    pub(crate) fn read_input(
        &mut self,
        timeout: Option<Duration>,
        show: bool,
    ) -> Result<Read, ExpectbExecutorError> {
        let space = self.buffer.space();
        let size = match self.io.read(space, timeout)? {
            None => return Ok(Read::Timeout),
            Some(0) => return Ok(Read::Eof),
            Some(size) => size,
        };
        if self.input_errors.active() {
            if self.io.messages() {
                // A message that would hold an error is dropped, judged
                // by its whole length on the link
                let len = self.io.message_len().unwrap_or(size);
                let added = self.link.overhead(&*self.io).input();
                let whole = len.saturating_add(added);
                if self.input_errors.drops(&mut self.rng, whole) {
                    debug!(
                        "injected: dropped a {}-byte message, with {} more \
                         on the link",
                        len, added
                    );
                    return Ok(Read::Dropped);
                }
            } else {
                self.input_errors.flip(&mut self.rng, &mut space[..size]);
            }
        }
        if show {
            log_received(&space[..size]);
        }
        // The log has what log_user shows, or all of it
        if let (Some((file, _)), true) =
            (&mut self.log_file, self.log_user || self.log_all)
        {
            use std::io::Write;
            let _ = file.write_all(&space[..size]);
        }
        self.buffer.filled(size);
        Ok(Read::Data)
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
            let start = self
                .matcher
                .match_start(horn)
                .expect("internal error: the winner has no start");
            self.buffer.rewind((self.matcher.consumed() - end) as usize);
            if self.capturing {
                // What is captured becomes the match itself, as
                // expect(1)'s $expect_out(0,string); what was dropped was
                // at the start
                let dropped = self.capture_dropped as u64;
                // Part of the match was dropped if it started before
                // what is left
                self.capture_truncated = start < dropped;
                let end = end.saturating_sub(dropped) as usize;
                let start = (start.saturating_sub(dropped) as usize).min(end);
                self.capture.truncate(end);
                self.capture.copy_within(start.., 0);
                self.capture.truncate(end - start);
                self.capture_matched = true;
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

/// Say what checking bytes against an XTCE container came to: that they
/// are it, that they aren't, or, where the container uses something
/// expectb's XTCE can't handle, such as a custom algorithm, an error, as
/// bytes that can't be checked are neither.
///
/// # Arguments
///
/// * `checked` - What the check gave
/// * `line`    - The line of the command, for an error
///
/// # Returns
///
/// True if the bytes are the container, false if they aren't.
///
/// # Errors
///
/// Returns an error, saying what isn't supported, if they can't be
/// checked.
pub(crate) fn decodes(
    checked: Result<(), crate::xtce::XtceError>,
    line: usize,
) -> Result<bool, ExpectbExecutorError> {
    match checked {
        Ok(()) => Ok(true),
        Err(e) if e.is_unsupported() => Err(ExpectbExecutorError::AtLine(
            line,
            format!("the packet can't be checked: {}", e),
        )),
        Err(_) => Ok(false),
    }
}

// Return bytes as hex, the way they would be written in a script
/// Give bytes as a script would write them in a text string, when they
/// can be: printable ASCII, with `\r`, `\n` and `\\` the escapes a
/// text string allows. A double quote has no escape, so it can't be.
///
/// # Arguments
///
/// * `bytes` - The bytes
///
/// # Returns
///
/// The text string, in double quotes, or None if the bytes can't be
/// written as one, or there are none.
pub(crate) fn text_string(
    bytes: impl IntoIterator<Item = u8>,
) -> Option<String> {
    let mut out = String::from("\"");
    for byte in bytes {
        match byte {
            b'\r' => out.push_str("\\r"),
            b'\n' => out.push_str("\\n"),
            b'\\' => out.push_str("\\\\"),
            b'"' => return None,
            0x20..=0x7e => out.push(byte as char),
            _ => return None,
        }
    }
    if out.len() == 1 {
        return None;
    }
    out.push('"');
    Some(out)
}

/// Give bytes for a person to read in a message: as a text string where
/// they can be written as one, as `text_string()` says, as a hex string
/// otherwise, and as "nothing" when there are none.
///
/// # Arguments
///
/// * `bytes` - The bytes
///
/// # Returns
///
/// The bytes as a script would write them, or "nothing".
pub(crate) fn shown_bytes(bytes: &[u8]) -> String {
    if bytes.is_empty() {
        return "nothing".to_string();
    }
    text_string(bytes.iter().copied()).unwrap_or_else(|| hex_string(bytes))
}

/// Give bytes as a hex string, as a script writes one.
///
/// # Arguments
///
/// * `bytes` - The bytes
///
/// # Returns
///
/// The hex string, such as `0x[68 69]`.
pub(crate) fn hex_string(bytes: &[u8]) -> String {
    let bytes: Vec<String> =
        bytes.iter().map(|byte| format!("{:02x}", byte)).collect();
    format!("0x[{}]", bytes.join(" "))
}

#[derive(Error, Debug)]
pub enum ExpectbExecutorError {
    #[error("unknown error")]
    Unknown,
    #[error(
        "Network socket type '{0}' isn't supported: socket takes stream or \
         dgram. A program can open another type and pass it to expectb with \
         the fd I/O type"
    )]
    UnsupportedSocketType(String),
    #[error("Network protocol '{0}' is unknown")]
    UnknownProtocol(String),
    #[error(
        "Network protocol '{0}' isn't supported for this socket type: \
         socket takes tcp for stream and udp for dgram. A program can open \
         another socket and pass it to expectb with the fd I/O type"
    )]
    UnsupportedProtocol(String),
    #[error(
        "Network address family '{0}' isn't supported: socket takes inet or \
         inet6. A program can open a socket of another and pass it to \
         expectb with the fd I/O type"
    )]
    UnsupportedAddressFamily(String),
    #[error(
        "\"{0}\" isn't an address, host:port; an IPv6 address goes in \
         brackets, as [::1]:7000"
    )]
    InvalidAddress(String),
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
    #[error("Expected {0} but received {}", shown_bytes(.1))]
    ExpectMismatch(String, Vec<u8>),
    #[error("Timed out waiting for {0}, received {}", shown_bytes(.1))]
    ExpectTimeout(String, Vec<u8>),
    #[error(
        "More than {1} bytes came waiting for {0}, the most kept; \
         received {}",
        shown_bytes(.2)
    )]
    ExpectOverrun(String, usize, Vec<u8>),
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
    /// A return, unwinding to the call of the procedure it is in; it
    /// never reaches a caller
    #[error("return outside a procedure")]
    Return,
    /// A call of a procedure nested deeper than procs::MAX_DEPTH
    #[error(
        "line {1}: the call of {0} nests calls deeper than {max}, as a \
         procedure that recurses without end does",
        max = procs::MAX_DEPTH
    )]
    TooDeep(String, usize),
    /// A call of a procedure would leave the thread running the script
    /// too little stack, which would overflow it
    #[error(
        "line {1}: the call of {0} would leave less than {margin} bytes of \
         the stack of the thread running the script, which calls nested \
         this deep would overflow; give the thread a larger stack, or \
         leave the check out with --stack-check=false",
        margin = stack::MARGIN
    )]
    StackShort(String, usize),
    #[error("Unable to open {0}: {1}")]
    OpenFailed(String, #[source] std::io::Error),
    /// A control action the I/O object or terminal doesn't have, or that
    /// failed
    #[error("{0}")]
    Control(String),
    /// Something would allocate while the script runs, under
    /// --mem-alloc=parsing-only; the line is the first of them that is
    /// at one, or 0
    #[error(
        "--mem-alloc=parsing-only can't be kept: these would allocate while \
         the script runs: {0}; give each a limit, or allow memory to be \
         allocated while the script runs with --mem-alloc=any"
    )]
    CantKeepParsingOnly(String, usize),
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
    /// An error of a command on a line, of a kind that doesn't say its
    /// line itself: Cmds::execute adds the line as the error leaves the
    /// command. Boxed, as an error may allocate
    #[error("line {0}: {1}")]
    Line(usize, Box<ExpectbExecutorError>),
}

impl ExpectbExecutorError {
    /// Give the error with the line of the command it came from, unless
    /// it says its line already, the line is 0 for none, or it isn't a
    /// failure but how the script goes on: an exit, a return or an
    /// expect continue.
    ///
    /// # Arguments
    ///
    /// * `line` - The command's line
    ///
    /// # Returns
    ///
    /// The error.
    pub fn at_line(self, line: usize) -> ExpectbExecutorError {
        match self {
            ExpectbExecutorError::Continue(_)
            | ExpectbExecutorError::Exit(_)
            | ExpectbExecutorError::Return => self,
            // A command made with no line, as a program may make one
            e if line == 0 => e,
            e if e.line().is_some() => e,
            e => ExpectbExecutorError::Line(line, Box::new(e)),
        }
    }

    /// Give the kind of error, without the line a command added.
    ///
    /// # Returns
    ///
    /// The error itself, or the one inside a Line.
    pub fn kind(&self) -> &ExpectbExecutorError {
        match self {
            ExpectbExecutorError::Line(_, e) => e.kind(),
            e => e,
        }
    }

    /// Give the line of the script the error is at.
    ///
    /// # Returns
    ///
    /// The line, from 1, or None for an error not at a command, as one
    /// in opening the I/O object is.
    pub fn line(&self) -> Option<usize> {
        match self {
            ExpectbExecutorError::Line(line, _)
            | ExpectbExecutorError::AtLine(line, _)
            | ExpectbExecutorError::FunctionFailed(_, line, _)
            | ExpectbExecutorError::TooDeep(_, line)
            | ExpectbExecutorError::StackShort(_, line)
            | ExpectbExecutorError::Allocated { line, .. } => Some(*line),
            ExpectbExecutorError::CantKeepParsingOnly(_, line)
                if *line != 0 =>
            {
                Some(*line)
            }
            _ => None,
        }
    }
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
    use std::collections::VecDeque;
    use std::sync::Arc;
    use std::sync::Mutex;
    use std::time::Duration;

    /// An I/O object that returns scripted input and records output. Each
    /// read returns the next chunk of input, as much as fits, with None
    /// meaning the read timed out.
    struct MockIo {
        /// The chunks still to be read
        input: VecDeque<Option<Vec<u8>>>,
        /// Everything written
        output: Arc<Mutex<Vec<u8>>>,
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
            self.output.lock().unwrap().extend_from_slice(buf);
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
            // MockIo keeps what is written in a Vec, which grows, so the
            // tests allow allocation unless they test it
            mem_alloc: crate::alloc::MemAlloc::Any,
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
        let output = Arc::new(Mutex::new(Vec::<u8>::new()));
        let io = MockIo {
            input: input.into_iter().map(|c| c.map(|c| c.to_vec())).collect(),
            output: output.clone(),
        };
        let mut expectb =
            Expectb::new(Box::new(io), cmds, &test_options(read_size)).unwrap();
        let result = expectb.execute();
        let output = output.lock().unwrap().clone();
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

    /// Run a script on a socket, given to it as an fd I/O object.
    ///
    /// # Arguments
    ///
    /// * `script` - The script
    /// * `fd`     - The socket's descriptor
    ///
    /// # Returns
    ///
    /// How the script ended.
    fn run_on_fd(
        script: &str,
        fd: std::os::unix::io::RawFd,
    ) -> Result<crate::Ending, ExpectbExecutorError> {
        let script = format!("config log_user = false; {}", script);
        let compiled = crate::parse::compile(&script).unwrap();
        let io = crate::io::open("fd", &[&fd.to_string()]).unwrap();
        // The test binary has no counting allocator, so the run can't be
        // checked
        let options = crate::RunOptions {
            check_allocation: false,
            ..crate::RunOptions::default()
        };
        let mut expectb = Expectb::new(io, compiled, &options).unwrap();
        expectb.execute()
    }

    /// Make a pair of UDP sockets on the loopback, connected to each
    /// other.
    ///
    /// # Returns
    ///
    /// The script's end and the peer's.
    fn udp_pair() -> (std::net::UdpSocket, std::net::UdpSocket) {
        let a = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let b = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        a.connect(b.local_addr().unwrap()).unwrap();
        b.connect(a.local_addr().unwrap()).unwrap();
        (a, b)
    }

    /// Runs a script on a UDP socket that has been sent `input`, and says
    /// whether it ended with success.
    ///
    /// # Arguments
    ///
    /// * `script` - The script.
    /// * `input`  - What its peer sends it first, if anything.
    ///
    /// # Returns
    ///
    /// Whether the script succeeded.
    fn succeeds_on(script: &str, input: Option<&[u8]>) -> bool {
        use std::os::unix::io::AsRawFd;
        let (a, b) = udp_pair();
        if let Some(input) = input {
            b.send(input).unwrap();
        }
        let script = format!("config timeout = 0.2; {}", script);
        let ending = run_on_fd(&script, a.as_raw_fd());
        matches!(ending, Ok(e) if e.success())
    }

    /// The if expect chain the tests below are run with: PONG, else PING,
    /// else anything, each setting $b to say which ran.
    const IF_EXPECT_CHAIN: &str = "$b = 0; \
         if expect \"PONG\" { $b = 1; } \
         else if expect \"PING\" { $b = 2; } \
         else { $b = 3; }";

    /// Run a script that sets $b to say which branch ran, on a UDP socket
    /// that has been sent datagrams, and say whether that was the one
    /// wanted.
    ///
    /// # Arguments
    ///
    /// * `script` - The script, which sets $b.
    /// * `sent`   - The datagrams its peer sends it first.
    /// * `branch` - What $b is to be.
    ///
    /// # Returns
    ///
    /// Whether $b was `branch` at the end.
    fn took(script: &str, sent: &[&[u8]], branch: u8) -> bool {
        use std::os::unix::io::AsRawFd;
        let (a, b) = udp_pair();
        for datagram in sent {
            b.send(datagram).unwrap();
        }
        let script = format!(
            "config timeout = 0.2; {} \
             if $b == {} {{ exit success; }} exit failure;",
            script, branch
        );
        let ending = run_on_fd(&script, a.as_raw_fd());
        matches!(ending, Ok(e) if e.success())
    }

    #[test]
    fn test_if_expect_runs_the_branch_that_matches() {
        assert!(took(IF_EXPECT_CHAIN, &[b"PONG"], 1));
        // An else if expect is another try of the same match, so it sees
        // the same input
        assert!(took(IF_EXPECT_CHAIN, &[b"PING"], 2));
        assert!(took(IF_EXPECT_CHAIN, &[b"zzz"], 3));
        assert!(took(IF_EXPECT_CHAIN, &[], 3));
    }

    #[test]
    fn test_if_expect_may_else_into_an_if() {
        // The else of an if expect may be an if that tests a condition,
        // run when nothing matched
        let script = "$b = 0; $c = true; \
                      if expect \"PONG\" { $b = 1; } \
                      else if $c { $b = 2; } \
                      else { $b = 3; }";
        assert!(took(script, &[b"PONG"], 1));
        assert!(took(script, &[b"PING"], 2));
        assert!(took(&script.replace("true", "false"), &[b"PING"], 3));
    }

    #[test]
    fn test_else_if_expect_after_a_condition_is_a_new_match() {
        // After an else if that tests a condition, an else if expect is a
        // match of its own, which reads new input: the first match took
        // the first PING, so only a second one matches it. The first
        // pattern is anchored, so that the first match fails on the first
        // PING rather than reading on, looking for PONG, until it times
        // out; the second searches, past what is left of the first PING
        let script = "$b = 0; $c = false; \
                      if expect ^ \"PONG\" { $b = 1; } \
                      else if $c { $b = 2; } \
                      else if expect \"PING\" { $b = 3; } \
                      else { $b = 4; }";
        assert!(took(script, &[b"PING"], 4));
        assert!(took(script, &[b"PING", b"PING"], 3));
    }

    #[test]
    fn test_if_expect_takes_else_on_a_timeout() {
        assert!(succeeds_on(
            "if expect \"PONG\" { exit failure; } else { exit success; }",
            None
        ));
    }

    #[test]
    fn test_if_expect_without_else_goes_on() {
        assert!(succeeds_on(
            "if expect \"PONG\" { exit failure; } exit success;",
            None
        ));
        assert!(!succeeds_on(
            "if expect \"PONG\" { exit failure; } exit success;",
            Some(b"PONG")
        ));
    }

    #[test]
    fn test_an_if_may_else_if_expect() {
        let script = "$n = 1; if $n > 2 { exit failure; } \
                      else if expect \"PONG\" { exit success; } \
                      else { exit failure; }";
        assert!(succeeds_on(script, Some(b"PONG")));
        assert!(!succeeds_on(script, None));
    }

    #[test]
    fn test_datagram_errors() {
        use std::os::unix::io::AsRawFd;
        // At a bit error rate of 1 every datagram read is dropped, so the
        // expect times out; at 0 it matches
        let (a, b) = udp_pair();
        b.send(b"hello").unwrap();
        let ending = run_on_fd(
            "config input_ber = 1; config timeout = 0.2; match { \
             try($_) \"hello\" { exit success; } timeout { exit failure; } }",
            a.as_raw_fd(),
        );
        assert!(matches!(&ending, Ok(e) if !e.success()), "{:?}", ending);
        b.send(b"hello").unwrap();
        let ending = run_on_fd(
            "config input_ber = 0; config timeout = 0.2; match { \
             try($_) \"hello\" { exit success; } timeout { exit failure; } }",
            a.as_raw_fd(),
        );
        assert!(matches!(&ending, Ok(e) if e.success()), "{:?}", ending);
        // A datagram written at a rate of 1 isn't sent, though the send
        // succeeds; at 0 it is. Datagrams on loopback keep their order, so
        // the first to arrive, waited for once, is the one sent at 0
        run_on_fd("config output_ber = 1; send \"lost\";", a.as_raw_fd())
            .unwrap();
        run_on_fd("send \"kept\";", a.as_raw_fd()).unwrap();
        b.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
        let mut buf = [0u8; 16];
        assert_eq!(b.recv(&mut buf).unwrap(), 4);
        assert_eq!(&buf[..4], b"kept");
    }

    #[test]
    fn test_match_drops_the_datagram() {
        use std::os::unix::io::AsRawFd;
        // An anchored match that fails on a datagram drops all of it, so
        // the next match starts at the next datagram, not inside this one
        let (a, b) = udp_pair();
        b.send(b"PING").unwrap();
        b.send(b"PONG").unwrap();
        let ending = run_on_fd(
            "config timeout = 1; \
             $a = expect ^\"PONG\"; \
             if $a != nomatch { exit failure; } \
             expect ^\"PONG\"; exit success;",
            a.as_raw_fd(),
        );
        assert!(matches!(&ending, Ok(e) if e.success()), "{:?}", ending);
        // A match that succeeds drops the rest of its datagram too, so a
        // second piece of it isn't found; $ needs the whole datagram
        b.send(b"PING").unwrap();
        b.send(b"NG").unwrap();
        let ending = run_on_fd(
            "config timeout = 1; expect ^\"PI\"; \
             $a = expect ^\"NG\"$; exit success;",
            a.as_raw_fd(),
        );
        assert!(matches!(&ending, Ok(e) if e.success()), "{:?}", ending);
        b.send(b"PINGS").unwrap();
        let ending = run_on_fd(
            "config timeout = 1; $a = expect ^\"PING\"$; \
             if $a != nomatch { exit failure; } exit success;",
            a.as_raw_fd(),
        );
        assert!(matches!(&ending, Ok(e) if e.success()), "{:?}", ending);
        // peek leaves the datagram whole
        b.send(b"PING").unwrap();
        let ending = run_on_fd(
            "config timeout = 1; expect peek ^\"PI\"; \
             expect ^\"PING\"$; exit success;",
            a.as_raw_fd(),
        );
        assert!(matches!(&ending, Ok(e) if e.success()), "{:?}", ending);
    }

    #[test]
    fn test_datagram_real_length() {
        use std::os::unix::io::AsRawFd;
        // A datagram longer than the read is judged by its whole length,
        // which MSG_TRUNC gives with the read itself
        let (a, b) = udp_pair();
        let mut io =
            crate::io::open("fd", &[&a.as_raw_fd().to_string()]).unwrap();
        assert!(io.messages());
        b.send(&[7u8; 100]).unwrap();
        let mut buf = [0u8; 4];
        let got = io.read(&mut buf, Some(Duration::from_secs(1))).unwrap();
        assert_eq!(got, Some(4));
        assert_eq!(io.message_len(), Some(100));
    }

    #[test]
    fn test_link_overhead() {
        use std::os::unix::io::AsRawFd;
        // At this rate a 1-byte message is all but never dropped, and one
        // with a million bytes more on the link all but always
        let (a, b) = udp_pair();
        b.set_read_timeout(Some(Duration::from_millis(200)))
            .unwrap();
        let fd = a.as_raw_fd();
        let mut buf = [0u8; 4];
        let rate = "config ber_seed = 1; config output_ber = 1e-5; \
                    config input_ber = 1e-5; config timeout = 0.2;";
        let large = "config link_overhead = 1000000;";
        run_on_fd(&format!("{} send \"a\";", rate), fd).unwrap();
        assert_eq!(b.recv(&mut buf).unwrap(), 1);
        run_on_fd(&format!("{} {} send \"a\";", rate, large), fd).unwrap();
        assert!(b.recv(&mut buf).is_err());
        let wait = "match { try($_) \"a\" { exit success; } \
                    timeout { exit failure; } }";
        for (setting, arrives) in [
            ("", true),
            (large, false),
            ("config link_overhead = none;", true),
        ] {
            b.send(b"a").unwrap();
            let script = format!("{} {} {}", rate, setting, wait);
            let ending = run_on_fd(&script, fd).unwrap();
            assert_eq!(ending.success(), arrives, "{}", setting);
        }
        // It can be read back, and is none until it is set
        let ending = run_on_fd(
            "$a = config link_overhead; config link_overhead = 18; \
             $b = config link_overhead; \
             if $a == none && $b == 18 { exit success; } exit failure;",
            fd,
        );
        assert!(matches!(&ending, Ok(e) if e.success()), "{:?}", ending);
        // A part of a byte, or what isn't a number, is refused
        for bad in ["1.5", "true"] {
            let script = format!("config link_overhead = {};", bad);
            let options = crate::parse::CompileOptions::default();
            assert!(crate::parse::compile_with_options(&script, &options, &[])
                .is_err());
        }
    }

    #[test]
    fn test_stream_errors() {
        use std::io::{Read, Write};
        use std::os::unix::io::AsRawFd;
        // On a stream, a rate of 1 flips every bit, both ways
        let (a, mut b) = std::os::unix::net::UnixStream::pair().unwrap();
        let fd = a.as_raw_fd();
        assert!(!crate::io::open("fd", &[&fd.to_string()])
            .unwrap()
            .messages());
        run_on_fd("config output_ber = 1; send \"ab\";", fd).unwrap();
        let mut buf = [0u8; 2];
        b.read_exact(&mut buf).unwrap();
        assert_eq!(buf, [!b'a', !b'b']);
        b.write_all(&[!b'o', !b'k']).unwrap();
        let ending = run_on_fd(
            "config input_ber = 1; config timeout = 1; match { \
             try($_) \"ok\" { exit success; } timeout { exit failure; } }",
            fd,
        );
        assert!(matches!(&ending, Ok(e) if e.success()), "{:?}", ending);
        // A seed gives the same errors each run, and a low rate few
        let mut sent = Vec::new();
        for _ in 0..2 {
            run_on_fd(
                "config output_ber = 0.01; config ber_seed = 9; \
                 send 0x[00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 \
                 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 \
                 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 \
                 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00];",
                fd,
            )
            .unwrap();
            let mut buf = [0u8; 64];
            b.read_exact(&mut buf).unwrap();
            sent.push(buf);
        }
        assert_eq!(sent[0], sent[1]);
        let ones: u32 = sent[0].iter().map(|b| b.count_ones()).sum();
        assert!((1..20).contains(&ones), "{}", ones);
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
            ("p", Value::Pattern(std::sync::Arc::new(pattern))),
        ];
        let script = "expect $p; send $host; \
                      if $n == 2 { send 0x[21]; } \
                      $other = $host \"2\"; send $other;";
        let compiled =
            compile_with_options(script, &options, &variables).unwrap();
        assert!(compiled.warnings.is_empty());
        let (result, output) = run(compiled.cmds, vec![Some(b"ok")]);
        assert!(result.is_ok(), "{:?}", result);
        assert_eq!(output, b"h1!h12".to_vec());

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
    fn test_scripts_run_on_threads() {
        // A compiled script is Send and Sync, so one compiled script runs
        // on several threads at once, each with its own I/O object
        let cmds =
            crate::parse::compile("expect \"ok\"; send \"yes\";").unwrap();
        let threads: Vec<_> = (0..4)
            .map(|_| {
                let cmds = cmds.clone();
                std::thread::spawn(move || run(cmds, vec![Some(b"ok")]))
            })
            .collect();
        for thread in threads {
            let (result, output) = thread.join().unwrap();
            assert!(result.is_ok(), "{:?}", result);
            assert_eq!(output, b"yes");
        }
    }

    #[test]
    fn test_stack_check() {
        // On a thread with a small stack, deep calls fail with an error
        // saying the stack would run short, which names the option; with
        // the check left out, shallow calls still run
        use crate::parse::{compile_with, CompileOptions, Recursion};
        let compile = |script: &str| {
            let options = CompileOptions {
                recursion: Recursion::Allow,
                ..CompileOptions::default()
            };
            compile_with(
                script,
                &options,
                &crate::functions::Functions::builtin(),
                &[],
            )
            .unwrap()
            .cmds
        };
        let run_with = |cmds: Cmds, stack_check: bool| {
            let io = MockIo {
                input: Default::default(),
                output: Arc::new(Mutex::new(Vec::new())),
            };
            let options = crate::RunOptions {
                stack_check,
                ..test_options(None)
            };
            let mut expectb =
                Expectb::new(Box::new(io), cmds, &options).unwrap();
            expectb.execute().map_err(|e| e.to_string())
        };
        let deep = compile(
            "fn f($n: u32be) { if $n > 0 { call f($n - 1); } } call f(900);",
        );
        let e = std::thread::Builder::new()
            .stack_size(512 * 1024)
            .spawn(move || run_with(deep, true))
            .unwrap()
            .join()
            .unwrap();
        if crate::stack::low_bound().is_some() {
            let e = e.unwrap_err();
            assert!(e.contains("--stack-check=false"), "{}", e);
        }
        let shallow = compile(
            "fn f($n: u32be) { if $n > 0 { call f($n - 1); } } call f(3);",
        );
        assert!(run_with(shallow, false).is_ok());
    }

    #[test]
    fn test_bool_functions() {
        // A function a program adds that gives true or false is tested by
        // a condition, directly or through a name, and alternates here
        use crate::functions::{ArgKind, Functions};
        use crate::parse::{compile_with, CompileOptions};
        let make = || {
            let mut functions = Functions::builtin();
            let mut ready = false;
            functions
                .add_bool(
                    "ready",
                    vec![ArgKind::Word],
                    1,
                    Box::new(move |_, args| {
                        if args[0].word() != Some("now") {
                            return Err("ready takes now".to_string());
                        }
                        ready = !ready;
                        Ok(ready)
                    }),
                )
                .unwrap();
            functions
        };
        let script = "if call ready(now) { send \"a\"; } \
                      $r = call ready(now); \
                      if !$r { send \"b\"; } \
                      if $r == false { send \"c\"; } \
                      if call ready(now) == true { send \"d\"; }";
        let cmds =
            compile_with(script, &CompileOptions::default(), &make(), &[])
                .unwrap()
                .cmds;
        let output = Arc::new(Mutex::new(Vec::new()));
        let io = MockIo {
            input: Default::default(),
            output: output.clone(),
        };
        let mut expectb =
            Expectb::new(Box::new(io), cmds, &test_options(None)).unwrap();
        expectb.set_functions(make());
        expectb.execute().unwrap();
        assert_eq!(output.lock().unwrap().as_slice(), b"abcd");
    }

    #[test]
    fn test_interact_match_memory() {
        use crate::parse::{compile_with_limit, CompileError};
        let bytes =
            |script: &str| compile_with_limit(script, None).unwrap().1.bytes();
        let alone = bytes("expect \"ab\";");
        let empty = bytes("expect \"ab\"; interact;");
        let watching = bytes(
            "expect \"ab\"; interact { input($_) \"~.\" { break; } \
             output($_) \"login:\" { send \"me\"; } }",
        );
        // An interact's room has two matchers besides the script's, and
        // its programs add to the rest
        assert!(empty > alone, "{} {}", empty, alone);
        assert!(watching > empty, "{} {}", watching, empty);
        // One room serves every interact, sized for the largest
        let twice = bytes(
            "expect \"ab\"; interact { input($_) \"~.\" { break; } \
             output($_) \"login:\" { send \"me\"; } } \
             interact { input($_) \"~.\" { break; } }",
        );
        assert!(twice > watching && twice < 2 * watching - alone);
        // A limit the script fits without the interact is too little
        let over = compile_with_limit(
            "expect \"ab\"; interact { input($_) \"~.\" { break; } }",
            Some(alone),
        );
        match over {
            Err(CompileError::MatchMemory(message, _)) => {
                assert!(message.contains("--max-match-memory"), "{}", message)
            }
            other => panic!("{:?}", other.map(|_| ())),
        }
    }

    #[test]
    fn test_errors_give_their_place() {
        use crate::parse::{compile, compile_with_limit, Place};
        use std::os::unix::io::AsRawFd;
        let place = |script: &str| compile(script).err().unwrap().place();
        // A syntax error is at the token it is found at
        assert_eq!(
            place("send \"a\";\n  send send;"),
            Some(Place { line: 2, column: 8 })
        );
        // So is a lexical one
        let bad_byte = place("send \"a\";\nsend 0x[1g];").unwrap();
        assert_eq!(bad_byte.line, 2);
        assert!(bad_byte.column > 0);
        // A name that isn't bound is at its line
        assert_eq!(
            place("send \"a\";\n\nsend $nope;"),
            Some(Place { line: 3, column: 0 })
        );
        // Matching that needs too much memory is at the largest command
        let over = compile_with_limit("send \"a\";\nexpect \"ab\";", Some(1));
        assert_eq!(
            over.err().unwrap().place(),
            Some(Place { line: 2, column: 0 })
        );
        // A command that fails as the script runs gives its own line, not
        // that of the block it is in, and its kind is kept
        let (a, b) = udp_pair();
        b.send(b"y").unwrap();
        let ended = run_on_fd(
            "send \"a\";\nloop {\n    expect ^ \"x\";\n}",
            a.as_raw_fd(),
        );
        let e = ended.err().unwrap();
        assert_eq!(e.line(), Some(3), "{:?}", e);
        assert!(
            matches!(e.kind(), ExpectbExecutorError::ExpectMismatch(..)),
            "{:?}",
            e
        );
        assert!(e.to_string().starts_with("line 3: "), "{}", e);
    }

    #[test]
    fn test_hiding() {
        use crate::parse::{
            compile_with_options, CompileError, CompileOptions,
        };
        use crate::value::Value;
        let host = [("host", Value::Bytes(b"h1".to_vec()))];
        let compile = |script: &str| {
            compile_with_options(script, &CompileOptions::default(), &host)
        };
        // Setting a name again, in its own block or an inner one, updates
        // it; a type hides it in an inner block; the discard, $_, is never
        // bound, so it can be bound again anywhere; a variable given to
        // the script can be read
        let fine = "$x = \"a\";\n$x = \"b\";\nif $x == \"b\" {\n\
                    $x: bytes = \"c\";\n$x = \"d\"; }\n\
                    match { try($_) \"a\" { match { try($_) \"b\" {} } } }\n\
                    $y = $host;";
        let compiled = compile(fine).unwrap_or_else(|e| panic!("{}", e));
        assert!(compiled.warnings.is_empty());
        let refused = [
            (
                "$host = \"h2\";",
                "line 1: $host is a variable given to the script, which \
                 can't be changed: assign to another name",
            ),
            (
                "$host: bytes = \"h2\";",
                "line 1: $host is a variable given to the script, which \
                 can't be hidden: use another name",
            ),
            (
                "$x = 1;\n$x: u8 = 2;",
                "line 2: $x is already bound in this block, on line 1: use \
                 another name",
            ),
            (
                "$p = pattern \"a\";\n$p = pattern \"b\";",
                "line 2: $p is already bound in this block, on line 1: use \
                 another name",
            ),
            (
                "$s = 1;\nmatch { try($s) \"a\" {} }",
                "line 2: $s would hide the one bound on line 1: use another \
                 name, or give a type, as $s: T = ..., to hide it",
            ),
            (
                "$e = 1;\nmatch { try($_) \"a\" {} eof($e) {} }",
                "line 2: $e would hide the one bound on line 1: use another \
                 name, or give a type, as $e: T = ..., to hide it",
            ),
            (
                "match { try($_) \"a\" { send $_; } }",
                "line 1: $_ discards what is bound to it, so it can't be read",
            ),
        ];
        for (script, want) in refused {
            match compile(script) {
                Err(CompileError::Resolve(message, _)) => {
                    assert_eq!(message, want, "{}", script)
                }
                Err(e) => panic!("{}: {}", script, e),
                Ok(_) => panic!("{} compiled", script),
            }
        }
    }

    /// An XTCE of one container, /M/Msg: a u16be, /M/Seq, then two bytes,
    /// /M/Data. It unpacks four bytes whose first isn't ff.
    #[derive(Default)]
    struct MockXtce {
        /// /M/Seq's current value
        seq: Option<crate::expr::Num>,
        /// /M/Data's current value
        data: Option<Vec<u8>>,
        /// The field field() decoded last
        field: Option<Vec<u8>>,
    }

    impl crate::xtce::Xtce for MockXtce {
        fn space_system(
            &self,
            base: Option<crate::xtce::XtceId>,
            path: &str,
        ) -> Result<crate::xtce::XtceId, String> {
            match (base, path) {
                (_, "/M") | (None, "M") => Ok(crate::xtce::XtceId(10)),
                _ => Err("no such SpaceSystem".to_string()),
            }
        }

        fn parameter(
            &self,
            base: Option<crate::xtce::XtceId>,
            path: &str,
        ) -> Result<(crate::xtce::XtceId, crate::xtce::XtceType), String>
        {
            use crate::xtce::{XtceId, XtceType};
            let path = match (base, path.starts_with('/')) {
                (Some(XtceId(10)), false) => format!("/M/{}", path),
                _ => path.to_string(),
            };
            match path.as_str() {
                "/M/Seq" => Ok((
                    XtceId(0),
                    XtceType::Num(
                        crate::expr::NumType::parse("u16be").unwrap(),
                    ),
                )),
                "/M/Data" => Ok((XtceId(1), XtceType::Bytes(2))),
                _ => Err("no such parameter".to_string()),
            }
        }

        fn container(
            &self,
            base: Option<crate::xtce::XtceId>,
            path: &str,
        ) -> Result<(crate::xtce::XtceId, Option<usize>), String> {
            let path = match (base, path.starts_with('/')) {
                (Some(crate::xtce::XtceId(10)), false) => {
                    format!("/M/{}", path)
                }
                _ => path.to_string(),
            };
            match path.as_str() {
                "/M/Msg" => Ok((crate::xtce::XtceId(2), Some(4))),
                _ => Err("no such container".to_string()),
            }
        }

        fn entry(
            &self,
            _container: crate::xtce::XtceId,
            name: &str,
        ) -> Result<(crate::xtce::XtceId, crate::xtce::XtceType), String>
        {
            self.parameter(None, &format!("/M/{}", name))
        }

        fn get(
            &self,
            parameter: crate::xtce::XtceId,
        ) -> Option<crate::xtce::XtceValue<'_>> {
            use crate::xtce::XtceValue;
            match parameter.0 {
                0 => self.seq.map(XtceValue::Num),
                _ => self.data.as_deref().map(XtceValue::Bytes),
            }
        }

        fn set(
            &mut self,
            parameter: crate::xtce::XtceId,
            value: crate::xtce::XtceValue<'_>,
        ) -> Result<(), crate::xtce::XtceError> {
            use crate::xtce::XtceValue;
            match (parameter.0, value) {
                (0, XtceValue::Num(n)) => self.seq = Some(n),
                (1, XtceValue::Bytes(b)) if b.len() == 2 => {
                    self.data = Some(b.to_vec())
                }
                _ => return Err("doesn't fit".into()),
            }
            Ok(())
        }

        fn pack(
            &mut self,
            _container: crate::xtce::XtceId,
            out: &mut Vec<u8>,
        ) -> Result<(), crate::xtce::XtceError> {
            let mut word = [0u8; 8];
            let seq = self.seq.ok_or("no Seq")?;
            seq.encode(&mut word)?;
            out.clear();
            out.extend_from_slice(&word[..2]);
            out.extend_from_slice(self.data.as_deref().ok_or("no Data")?);
            Ok(())
        }

        fn pattern(
            &self,
            _container: crate::xtce::XtceId,
        ) -> Result<Vec<(u8, u8)>, String> {
            // Nothing in a Msg is fixed but its size
            Ok(vec![(0, 0); 4])
        }

        fn members(
            &self,
            _aggregate: crate::xtce::XtceId,
        ) -> Result<Vec<(String, crate::xtce::XtceType)>, String> {
            Err("not an aggregate".to_string())
        }

        fn entries(
            &self,
            _container: crate::xtce::XtceId,
        ) -> Result<(String, Vec<String>), String> {
            Ok((
                "Msg".to_string(),
                vec!["Seq".to_string(), "Data".to_string()],
            ))
        }

        fn check(
            &mut self,
            _container: crate::xtce::XtceId,
            bytes: &[u8],
        ) -> Result<(), crate::xtce::XtceError> {
            match bytes.len() == 4 && bytes[0] != 0xff {
                true => Ok(()),
                false => Err("not a Msg".into()),
            }
        }

        fn field(
            &mut self,
            container: crate::xtce::XtceId,
            bytes: &[u8],
            entry: crate::xtce::XtceId,
        ) -> Result<crate::xtce::XtceValue<'_>, crate::xtce::XtceError>
        {
            use crate::xtce::XtceValue;
            self.check(container, bytes)?;
            if entry.0 == 0 {
                let t = crate::expr::NumType::parse("u16be").unwrap();
                return Ok(XtceValue::Num(crate::expr::Num::decode(
                    &bytes[..2],
                    t,
                )?));
            }
            self.field = Some(bytes[2..].to_vec());
            Ok(XtceValue::Bytes(self.field.as_deref().unwrap()))
        }

        fn unpack(
            &mut self,
            _container: crate::xtce::XtceId,
            bytes: &[u8],
        ) -> Result<(), crate::xtce::XtceError> {
            if bytes.len() != 4 || bytes[0] == 0xff {
                return Err("not a Msg".into());
            }
            let t = crate::expr::NumType::parse("u16be").unwrap();
            self.seq = Some(crate::expr::Num::decode(&bytes[..2], t)?);
            self.data = Some(bytes[2..].to_vec());
            Ok(())
        }
    }

    /// Compile a script with MockXtce.
    ///
    /// # Arguments
    ///
    /// * `script` - The script
    ///
    /// # Returns
    ///
    /// The commands, or the error.
    fn compile_xtce(script: &str) -> Result<Cmds, String> {
        crate::parse::compile_with_xtce(
            script,
            &crate::parse::CompileOptions::default(),
            &crate::functions::Functions::builtin(),
            &[],
            Some(&MockXtce::default()),
        )
        .map(|c| c.cmds)
        .map_err(|e| e.to_string())
    }

    /// Run a script with MockXtce and the given input chunks.
    ///
    /// # Arguments
    ///
    /// * `script` - The script
    /// * `input`  - The chunks each read returns
    ///
    /// # Returns
    ///
    /// The result and everything that was sent.
    fn run_xtce(
        script: &str,
        input: Vec<&[u8]>,
    ) -> (Result<crate::Ending, ExpectbExecutorError>, Vec<u8>) {
        let output = Arc::new(Mutex::new(Vec::new()));
        let io = MockIo {
            input: input.into_iter().map(|c| Some(c.to_vec())).collect(),
            output: output.clone(),
        };
        let cmds = compile_xtce(script).unwrap();
        let mut expectb =
            Expectb::new(Box::new(io), cmds, &test_options(None)).unwrap();
        expectb.set_xtce(Box::new(MockXtce::default()));
        let result = expectb.execute();
        let output = output.lock().unwrap().clone();
        (result, output)
    }

    #[test]
    fn test_xtce() {
        // Parameters are set and read, a container packed from them and
        // what came unpacked into them
        let (result, output) = run_xtce(
            "${/M/Seq} = 0x0102; $m = pack ${/M/Msg} { Data = \"ab\"; }; \
             send $m; $n = ${/M/Seq} + 1; send $n; \
             $raw = expect .{4}; $r = unpack ${/M/Msg} $raw; \
             if $r != nomatch && ${/M/Seq} == 7 { send ${/M/Data}; } \
             $bad = expect .{4}; $r = unpack ${/M/Msg} $bad; \
             if $r == nomatch { send \"n\"; } \
             unpack ${/M/Msg} $bad;",
            vec![b"\x00\x07xy", b"\xff\x00\x00\x00"],
        );
        assert_eq!(output, b"\x01\x02ab\x01\x03xyn");
        let message = format!("{:?}", result);
        assert!(message.contains("aren't a ${/M/Msg}"), "{}", message);
        // Errors found when the script is parsed
        for (script, want) in [
            ("${/M/Nope} = 1;", "no such parameter"),
            ("$x = pack ${/M/Nope};", "no such container"),
            ("$x = pack ${/M/Msg} { Nope = 1; };", "Nope in ${/M/Msg}"),
            ("${/M/Seq} = \"a\";", "can't be given the type u16be"),
            ("send ${/M/Seq} + 1.5;", "can't meet"),
        ] {
            let message = compile_xtce(script).err().unwrap();
            assert!(message.contains(want), "{}: {}", script, message);
        }
        // With no XTCE, an XTCE name is an error
        let message = crate::parse::compile_with_options(
            "${/M/Seq} = 1;",
            &crate::parse::CompileOptions::default(),
            &[],
        )
        .err()
        .unwrap()
        .to_string();
        assert!(
            message.contains("no XTCE document was given"),
            "{}",
            message
        );
        // Commands are written back as they are written
        let script = "${/M/Seq} = 1;\n$m = pack ${/M/Msg} { Data = \"ab\"; };\
                      \nunpack ${/M/Msg} $m;";
        let once = compile_xtce(script).unwrap().to_string();
        assert_eq!(compile_xtce(&once).unwrap().to_string(), once);
        assert!(
            once.contains("pack ${/M/Msg} { Data = 0x[61 62]; }"),
            "{}",
            once
        );
    }

    #[test]
    fn test_xtce_container_values() {
        // A value of a container's type, built from its fields, sent and
        // its fields read; one assigned what came is checked to be one
        let (result, output) = run_xtce(
            "$m: /M/Msg = { Seq = 0x0102; Data = \"ab\"; }; send $m; \
             $n = $m.Seq + 1; send $n; send $m.Data; \
             $r: /M/Msg = expect .{4}; \
             if $r != nomatch && $r.Data == \"xy\" && $r.Seq == 7 { \
                 send \"y\"; } \
             $b: /M/Msg = expect .{4}; \
             if $b == nomatch { send \"n\"; } \
             $b = expect .{4}; if $b != nomatch { send $b.Data; }",
            vec![b"\x00\x07xy", b"\xff\x00\x00\x00", b"\x00\x01pq"],
        );
        assert!(result.is_ok(), "{:?}", result);
        assert_eq!(output, b"\x01\x02ab\x01\x03abynpq");
        // A container in a pattern matches its bytes, and an expect of a
        // container's type with no pattern expects the container
        let (result, output) = run_xtce(
            "expect \"<\" ${/M/Msg} \">\"; $r: /M/Msg = expect; send $r.Data;",
            vec![b"<abcd>", b"\x00\x01pq"],
        );
        assert!(result.is_ok(), "{:?}", result);
        assert_eq!(output, b"pq");
        // What a try's container matches, and an expect's, has its type
        let (result, output) = run_xtce(
            "match { try($m) ${/M/Msg} { send $m.Data; } } \
             $e = expect ${/M/Msg}; send $e.Data;",
            vec![b"\x00\x01cd", b"\x00\x02ef"],
        );
        assert!(result.is_ok(), "{:?}", result);
        assert_eq!(output, b"cdef");
        // In a space_system block, XTCE paths are relative to it
        let (result, output) = run_xtce(
            "space_system ${/M} { ${Seq} = 3; $m: Msg = { Data = \"ab\"; }; \
             send $m; send ${Seq}; }",
            vec![],
        );
        assert!(result.is_ok(), "{:?}", result);
        assert_eq!(output, b"\x00\x03ab\x00\x03");
        let message = compile_xtce("space_system ${/Nope} { }").err().unwrap();
        assert!(message.contains("no such SpaceSystem"), "{}", message);
        // A container in a pattern is written back as it was written
        let once = compile_xtce("expect \"<\" ${/M/Msg};").unwrap().to_string();
        assert!(once.contains("${/M/Msg}"), "{}", once);
        // A field of what isn't the container, as a timeout, is an error
        let (result, _) =
            run_xtce("$r: /M/Msg = expect within 1 .{4}; send $r.Seq;", vec![]);
        let message = format!("{:?}", result);
        assert!(message.contains("so it has no Seq"), "{}", message);
        for (script, want) in [
            ("$v = \"ab\"; send $v.Seq;", "only a value of an XTCE"),
            ("$m: /M/Nope = { };", "no such container"),
            ("$m: /M/Msg = { Seq = 1; }; send $m.Nope;", "no field Nope"),
            ("$x = { Seq = 1; };", "a block of fields gives"),
            ("$m: /M/Msg = 5;", "can't be given the type"),
        ] {
            let message = compile_xtce(script).err().unwrap();
            assert!(message.contains(want), "{}: {}", script, message);
        }
        let script = "$m: /M/Msg = { Seq = 1; Data = \"ab\"; };\
                      \nsend $m.Data $m[0..1];";
        let once = compile_xtce(script).unwrap().to_string();
        assert_eq!(compile_xtce(&once).unwrap().to_string(), once);
        assert!(once.contains("$m: /M/Msg = { Seq = 1;"), "{}", once);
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
            output: Arc::new(Mutex::new(Vec::with_capacity(64))),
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
            Err(ExpectbExecutorError::CantKeepParsingOnly(..))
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
            "send \"a\";\n$x = expect max unbounded .*;\nloop { call received($x); \
             break; }\n$t = call timestamp();",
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
            crate::parse::compile("$a = \"a\"; $b = $a $a 0x[00];").unwrap();
        let mut wrong = Vec::new();
        compiled.allocating(&mut wrong);
        assert!(wrong.is_empty(), "{:?}", wrong);
        let compiled = crate::parse::compile(
            "$x = expect max unbounded .*; $y = \"b\" $x;",
        )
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
        // The refusal gives the line of the first problem: a command that
        // allocates, else one whose keeping has no limit
        let compiled = crate::parse::compile(
            "send \"a\";\n$x = expect max unbounded .*;\n$y = \"b\" $x;",
        )
        .unwrap();
        assert_eq!(compiled.first_problem_line(Some(100), Some(100)), Some(2));
        let compiled =
            crate::parse::compile("send \"a\";\n$x = expect .*? \"a\";")
                .unwrap();
        assert_eq!(compiled.first_problem_line(None, Some(100)), Some(2));
        assert_eq!(compiled.first_problem_line(Some(100), Some(100)), None);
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
        // Anchored, so that it fails at once
        let expr = Pattern::Concat(vec![
            Pattern::Start,
            expect_expr(&[(0x48, 0xff), (0x69, 0xff)]),
        ]);
        let cmds = cmds(vec![Box::new(Expect::new(expr)), send(&[0xaa])]);

        let (result, output) = run(cmds, vec![Some(b"Hx")]);
        match result {
            Err(ExpectbExecutorError::ExpectMismatch(expected, received)) => {
                assert_eq!(expected, "^ \"Hi\"");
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
                assert_eq!(expected, "\"Hi\"");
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

        let otherwise =
            otherwise.map(|cmds| crate::cmd::Clause::new(None, cmds));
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
            "match { try($_) 0x[00] { send 0x[a0]; } try($_) 0x[0a:0f] { send 0x[b0]; } \
            try($_) 0x[01 02] { send 0x[c0]; } \
            otherwise { println \"no \\\\ match\\r\\n\"; exit failure; } } \
            send 0x[ff]; loop { print \"x\"; break; } loop {}"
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
        // Anchored, so that it fails at once
        let expr = Pattern::Concat(vec![
            Pattern::Start,
            expect_expr(&[(0x48, 0xff), (0x69, 0xff)]),
        ]);
        let cmds = cmds(vec![Box::new(Expect::new(expr))]);

        let (result, _) = run(cmds, vec![Some(b"Hx")]);
        assert_eq!(
            result.unwrap_err().to_string(),
            "Expected ^ \"Hi\" but received \"Hx\""
        );
    }

    #[test]
    fn test_error_display_bytes_that_are_not_text() {
        // Bytes a text string can't hold are shown as a hex string
        let expr =
            Pattern::Concat(vec![Pattern::Start, expect_expr(&[(0x80, 0xff)])]);
        let cmds = cmds(vec![Box::new(Expect::new(expr))]);

        let (result, _) = run(cmds, vec![Some(&[0x01])]);
        assert_eq!(
            result.unwrap_err().to_string(),
            "Expected ^ 0x[80] but received 0x[01]"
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
