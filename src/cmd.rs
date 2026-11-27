//! The commands of a script, as the parser builds them: each can be
//! displayed in script syntax, resolved once the script is parsed, so
//! that its names are bound to slots and its calls checked, and executed.

use crate::functions::{crc_body, Arg, ArgKind, Context, CrcParams};
use crate::matcher::{MatchSizing, Outcome};
use crate::nfa::Program;
use crate::pattern::Pattern;
use crate::resolve::{FunctionRef, Resolver};
use crate::send::SendExpr;
use crate::value::{
    NameRef, NameType, Piece, PrintExpr, PrintPiece, Value, ValueExpr,
};
use crate::{BytesKind, Expectb, ExpectbExecutorError};
use std::fmt;
use std::io::{stderr, Write};
use std::rc::Rc;
use std::thread::sleep;
use std::time::Duration;

/// A block of commands, executed in order.
pub struct Cmds {
    /// The commands
    cmds: Vec<Rc<Box<dyn Cmd>>>,
    /// The number of slots the script's names need, set on the script's
    /// outermost block when its names are resolved
    slots: usize,
    /// The variables the script was compiled with: each one's slot and
    /// the value it starts with
    initial: Vec<(usize, Value)>,
    /// The script's control actions: each one's I/O types, action and
    /// line, to check against the I/O object before the script runs
    controls: Vec<(Vec<String>, String, usize)>,
    /// Each command's line and what it is, such as "send", for errors and
    /// reports
    places: Vec<(usize, String)>,
    /// The longest value each slot can hold, if known, set on the
    /// script's outermost block when its names are resolved
    slot_sizes: Vec<Option<u64>>,
    /// The most bytes a command joins in the scratch buffer, set with
    /// slot_sizes
    scratch_size: u64,
    /// The limit on the matcher's memory the script was compiled with,
    /// for config to give
    match_limit: Option<u64>,
}

impl Cmds {
    /// Make an empty block.
    ///
    /// # Returns
    ///
    /// The block.
    pub fn new() -> Cmds {
        Cmds {
            cmds: Vec::new(),
            slots: 0,
            initial: Vec::new(),
            controls: Vec::new(),
            places: Vec::new(),
            slot_sizes: Vec::new(),
            scratch_size: 0,
            match_limit: None,
        }
    }

    /// Add a command to the end.
    ///
    /// # Arguments
    ///
    /// * `cmd` - The command
    pub fn push(&mut self, cmd: Box<dyn Cmd>) {
        self.push_at(cmd, 0);
    }

    /// Add a command to the end, with its line.
    ///
    /// # Arguments
    ///
    /// * `cmd`  - The command
    /// * `line` - Its line, or 0 if it has none
    pub fn push_at(&mut self, cmd: Box<dyn Cmd>, line: usize) {
        self.places.push((line, keyword(cmd.as_ref())));
        self.cmds.push(Rc::new(cmd));
    }

    /// Name each command, here and in the blocks inside, that would
    /// allocate memory while the script runs.
    ///
    /// # Arguments
    ///
    /// * `out` - Where each is added, as "the call at line 7"
    pub fn allocating(&self, out: &mut Vec<String>) {
        for (cmd, (line, keyword)) in self.cmds.iter().zip(&self.places) {
            if !cmd.runs_without_allocating() {
                out.push(format!("the {} at line {}", keyword, line));
            }
            for block in cmd.blocks() {
                block.allocating(out);
            }
        }
    }

    /// Execute the commands in order.
    ///
    /// # Arguments
    ///
    /// * `expectb` - The running script
    ///
    /// # Returns
    ///
    /// True if a break left the block.
    ///
    /// # Errors
    ///
    /// Returns the error of the first command that fails.
    pub fn execute(
        &self,
        expectb: &mut Expectb,
    ) -> Result<bool, ExpectbExecutorError> {
        for (cmd, (line, keyword)) in self.cmds.iter().zip(&self.places) {
            if expectb.verbose() > 0 || crate::debug::debug_enabled() {
                eprintln!("{}", cmd);
            }
            // The trace above is expectb's, not the script's, so what it
            // allocates isn't counted against the command
            let mark = expectb.alloc_mark();
            let left = cmd.execute(expectb)?;
            if let Some(mark) = mark {
                expectb.check_alloc(mark, *line, keyword)?;
            }
            if left {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Give the commands.
    ///
    /// # Returns
    ///
    /// The commands.
    pub fn as_slice(&self) -> &[Rc<Box<dyn Cmd>>] {
        self.cmds.as_slice()
    }

    /// Give the number of commands.
    ///
    /// # Returns
    ///
    /// The number.
    pub fn len(&self) -> usize {
        self.cmds.len()
    }

    /// Say whether there are no commands.
    ///
    /// # Returns
    ///
    /// True if there are none.
    pub fn is_empty(&self) -> bool {
        self.cmds.is_empty()
    }

    /// Give the number of slots the script's names need.
    ///
    /// # Returns
    ///
    /// The number.
    pub fn slots(&self) -> usize {
        self.slots
    }

    /// Give the variables the script was compiled with.
    ///
    /// # Returns
    ///
    /// Each one's slot and the value it starts with.
    pub fn initial(&self) -> &[(usize, Value)] {
        &self.initial
    }

    /// Give the longest value each slot can hold, if known.
    ///
    /// # Returns
    ///
    /// The sizes, by slot.
    pub fn slot_sizes(&self) -> &[Option<u64>] {
        &self.slot_sizes
    }

    /// Record the limit on the matcher's memory the script was compiled
    /// with.
    ///
    /// # Arguments
    ///
    /// * `limit` - The limit, or None for none
    pub fn set_match_limit(&mut self, limit: Option<u64>) {
        self.match_limit = limit;
    }

    /// Give the limit on the matcher's memory the script was compiled
    /// with.
    ///
    /// # Returns
    ///
    /// The limit, or None for none.
    pub fn match_limit(&self) -> Option<u64> {
        self.match_limit
    }

    /// Give the most bytes a command joins in the scratch buffer.
    ///
    /// # Returns
    ///
    /// The number.
    pub fn scratch_size(&self) -> u64 {
        self.scratch_size
    }

    /// Give the script's control actions.
    ///
    /// # Returns
    ///
    /// Each one's I/O types, action and line.
    pub fn controls(&self) -> &[(Vec<String>, String, usize)] {
        &self.controls
    }

    /// Resolve the names and calls of every command, in order, in the
    /// current block of the resolver.
    ///
    /// # Arguments
    ///
    /// * `r` - The resolver
    pub fn resolve(&mut self, r: &mut Resolver) {
        for cmd in &mut self.cmds {
            Rc::get_mut(cmd)
                .expect("internal error: a command is shared while parsing")
                .resolve(r);
        }
    }

    /// Resolve a script: its names and calls, in a block of its own, and
    /// record the slots they need. The variables are bound first, in a
    /// block around the script's, so that a script setting one overrides
    /// it, as a block inside the script overrides the script's names.
    ///
    /// # Arguments
    ///
    /// * `r`         - The resolver
    /// * `variables` - Each variable's name, without its `$`, and the
    ///                 value it starts with, which may be any a script's
    ///                 own variable can hold
    pub fn resolve_script(
        &mut self,
        r: &mut Resolver,
        variables: &[(&str, Value)],
    ) {
        for (name, value) in variables {
            let mut value = value.clone();
            let (ty, max_len) = match &mut value {
                Value::Pattern(p) => {
                    // It can use the variables given before it
                    p.resolve(r);
                    (NameType::Pattern, p.max_len(r))
                }
                Value::Number(_) | Value::NoneValue => (NameType::Value, None),
                other => {
                    (NameType::Value, other.received().map(|b| b.len() as u64))
                }
            };
            let mut name = NameRef::new(name, 0);
            r.bind_new(&mut name, ty, max_len);
            self.initial.push((name.slot, value));
        }
        r.push();
        self.resolve(r);
        r.pop();
        self.slots = r.slot_count();
        self.controls = r.controls().to_vec();
        self.slot_sizes = r.slot_sizes();
        self.scratch_size = r.scratch_size();
    }

    /// Work out what the matcher needs for these commands and every
    /// command inside them.
    ///
    /// # Returns
    ///
    /// The sizing.
    pub fn match_sizing(&self) -> MatchSizing {
        let mut sizing = MatchSizing::default();
        for cmd in &self.cmds {
            sizing.combine(&cmd.match_sizing());
        }
        sizing
    }
}

/// Say what a command is, for errors and reports: its first word, such as
/// "send", or "assignment to $x". This allocates, so it is worked out when
/// the command is added.
///
/// # Arguments
///
/// * `cmd` - The command
///
/// # Returns
///
/// What it is.
fn keyword(cmd: &dyn Cmd) -> String {
    let text = cmd.to_string();
    let mut words = text.split_whitespace();
    match words.next() {
        Some(word) if word.starts_with('$') => {
            format!("assignment to {}", word)
        }
        Some("unbounded") => words.next().unwrap_or("command").to_string(),
        Some(word) => word.trim_end_matches(';').to_string(),
        None => "command".to_string(),
    }
}

impl Default for Cmds {
    fn default() -> Cmds {
        Cmds::new()
    }
}

impl Clone for Cmds {
    fn clone(&self) -> Self {
        Cmds {
            cmds: self.cmds.clone(),
            slots: self.slots,
            initial: self.initial.clone(),
            controls: self.controls.clone(),
            places: self.places.clone(),
            slot_sizes: self.slot_sizes.clone(),
            scratch_size: self.scratch_size,
            match_limit: self.match_limit,
        }
    }
}

// Commands are written on one line, separated by spaces
impl fmt::Display for Cmds {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut sep = "";
        for cmd in &self.cmds {
            write!(f, "{}{}", sep, cmd)?;
            sep = " ";
        }
        Ok(())
    }
}

/// Write a block of commands surrounded by braces.
///
/// # Arguments
///
/// * `f`    - Where to write
/// * `cmds` - The block
///
/// # Errors
///
/// Returns an error if the writing fails.
fn fmt_block(f: &mut fmt::Formatter<'_>, cmds: &Cmds) -> fmt::Result {
    match cmds.len() {
        0 => write!(f, "{{}}"),
        _ => write!(f, "{{ {} }}", cmds),
    }
}

/// Resolve the commands of a clause, in a block of their own, where
/// expect continue may be used.
///
/// # Arguments
///
/// * `r`    - The resolver
/// * `cmds` - The commands
fn resolve_clause(r: &mut Resolver, cmds: &mut Cmds) {
    r.enter_clause();
    resolve_block(r, cmds);
    r.leave_clause();
}

/// Resolve a block of commands in a block of its own.
///
/// # Arguments
///
/// * `r`    - The resolver
/// * `cmds` - The block
fn resolve_block(r: &mut Resolver, cmds: &mut Cmds) {
    r.push();
    cmds.resolve(r);
    r.pop();
}

/// A command of a script.
pub trait Cmd: std::fmt::Display {
    /// Execute the command.
    ///
    /// # Arguments
    ///
    /// * `expectb` - The running script
    ///
    /// # Returns
    ///
    /// True if a break leaves the block the command is in.
    ///
    /// # Errors
    ///
    /// Returns an error if the command fails, or an exit unwinding.
    fn execute(
        &self,
        expectb: &mut Expectb,
    ) -> Result<bool, ExpectbExecutorError>;

    /// Resolve the names and calls the command uses, and bind the names
    /// it binds.
    ///
    /// # Arguments
    ///
    /// * `r` - The resolver
    fn resolve(&mut self, _r: &mut Resolver) {}

    /// Work out what the matcher needs for this command and every command
    /// inside it.
    ///
    /// # Returns
    ///
    /// The sizing; nothing, for a command that doesn't match input.
    fn match_sizing(&self) -> MatchSizing {
        MatchSizing::default()
    }

    /// Say whether the command itself runs without allocating memory, as
    /// --mem-alloc=parsing-only needs; the blocks inside it answer for
    /// themselves.
    ///
    /// # Returns
    ///
    /// True if it does; false, the default, if nobody has checked.
    fn runs_without_allocating(&self) -> bool {
        false
    }

    /// Give the blocks of commands inside the command, to check them too.
    ///
    /// # Returns
    ///
    /// The blocks; none, the default.
    fn blocks(&self) -> Vec<&Cmds> {
        Vec::new()
    }
}

/// Work out what the matcher needs for a program.
///
/// # Arguments
///
/// * `prog` - The program
///
/// # Returns
///
/// The sizing.
fn program_sizing(prog: &Program) -> MatchSizing {
    MatchSizing::for_program(prog.insts().len() as u64, prog.horns() as u64)
}

/// Resolve the names of a value written in a script, which must hold
/// values, not patterns.
///
/// # Arguments
///
/// * `r`     - The resolver
/// * `value` - The value
///
/// # Returns
///
/// The longest the value can be, if known.
fn resolve_value(r: &mut Resolver, value: &mut ValueExpr) -> Option<u64> {
    let mut total = Some(0u64);
    for piece in &mut value.pieces {
        let len = match piece {
            Piece::Literal(bytes) => Some(bytes.len() as u64),
            Piece::Name(name) => r.lookup_value(name).and_then(|i| i.max_len),
            _ => Some(0),
        };
        total = match (total, len) {
            (Some(t), Some(l)) => Some(t.saturating_add(l)),
            _ => None,
        };
    }
    total
}

/// Resolve the names of what a print statement or a prompt prints.
///
/// # Arguments
///
/// * `r`     - The resolver
/// * `print` - What it prints
fn resolve_print(r: &mut Resolver, print: &mut PrintExpr) {
    for piece in &mut print.pieces {
        match piece {
            PrintPiece::Text(_) => {}
            PrintPiece::Value(v) | PrintPiece::AsText(v) => {
                for name in v.names_mut() {
                    r.lookup(name);
                }
            }
        }
    }
}

/// Check that a pattern whose match is captured has a longest match, or
/// that the capture is marked unbounded.
///
/// # Arguments
///
/// * `r`         - The resolver
/// * `pattern`   - The pattern
/// * `unbounded` - True if the capture is marked unbounded
/// * `line`      - The line of the capture
///
/// # Returns
///
/// The longest the capture can be, if known.
fn check_capture(
    r: &mut Resolver,
    pattern: &Pattern,
    unbounded: bool,
    line: usize,
) -> Option<u64> {
    let max = pattern.max_len(r);
    if max.is_none() && !unbounded {
        r.error(
            line,
            &format!(
                "the pattern {} has no longest match, so capturing it needs \
                 unbounded, or bound the pattern, as with .{{0,200}}? in \
                 place of .*?",
                pattern
            ),
        );
    }
    max
}

/// Leave a loop, or end the script outside one, giving the loop a value
/// if it is assigned.
#[derive(Clone, Debug)]
pub struct Break {
    /// The value it gives the loop, if any
    value: Option<ValueExpr>,
    /// The line it is on
    line: usize,
    /// The slot of the loop's value, once resolved
    target: Option<usize>,
}

impl Break {
    /// Make a break with no value.
    ///
    /// # Returns
    ///
    /// The command.
    pub fn new() -> Break {
        Break {
            value: None,
            line: 0,
            target: None,
        }
    }

    /// Make a break, with or without a value.
    ///
    /// # Arguments
    ///
    /// * `value` - The value it gives the loop, if any
    /// * `line`  - The line it is on
    ///
    /// # Returns
    ///
    /// The command.
    pub fn with_value(value: Option<ValueExpr>, line: usize) -> Break {
        Break {
            value,
            line,
            target: None,
        }
    }
}

impl Default for Break {
    fn default() -> Break {
        Break::new()
    }
}

impl fmt::Display for Break {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.value {
            None => write!(f, "break;"),
            Some(value) => write!(f, "break {};", value),
        }
    }
}

impl Cmd for Break {
    /// A break with no value only leaves the loop
    fn runs_without_allocating(&self) -> bool {
        self.value.is_none()
    }

    fn execute(
        &self,
        expectb: &mut Expectb,
    ) -> Result<bool, ExpectbExecutorError> {
        if let (Some(value), Some(slot)) = (&self.value, self.target) {
            let value = value.eval(expectb)?;
            expectb.set_value(slot, value);
        }
        Ok(true)
    }

    fn resolve(&mut self, r: &mut Resolver) {
        if let Some(value) = &mut self.value {
            resolve_value(r, value);
        }
        match (r.innermost_loop(), &self.value) {
            (None, Some(_)) => {
                r.error(self.line, "break with a value isn't in a loop")
            }
            (Some(None), Some(_)) => r.error(
                self.line,
                "break gives a value, but its loop isn't assigned to a name",
            ),
            (Some(Some(_)), None) => r.error(
                self.line,
                "the loop is assigned to a name, so its break must give a \
                 value",
            ),
            (Some(slot), Some(_)) => self.target = slot,
            _ => {}
        }
    }
}

/// The status an exit statement ends a script with.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ExitStatus {
    /// The script succeeded
    Success,
    /// The script failed
    Failure,
}

impl fmt::Display for ExitStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let exit_status = match self {
            ExitStatus::Success => "success",
            ExitStatus::Failure => "failure",
        };
        write!(f, "{}", exit_status)
    }
}

/// End the script with a status.
#[derive(Clone, Debug)]
pub struct Exit {
    /// The status
    status: ExitStatus,
}

impl Exit {
    /// Make an exit statement.
    ///
    /// # Arguments
    ///
    /// * `status` - The status
    ///
    /// # Returns
    ///
    /// The statement.
    pub fn new(status: ExitStatus) -> Exit {
        Exit { status }
    }
}

impl fmt::Display for Exit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "exit {};", self.status)
    }
}

impl Cmd for Exit {
    fn runs_without_allocating(&self) -> bool {
        true
    }

    fn execute(
        &self,
        _expectb: &mut Expectb,
    ) -> Result<bool, ExpectbExecutorError> {
        // Unwind to Expectb::execute, which ends the run with the status,
        // rather than ending the process: a program using the library
        // decides what an exit means for it
        Err(ExpectbExecutorError::Exit(self.status))
    }
}

/// A pattern and its program: compiled when the script is parsed, or,
/// for a pattern that uses names, each time it runs.
#[derive(Clone, Debug)]
struct Compiled {
    /// The pattern, as written
    pattern: Pattern,
    /// The program, if the pattern uses no names
    program: Option<Program>,
}

impl Compiled {
    /// Compile a pattern, unless it uses names.
    ///
    /// # Arguments
    ///
    /// * `pattern` - The pattern
    ///
    /// # Returns
    ///
    /// The compiled pattern.
    fn new(pattern: Pattern) -> Compiled {
        let program = match pattern.has_names() {
            true => None,
            false => Some(Program::compile(&[&pattern])),
        };
        Compiled { pattern, program }
    }
}

/// Give the program for some patterns: the one compiled when the script
/// was parsed, or one compiled now, with names filled in.
///
/// # Arguments
///
/// * `expectb`  - The running script
/// * `program`  - The program compiled when parsed, if there is one
/// * `patterns` - The patterns
///
/// # Returns
///
/// The program, which is borrowed or made now.
///
/// # Errors
///
/// Returns an error if a name holds a value that can't be matched.
fn program_now<'a>(
    expectb: &mut Expectb,
    program: &'a Option<Program>,
    patterns: &[&Pattern],
) -> Result<std::borrow::Cow<'a, Program>, ExpectbExecutorError> {
    if let Some(program) = program {
        return Ok(std::borrow::Cow::Borrowed(program));
    }
    let filled = patterns
        .iter()
        .map(|p| p.substitute(expectb))
        .collect::<Result<Vec<_>, _>>()?;
    let refs: Vec<&Pattern> = filled.iter().collect();
    let program = Program::compile(&refs);
    expectb.make_room(&program);
    Ok(std::borrow::Cow::Owned(program))
}

/// Give the kind of value an expect or match that nothing matched has:
/// nomatch, timeout or eof.
///
/// # Arguments
///
/// * `expectb` - The running script
/// * `outcome` - The outcome
///
/// # Returns
///
/// The kind.
fn unmatched_kind(expectb: &Expectb, outcome: &Outcome) -> BytesKind {
    match (outcome.cut_short, expectb.last_was_eof()) {
        (false, _) => BytesKind::NoMatch,
        (true, true) => BytesKind::Eof,
        (true, false) => BytesKind::Timeout,
    }
}

/// How an expect or match matches, as expect(1)'s -timeout and
/// -notransfer say: written `within seconds` and `peek` after the
/// command's keyword.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MatchOptions {
    /// The timeout for this command alone, in place of config timeout
    pub within: Option<Duration>,
    /// True to leave what matched unconsumed, so the next command sees it
    pub peek: bool,
    /// True if the command is marked unbounded, so that peek may keep a
    /// match with no longest length
    pub unbounded: bool,
    /// The line of the command, for errors
    pub line: usize,
}

impl MatchOptions {
    /// Check, once names are resolved, that what peek keeps is bounded,
    /// as a capture must be, unless the command is marked unbounded.
    ///
    /// # Arguments
    ///
    /// * `r`       - The resolver
    /// * `max_len` - The longest the command's match can be, if known
    fn check(&self, r: &mut Resolver, max_len: Option<u64>) {
        if self.peek && max_len.is_none() && !self.unbounded {
            r.error(
                self.line,
                "this pattern has no longest match, so peek, which keeps \
                 what it matched, needs unbounded, or bound the pattern, as \
                 with .{0,200}? in place of .*?",
            );
        }
    }
}

impl fmt::Display for MatchOptions {
    /// Write the options as in a script, each followed by a space.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(within) = self.within {
            write!(f, "within {} ", within.as_secs_f64())?;
        }
        if self.peek {
            write!(f, "peek ")?;
        }
        Ok(())
    }
}

/// Wait for input matching a pattern and consume it.
#[derive(Clone, Debug)]
pub struct Expect {
    /// The pattern and its program
    compiled: Compiled,
    /// How it matches
    options: MatchOptions,
}

impl Expect {
    /// Make an expect command, compiling its pattern.
    ///
    /// # Arguments
    ///
    /// * `pattern` - The pattern to match
    ///
    /// # Returns
    ///
    /// The command.
    pub fn new(pattern: Pattern) -> Expect {
        Expect {
            compiled: Compiled::new(pattern),
            options: MatchOptions::default(),
        }
    }

    /// Give the command options.
    ///
    /// # Arguments
    ///
    /// * `options` - How it matches
    ///
    /// # Returns
    ///
    /// The command.
    pub fn with_options(mut self, options: MatchOptions) -> Expect {
        self.options = options;
        self
    }

    /// Give how the command matches.
    ///
    /// # Returns
    ///
    /// Its options.
    pub fn options(&self) -> MatchOptions {
        self.options
    }

    /// Match, and store the value in a slot: the bytes matched, or
    /// nomatch, timeout or eof with the bytes that came.
    ///
    /// # Arguments
    ///
    /// * `expectb` - The running script
    /// * `slot`    - The slot
    ///
    /// # Errors
    ///
    /// Returns an error if a read fails.
    fn store(
        &self,
        expectb: &mut Expectb,
        slot: usize,
    ) -> Result<(), ExpectbExecutorError> {
        let program = program_now(
            expectb,
            &self.compiled.program,
            &[&self.compiled.pattern],
        )?;
        expectb.start_capture();
        let outcome = expectb.run_matcher(&program, &self.options);
        expectb.end_capture();
        let outcome = outcome?;
        let kind = match outcome.winner {
            Some(_) => BytesKind::Bytes,
            None => unmatched_kind(expectb, &outcome),
        };
        expectb.store_capture(slot, kind);
        Ok(())
    }
}

impl fmt::Display for Expect {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "expect {}{};", self.options, self.compiled.pattern)
    }
}

impl Cmd for Expect {
    /// A pattern compiled when parsed is matched in the matcher's own
    /// memory; peek keeps what matched
    fn runs_without_allocating(&self) -> bool {
        self.compiled.program.is_some() && !self.options.peek
    }

    /// Wait for input matching the pattern and consume it. It is an error
    /// if the input doesn't match or doesn't arrive in time.
    fn execute(
        &self,
        expectb: &mut Expectb,
    ) -> Result<bool, ExpectbExecutorError> {
        // With expect_before or expect_after, the expect is a match of
        // their tries and its own pattern, as in expect(1)
        let (before, after) = expectb.extras();
        if before.is_some() || after.is_some() {
            let own = [Try::new(self.compiled.pattern.clone(), Cmds::new())];
            loop {
                match run_clauses(
                    expectb,
                    &own,
                    &None,
                    Ends::default(),
                    None,
                    &self.options,
                ) {
                    Err(ExpectbExecutorError::Continue(keep)) => {
                        expectb.continue_timer(keep)
                    }
                    Err(e) => return Err(e),
                    Ok(Ran::Done(left)) => return Ok(left),
                    Ok(Ran::Unhandled(outcome)) => {
                        return Err(self.failure(expectb, &outcome))
                    }
                }
            }
        }

        let program = program_now(
            expectb,
            &self.compiled.program,
            &[&self.compiled.pattern],
        )?;
        let outcome = expectb.run_matcher(&program, &self.options)?;
        match outcome.winner {
            Some(_) => Ok(false),
            None => Err(self.failure(expectb, &outcome)),
        }
    }

    fn resolve(&mut self, r: &mut Resolver) {
        self.compiled.pattern.resolve(r);
        let max_len = self.compiled.pattern.max_len(r);
        self.options.check(r, max_len);
    }

    fn match_sizing(&self) -> MatchSizing {
        self.compiled
            .program
            .as_ref()
            .map_or_else(MatchSizing::default, program_sizing)
    }
}

impl Expect {
    /// Make the error for an expect that nothing matched.
    ///
    /// # Arguments
    ///
    /// * `expectb` - The running script
    /// * `outcome` - The outcome
    ///
    /// # Returns
    ///
    /// The error: a mismatch, or a timeout or the end of the input.
    fn failure(
        &self,
        expectb: &Expectb,
        outcome: &Outcome,
    ) -> ExpectbExecutorError {
        match outcome.cut_short {
            false => ExpectbExecutorError::ExpectMismatch(
                self.compiled.pattern.to_string(),
                expectb.looked_at(),
            ),
            true => ExpectbExecutorError::ExpectTimeout(
                self.compiled.pattern.to_string(),
                expectb.looked_at(),
            ),
        }
    }
}

/// Execute commands repeatedly, until a break.
#[derive(Clone)]
pub struct Loop {
    /// The commands
    cmds: Cmds,
    /// The slot its value goes in, if it is assigned
    value_slot: Option<usize>,
}

impl Loop {
    /// Make a loop.
    ///
    /// # Arguments
    ///
    /// * `cmds` - The commands
    ///
    /// # Returns
    ///
    /// The loop.
    pub fn new(cmds: Cmds) -> Loop {
        Loop {
            cmds,
            value_slot: None,
        }
    }

    /// Resolve the loop's commands, as a loop whose value goes in a slot,
    /// if it is assigned.
    ///
    /// # Arguments
    ///
    /// * `r`    - The resolver
    /// * `slot` - The slot of its value, if it is assigned
    fn resolve_loop(&mut self, r: &mut Resolver, slot: Option<usize>) {
        self.value_slot = slot;
        r.enter_loop(slot);
        resolve_block(r, &mut self.cmds);
        r.leave_loop();
    }
}

impl fmt::Display for Loop {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "loop ")?;
        fmt_block(f, &self.cmds)
    }
}

impl Cmd for Loop {
    /// A loop with no value; its commands answer for themselves
    fn runs_without_allocating(&self) -> bool {
        self.value_slot.is_none()
    }

    fn blocks(&self) -> Vec<&Cmds> {
        vec![&self.cmds]
    }

    fn execute(
        &self,
        expectb: &mut Expectb,
    ) -> Result<bool, ExpectbExecutorError> {
        while !self.cmds.execute(expectb)? {}
        Ok(false)
    }

    fn resolve(&mut self, r: &mut Resolver) {
        self.resolve_loop(r, None);
    }

    fn match_sizing(&self) -> MatchSizing {
        self.cmds.match_sizing()
    }
}

/// One horn of a match: a pattern, and the commands to execute if it
/// wins, which may see what it matched under a name.
#[derive(Clone)]
pub struct Try {
    /// The name what it matched is bound to, if it captures
    capture: Option<NameRef>,
    /// True if the capture may grow without limit
    unbounded: bool,
    /// True if the capture's longest length is known, once resolved, so
    /// that its name's buffer can be made before the run
    capture_bounded: bool,
    /// The pattern
    pattern: Pattern,
    /// The commands to execute if the pattern wins
    cmds: Cmds,
}

impl fmt::Display for Try {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "try ")?;
        if let Some(name) = &self.capture {
            write!(f, "{} = ", name)?;
            if self.unbounded {
                write!(f, "unbounded ")?;
            }
        }
        write!(f, "{} ", self.pattern)?;
        fmt_block(f, &self.cmds)
    }
}

impl Try {
    /// Resolve a try: its pattern in the block around, and its capture
    /// and commands in a block of their own, where expect continue may be
    /// used.
    ///
    /// # Arguments
    ///
    /// * `r`    - The resolver
    /// * `line` - The line, for errors
    fn resolve_try(&mut self, r: &mut Resolver, line: usize) {
        self.pattern.resolve(r);
        r.push();
        if let Some(name) = &mut self.capture {
            let max = check_capture(r, &self.pattern, self.unbounded, line);
            self.capture_bounded = max.is_some();
            r.bind_new(name, NameType::Value, max);
        }
        r.enter_clause();
        self.cmds.resolve(r);
        r.leave_clause();
        r.pop();
    }

    /// Make a try clause.
    ///
    /// # Arguments
    ///
    /// * `pattern` - The pattern
    /// * `cmds`    - The commands to execute if the pattern wins
    ///
    /// # Returns
    ///
    /// The clause.
    pub fn new(pattern: Pattern, cmds: Cmds) -> Try {
        Try {
            capture: None,
            unbounded: false,
            capture_bounded: false,
            pattern,
            cmds,
        }
    }

    /// Make a try clause that binds what it matches to a name.
    ///
    /// # Arguments
    ///
    /// * `capture`   - The name, and whether it may grow without limit
    /// * `pattern`   - The pattern
    /// * `cmds`      - The commands to execute if the pattern wins
    ///
    /// # Returns
    ///
    /// The clause.
    pub fn capturing(
        capture: Option<(NameRef, bool)>,
        pattern: Pattern,
        cmds: Cmds,
    ) -> Try {
        let (capture, unbounded) = match capture {
            Some((name, unbounded)) => (Some(name), unbounded),
            None => (None, false),
        };
        Try {
            capture,
            unbounded,
            capture_bounded: false,
            pattern,
            cmds,
        }
    }
}

/// Wait for input that some try's pattern matches, then execute the
/// commands of the first try that matched.
#[derive(Clone)]
pub struct Match {
    /// The horns, in order
    tries: Vec<Try>,
    /// The commands to execute if no horn matches, if any
    otherwise: Option<Cmds>,
    /// The commands to execute if no horn matched before the timeout, or
    /// the reads, ran out, in place of otherwise, as expect(1)'s timeout
    /// pattern
    timeout: Option<Cmds>,
    /// The commands to execute if no horn matched before the input ended,
    /// in place of otherwise, as expect(1)'s eof pattern
    eof: Option<Cmds>,
    /// Every horn's pattern compiled into one program, if none uses names
    program: Option<Program>,
    /// How it matches
    options: MatchOptions,
    /// True if a clause calls received(), so what came is kept for it
    keeps_received: bool,
}

impl Match {
    /// Make a match command, compiling the patterns of its horns.
    ///
    /// # Arguments
    ///
    /// * `tries`     - The horns, in order
    /// * `otherwise` - The commands to execute if no horn matches, if any
    ///
    /// # Returns
    ///
    /// The command.
    pub fn new(tries: Vec<Try>, otherwise: Option<Cmds>) -> Match {
        let patterns: Vec<&Pattern> =
            tries.iter().map(|t| &t.pattern).collect();
        let program = match patterns.iter().any(|p| p.has_names()) {
            true => None,
            false => Some(Program::compile(&patterns)),
        };
        Match {
            tries,
            otherwise,
            timeout: None,
            eof: None,
            program,
            options: MatchOptions::default(),
            keeps_received: false,
        }
    }

    /// Give the match its timeout and eof clauses.
    ///
    /// # Arguments
    ///
    /// * `timeout` - The commands to execute on a timeout, if any
    /// * `eof`     - The commands to execute at the end of the input, if
    ///               any
    ///
    /// # Returns
    ///
    /// The command.
    pub fn with_ends(
        mut self,
        timeout: Option<Cmds>,
        eof: Option<Cmds>,
    ) -> Match {
        self.timeout = timeout;
        self.eof = eof;
        self
    }

    /// Give the command options.
    ///
    /// # Arguments
    ///
    /// * `options` - How it matches
    ///
    /// # Returns
    ///
    /// The command.
    pub fn with_options(mut self, options: MatchOptions) -> Match {
        self.options = options;
        self
    }

    /// Give how the command matches.
    ///
    /// # Returns
    ///
    /// Its options.
    pub fn options(&self) -> MatchOptions {
        self.options
    }

    /// Match, and execute the winner's commands, or otherwise's.
    ///
    /// # Arguments
    ///
    /// * `expectb` - The running script
    /// * `target`  - The slot the match's value goes in, if it is
    ///               assigned
    ///
    /// # Returns
    ///
    /// True if a break left the block.
    ///
    /// # Errors
    ///
    /// Returns an error if a read or a command fails.
    fn run(
        &self,
        expectb: &mut Expectb,
        target: Option<usize>,
    ) -> Result<bool, ExpectbExecutorError> {
        loop {
            match run_clauses(
                expectb,
                &self.tries,
                &self.program,
                Ends {
                    otherwise: self.otherwise.as_ref(),
                    timeout: self.timeout.as_ref(),
                    eof: self.eof.as_ref(),
                    keep: self.keeps_received,
                },
                target,
                &self.options,
            ) {
                // expect continue: match again
                Err(ExpectbExecutorError::Continue(keep)) => {
                    expectb.continue_timer(keep)
                }
                Err(e) => return Err(e),
                Ok(Ran::Done(left)) => return Ok(left),
                Ok(Ran::Unhandled(_)) => return Ok(false),
            }
        }
    }

    /// Resolve the match: each try's pattern in the block around, and its
    /// capture and commands in a block of their own.
    ///
    /// # Arguments
    ///
    /// * `r`    - The resolver
    /// * `line` - The line of the match, for errors
    fn resolve_match(&mut self, r: &mut Resolver, line: usize) {
        let calls = r.received_calls();
        for one_try in &mut self.tries {
            one_try.resolve_try(r, line);
        }
        for clause in [&mut self.timeout, &mut self.eof, &mut self.otherwise]
            .into_iter()
            .flatten()
        {
            resolve_clause(r, clause);
        }
        self.keeps_received = r.received_calls() > calls;
        let max_len = self.max_len(r);
        self.options.check(r, max_len);
    }

    /// Give the longest match of any try, once resolved.
    ///
    /// # Arguments
    ///
    /// * `r` - The resolver
    ///
    /// # Returns
    ///
    /// The number of bytes, or None if a try has no longest match.
    fn max_len(&self, r: &Resolver) -> Option<u64> {
        self.tries
            .iter()
            .try_fold(0u64, |most, t| Some(most.max(t.pattern.max_len(r)?)))
    }
}

impl fmt::Display for Match {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "match {}{{", self.options)?;
        for one_try in &self.tries {
            write!(f, " {}", one_try)?;
        }
        for (word, clause) in [
            ("timeout", &self.timeout),
            ("eof", &self.eof),
            ("otherwise", &self.otherwise),
        ] {
            if let Some(cmds) = clause {
                write!(f, " {} ", word)?;
                fmt_block(f, cmds)?;
            }
        }
        write!(f, " }}")
    }
}

impl Cmd for Match {
    /// Tries compiled when parsed, whose captures have a longest length,
    /// and no clause that calls received(), which keeps what came, nor
    /// peek
    fn runs_without_allocating(&self) -> bool {
        self.program.is_some()
            && self
                .tries
                .iter()
                .all(|t| t.capture.is_none() || t.capture_bounded)
            && !self.keeps_received
            && !self.options.peek
    }

    fn blocks(&self) -> Vec<&Cmds> {
        let mut blocks: Vec<&Cmds> =
            self.tries.iter().map(|t| &t.cmds).collect();
        blocks.extend(
            [&self.timeout, &self.eof, &self.otherwise]
                .into_iter()
                .flatten(),
        );
        blocks
    }

    /// Wait for input that some try matches, or the command is cut short,
    /// then execute the commands of the first try that matched. If no try
    /// matches, execute the otherwise commands, if any.
    fn execute(
        &self,
        expectb: &mut Expectb,
    ) -> Result<bool, ExpectbExecutorError> {
        self.run(expectb, None)
    }

    fn resolve(&mut self, r: &mut Resolver) {
        self.resolve_match(r, 0);
    }

    fn match_sizing(&self) -> MatchSizing {
        let mut sizing = self
            .program
            .as_ref()
            .map_or_else(MatchSizing::default, program_sizing);
        for one_try in &self.tries {
            sizing.combine(&one_try.cmds.match_sizing());
        }
        for clause in [&self.timeout, &self.eof, &self.otherwise]
            .into_iter()
            .flatten()
        {
            sizing.combine(&clause.match_sizing());
        }
        sizing
    }
}

/// Where a print statement prints.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PrintTo {
    /// Standard output, with no newline
    Print,
    /// Standard output, with a newline
    Println,
    /// Standard error, with no newline
    Eprint,
    /// Standard error, with a newline
    Eprintln,
    /// The user's terminal, /dev/tty, or standard error if there is none,
    /// with no newline
    SendTty,
}

impl PrintTo {
    /// Give the statement's keyword.
    ///
    /// # Returns
    ///
    /// The keyword.
    fn keyword(&self) -> &'static str {
        match self {
            PrintTo::Print => "print",
            PrintTo::Println => "println",
            PrintTo::Eprint => "eprint",
            PrintTo::Eprintln => "eprintln",
            PrintTo::SendTty => "send_tty",
        }
    }
}

/// Print text and values.
#[derive(Clone, Debug)]
pub struct PrintCmd {
    /// Where it prints
    to: PrintTo,
    /// What it prints
    expr: PrintExpr,
}

impl PrintCmd {
    /// Say whether everything printed is text written in the script.
    ///
    /// # Returns
    ///
    /// True if it is.
    fn text_only(&self) -> bool {
        self.expr
            .pieces
            .iter()
            .all(|p| matches!(p, crate::value::PrintPiece::Text(_)))
    }

    /// Print text written in the script, a piece at a time, so that
    /// nothing is copied.
    ///
    /// # Arguments
    ///
    /// * `expectb` - The running script
    ///
    /// # Errors
    ///
    /// Returns an error if writing fails.
    fn print_text(
        &self,
        expectb: &mut Expectb,
    ) -> Result<bool, ExpectbExecutorError> {
        let newline = matches!(self.to, PrintTo::Println | PrintTo::Eprintln);
        let texts = self.expr.pieces.iter().filter_map(|p| match p {
            crate::value::PrintPiece::Text(t) => Some(t.as_bytes()),
            _ => None,
        });
        let end: &[u8] = if newline { b"\n" } else { b"" };
        for bytes in texts.chain(std::iter::once(end)) {
            match self.to {
                PrintTo::Eprint | PrintTo::Eprintln => {
                    let mut err = stderr();
                    err.write_all(bytes)?;
                    err.flush()?;
                }
                _ => expectb.print_stdout(bytes)?,
            }
        }
        Ok(false)
    }

    /// Make a print statement.
    ///
    /// # Arguments
    ///
    /// * `to`   - Where it prints
    /// * `expr` - What it prints
    ///
    /// # Returns
    ///
    /// The statement.
    pub fn new(to: PrintTo, expr: PrintExpr) -> PrintCmd {
        PrintCmd { to, expr }
    }
}

impl fmt::Display for PrintCmd {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {};", self.to.keyword(), self.expr)
    }
}

impl Cmd for PrintCmd {
    /// Text written in the script, printed piece by piece; values are
    /// formatted, and send_tty opens /dev/tty
    fn runs_without_allocating(&self) -> bool {
        self.to != PrintTo::SendTty && self.text_only()
    }

    fn execute(
        &self,
        expectb: &mut Expectb,
    ) -> Result<bool, ExpectbExecutorError> {
        if self.to != PrintTo::SendTty && self.text_only() {
            return self.print_text(expectb);
        }
        let mut bytes = self.expr.eval(expectb)?;
        if matches!(self.to, PrintTo::Println | PrintTo::Eprintln) {
            bytes.push(b'\n');
        }
        match self.to {
            PrintTo::Print | PrintTo::Println => {
                expectb.print_stdout(&bytes)?
            }
            PrintTo::Eprint | PrintTo::Eprintln => {
                let mut err = stderr();
                err.write_all(&bytes)?;
                err.flush()?;
            }
            PrintTo::SendTty => crate::ask::send_tty(&bytes)?,
        }
        Ok(false)
    }

    fn resolve(&mut self, r: &mut Resolver) {
        resolve_print(r, &mut self.expr);
    }
}

/// Make a print statement of plain text, as `print "text";`.
///
/// # Arguments
///
/// * `to`     - Where it prints
/// * `string` - The text
///
/// # Returns
///
/// The statement.
fn print_text(to: PrintTo, string: String) -> PrintCmd {
    PrintCmd::new(to, PrintExpr::new(vec![PrintPiece::Text(string)]))
}

/// Print text with no newline, on standard output.
pub struct Print;
impl Print {
    /// Make the statement.
    ///
    /// # Arguments
    ///
    /// * `string` - The text
    ///
    /// # Returns
    ///
    /// The statement.
    #[allow(clippy::new_ret_no_self)]
    pub fn new(string: String) -> PrintCmd {
        print_text(PrintTo::Print, string)
    }
}

/// Print text and a newline, on standard output.
pub struct Println;
impl Println {
    /// Make the statement.
    ///
    /// # Arguments
    ///
    /// * `string` - The text
    ///
    /// # Returns
    ///
    /// The statement.
    #[allow(clippy::new_ret_no_self)]
    pub fn new(string: String) -> PrintCmd {
        print_text(PrintTo::Println, string)
    }
}

/// Print text with no newline, on standard error.
pub struct Eprint;
impl Eprint {
    /// Make the statement.
    ///
    /// # Arguments
    ///
    /// * `string` - The text
    ///
    /// # Returns
    ///
    /// The statement.
    #[allow(clippy::new_ret_no_self)]
    pub fn new(string: String) -> PrintCmd {
        print_text(PrintTo::Eprint, string)
    }
}

/// Print text and a newline, on standard error.
pub struct Eprintln;
impl Eprintln {
    /// Make the statement.
    ///
    /// # Arguments
    ///
    /// * `string` - The text
    ///
    /// # Returns
    ///
    /// The statement.
    #[allow(clippy::new_ret_no_self)]
    pub fn new(string: String) -> PrintCmd {
        print_text(PrintTo::Eprintln, string)
    }
}

/// Send bytes to the I/O object.
#[derive(Clone, Debug)]
pub struct Send {
    /// What it sends
    expr: ValueExpr,
    /// Its bytes, joined when parsed, if they are all written in the
    /// script
    literal: Option<Vec<u8>>,
    /// The longest it can be, once resolved, if that is known, so that
    /// its pieces can be joined in the scratch buffer
    max_len: Option<u64>,
}

impl Send {
    /// Make a send of bytes written in the script.
    ///
    /// # Arguments
    ///
    /// * `expr` - The bytes
    ///
    /// # Returns
    ///
    /// The command.
    pub fn new(expr: SendExpr) -> Send {
        Send::value(ValueExpr::new(vec![Piece::Literal(expr.bytes)]))
    }

    /// Make a send of a value: hex and text strings and names, joined.
    ///
    /// # Arguments
    ///
    /// * `expr` - The value
    ///
    /// # Returns
    ///
    /// The command.
    pub fn value(expr: ValueExpr) -> Send {
        let literal = expr.literal_bytes();
        Send {
            expr,
            literal,
            max_len: None,
        }
    }
}

impl fmt::Display for Send {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "send {};", self.expr)
    }
}

/// An argument of a control action.
#[derive(Clone, Debug, PartialEq)]
pub enum ControlArg {
    /// A number
    Number(f64),
    /// A word, such as on or off
    Word(String),
    /// Bytes, from a text or hex string
    Bytes(Vec<u8>),
}

impl fmt::Display for ControlArg {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ControlArg::Number(n) => write!(f, "{}", Value::Number(*n)),
            ControlArg::Word(w) => write!(f, "{}", w),
            ControlArg::Bytes(b) => crate::value::fmt_hex(f, b),
        }
    }
}

/// Describe the arguments a control action takes, for an error.
///
/// # Arguments
///
/// * `kinds` - Their kinds
///
/// # Returns
///
/// The description, such as "a number and a word".
fn describe_kinds(kinds: &[crate::io::ControlArgKind]) -> String {
    use crate::io::ControlArgKind;
    let words: Vec<&str> = kinds
        .iter()
        .map(|k| match k {
            ControlArgKind::Number => "a number",
            ControlArgKind::Word => "a word",
            ControlArgKind::Bytes => "a string",
        })
        .collect();
    match words.as_slice() {
        [] => "no arguments".to_string(),
        [one] => one.to_string(),
        [rest @ .., last] => format!("{} and {}", rest.join(", "), last),
    }
}

/// Do something particular to a kind of I/O object, such as sending a
/// break on a tty, as expect(1)'s send -break does: `control io types
/// action args;`. The action and its arguments are checked against the
/// types when the script is parsed, and the I/O object against the types
/// and its own actions before the script runs.
#[derive(Clone, Debug)]
pub struct Control {
    /// The I/O types it is for, as on the command line
    types: Vec<String>,
    /// The action
    action: String,
    /// Its arguments
    args: Vec<ControlArg>,
    /// The line it is on
    line: usize,
}

impl Control {
    /// Make a control statement.
    ///
    /// # Arguments
    ///
    /// * `types`  - The I/O types it is for
    /// * `action` - The action
    /// * `args`   - Its arguments
    /// * `line`   - The line it is on
    ///
    /// # Returns
    ///
    /// The statement.
    pub fn new(
        types: Vec<String>,
        action: &str,
        args: Vec<ControlArg>,
        line: usize,
    ) -> Control {
        Control {
            types,
            action: action.to_string(),
            args,
            line,
        }
    }
}

impl fmt::Display for Control {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "control io {} {}", self.types.join("|"), self.action)?;
        for arg in &self.args {
            write!(f, " {}", arg)?;
        }
        write!(f, ";")
    }
}

impl Cmd for Control {
    fn runs_without_allocating(&self) -> bool {
        true
    }

    fn execute(
        &self,
        expectb: &mut Expectb,
    ) -> Result<bool, ExpectbExecutorError> {
        expectb.control_io(&self.action, &self.args).map_err(|e| {
            ExpectbExecutorError::AtLine(self.line, e.to_string())
        })?;
        Ok(false)
    }

    /// Check the action and its arguments against each type, and record
    /// them, so that the I/O object is checked once it is opened, before
    /// the script runs.
    fn resolve(&mut self, r: &mut Resolver) {
        for (i, io_type) in self.types.iter().enumerate() {
            if !crate::io::IO_TYPES.contains(&io_type.as_str()) {
                r.error(
                    self.line,
                    &format!(
                        "control io: \"{}\" isn't an I/O type; they are: {}",
                        io_type,
                        crate::io::IO_TYPES.join(", ")
                    ),
                );
                continue;
            }
            if self.types[..i].contains(io_type) {
                r.error(
                    self.line,
                    &format!("control io: {} is given twice", io_type),
                );
                continue;
            }
            let specs = crate::io::type_controls(io_type);
            let spec = match specs.iter().find(|s| s.action == self.action) {
                Some(spec) => spec,
                None => {
                    let have: Vec<&str> =
                        specs.iter().map(|s| s.action).collect();
                    r.error(
                        self.line,
                        &format!(
                            "control io: the {} I/O type has no action \
                             \"{}\"; its actions are: {}",
                            io_type,
                            self.action,
                            match have.is_empty() {
                                true => "none".to_string(),
                                false => have.join(", "),
                            }
                        ),
                    );
                    continue;
                }
            };
            let kinds_match = spec.args.len() == self.args.len()
                && spec.args.iter().zip(&self.args).all(|(kind, arg)| {
                    matches!(
                        (kind, arg),
                        (
                            crate::io::ControlArgKind::Number,
                            ControlArg::Number(_)
                        ) | (
                            crate::io::ControlArgKind::Word,
                            ControlArg::Word(_)
                        ) | (
                            crate::io::ControlArgKind::Bytes,
                            ControlArg::Bytes(_)
                        )
                    )
                });
            if !kinds_match {
                r.error(
                    self.line,
                    &format!(
                        "control io: {} on {} takes {}",
                        self.action,
                        io_type,
                        describe_kinds(spec.args)
                    ),
                );
            }
        }
        r.note_control(&self.types, &self.action, self.line);
    }
}

impl Cmd for Send {
    /// Bytes written in the script, the bytes one name holds, or pieces
    /// whose longest length is known, joined in the scratch buffer
    fn runs_without_allocating(&self) -> bool {
        self.literal.is_some()
            || self.expr.single_name().is_some()
            || self.max_len.is_some()
    }

    fn execute(
        &self,
        expectb: &mut Expectb,
    ) -> Result<bool, ExpectbExecutorError> {
        if let Some(bytes) = &self.literal {
            expectb.send_bytes(bytes, None)?;
        } else if let Some(name) = self.expr.single_name() {
            expectb.send_slot(name.slot, &name.name)?;
        } else {
            expectb.send_joined(&self.expr)?;
        }
        Ok(false)
    }

    fn resolve(&mut self, r: &mut Resolver) {
        self.max_len = resolve_value(r, &mut self.expr);
        if let Some(max_len) = self.max_len {
            r.note_scratch(max_len);
        }
    }
}

/// A setting that the config statement changes.
#[derive(Clone, Debug, PartialEq)]
pub enum Setting {
    /// The longest an expect or match waits for input, or None for no
    /// limit
    Timeout(Option<Duration>),
    /// The most reads an expect or match may issue, or None for no limit
    MaxRetries(Option<u32>),
    /// True to copy what is read to standard output, as expect(1)'s
    /// log_user does
    LogUser(bool),
    /// True to match upper case letters in the input as if lower case, as
    /// expect(1)'s -nocase does
    Nocase(bool),
    /// True for expect continue to keep the deadline of the command it
    /// continues, as expect(1)'s exp_continue -continue_timer does; false
    /// to start the timer again
    ContinueTimer(bool),
    /// Log the conversation to this file, as expect(1)'s log_file does,
    /// or None to stop
    LogFile(Option<String>),
}

/// The settings `$x = config name;` can read, beside those config sets.
pub const READ_ONLY_SETTINGS: &[&str] = &[
    "host",
    "user",
    "read_size",
    "max_match_memory",
    "expect_tty_max",
    "peer_host",
    "peer_port",
    "local_host",
    "local_port",
];

/// The settings config can set.
pub const SETTINGS: &[&str] = &[
    "timeout",
    "max_retries",
    "log_user",
    "nocase",
    "continue_timer",
    "log_file",
];

/// Change one of expectb's settings, from this statement to the end of
/// the run, or until another config changes it.
#[derive(Clone, Debug)]
pub struct Config {
    /// The setting and its new value
    setting: Setting,
}

impl Config {
    /// Make a config statement.
    ///
    /// # Arguments
    ///
    /// * `setting` - The setting and its new value
    ///
    /// # Returns
    ///
    /// The statement.
    pub fn new(setting: Setting) -> Config {
        Config { setting }
    }
}

impl fmt::Display for Config {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let flag = |on: &bool| if *on { 1 } else { 0 };
        match &self.setting {
            Setting::Timeout(None) => write!(f, "config timeout = none;"),
            Setting::Timeout(Some(duration)) => {
                write!(f, "config timeout = {};", duration.as_secs_f64())
            }
            Setting::MaxRetries(None) => {
                write!(f, "config max_retries = none;")
            }
            Setting::MaxRetries(Some(n)) => {
                write!(f, "config max_retries = {};", n)
            }
            Setting::LogUser(on) => {
                write!(f, "config log_user = {};", flag(on))
            }
            Setting::Nocase(on) => write!(f, "config nocase = {};", flag(on)),
            Setting::ContinueTimer(on) => {
                write!(f, "config continue_timer = {};", flag(on))
            }
            Setting::LogFile(None) => write!(f, "config log_file = none;"),
            Setting::LogFile(Some(path)) => write!(
                f,
                "config log_file = {};",
                crate::value::quote_text(path)
            ),
        }
    }
}

impl Cmd for Config {
    /// Opening a log file allocates; the other settings are numbers
    fn runs_without_allocating(&self) -> bool {
        !matches!(self.setting, Setting::LogFile(_))
    }

    fn execute(
        &self,
        expectb: &mut Expectb,
    ) -> Result<bool, ExpectbExecutorError> {
        match &self.setting {
            Setting::Timeout(timeout) => {
                expectb.set_timeout(timeout.map(nix::sys::time::TimeSpec::from))
            }
            Setting::MaxRetries(max) => expectb.set_max_retries(*max),
            Setting::LogUser(on) => expectb.set_log_user(*on),
            Setting::Nocase(on) => expectb.set_nocase(*on),
            Setting::ContinueTimer(on) => expectb.set_continue_timer(*on),
            Setting::LogFile(path) => expectb.set_log_file(path.as_deref())?,
        }
        Ok(false)
    }
}

/// Pause.
#[derive(Clone, Debug)]
pub struct Sleep {
    /// How long
    duration: Duration,
}

impl Sleep {
    /// Make a sleep.
    ///
    /// # Arguments
    ///
    /// * `duration` - The seconds to pause
    ///
    /// # Returns
    ///
    /// The command.
    pub fn new(duration: f64) -> Sleep {
        Sleep {
            duration: Duration::from_secs_f64(duration),
        }
    }
}

impl fmt::Display for Sleep {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "sleep {};", Duration::as_secs_f64(&self.duration))
    }
}

impl Cmd for Sleep {
    fn runs_without_allocating(&self) -> bool {
        true
    }

    fn execute(
        &self,
        _expectb: &mut Expectb,
    ) -> Result<bool, ExpectbExecutorError> {
        sleep(self.duration);
        Ok(false)
    }
}

/// A comparison, `a == b` or `a != b`.
#[derive(Clone, Debug)]
pub struct Cond {
    /// The left side
    left: ValueExpr,
    /// True for `!=`
    not: bool,
    /// The right side
    right: ValueExpr,
}

impl Cond {
    /// Make a comparison.
    ///
    /// # Arguments
    ///
    /// * `left`  - The left side
    /// * `not`   - True for `!=`, false for `==`
    /// * `right` - The right side
    ///
    /// # Returns
    ///
    /// The comparison.
    pub fn new(left: ValueExpr, not: bool, right: ValueExpr) -> Cond {
        Cond { left, not, right }
    }

    /// Work out the comparison.
    ///
    /// # Arguments
    ///
    /// * `expectb` - The running script
    ///
    /// # Returns
    ///
    /// True if it holds.
    ///
    /// # Errors
    ///
    /// Returns an error if a side's pieces can't be joined.
    fn holds(&self, expectb: &Expectb) -> Result<bool, ExpectbExecutorError> {
        let equal = match self.left.single_equals(&self.right, expectb) {
            Some(equal) => equal,
            None => self.left.eval(expectb)?.equals(&self.right.eval(expectb)?),
        };
        Ok(equal != self.not)
    }
}

impl fmt::Display for Cond {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let op = if self.not { "!=" } else { "==" };
        write!(f, "{} {} {}", self.left, op, self.right)
    }
}

/// `if`, with any number of `else if`s and an optional `else`.
#[derive(Clone)]
pub struct If {
    /// Each condition and the commands it runs, in order
    branches: Vec<(Cond, Cmds)>,
    /// The commands run if no condition holds, if any
    otherwise: Option<Cmds>,
}

impl If {
    /// Make an if statement.
    ///
    /// # Arguments
    ///
    /// * `branches`  - Each condition and its commands
    /// * `otherwise` - The else commands, if any
    ///
    /// # Returns
    ///
    /// The statement.
    pub fn new(branches: Vec<(Cond, Cmds)>, otherwise: Option<Cmds>) -> If {
        If {
            branches,
            otherwise,
        }
    }
}

impl fmt::Display for If {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, (cond, cmds)) in self.branches.iter().enumerate() {
            if i > 0 {
                write!(f, " else ")?;
            }
            write!(f, "if {} ", cond)?;
            fmt_block(f, cmds)?;
        }
        if let Some(otherwise) = &self.otherwise {
            write!(f, " else ")?;
            fmt_block(f, otherwise)?;
        }
        Ok(())
    }
}

impl Cmd for If {
    /// Conditions that compare single pieces; the blocks answer for
    /// themselves
    fn runs_without_allocating(&self) -> bool {
        self.branches
            .iter()
            .all(|(cond, _)| cond.left.is_single() && cond.right.is_single())
    }

    fn blocks(&self) -> Vec<&Cmds> {
        let mut blocks: Vec<&Cmds> =
            self.branches.iter().map(|(_, cmds)| cmds).collect();
        blocks.extend(self.otherwise.iter());
        blocks
    }

    fn execute(
        &self,
        expectb: &mut Expectb,
    ) -> Result<bool, ExpectbExecutorError> {
        for (cond, cmds) in &self.branches {
            if cond.holds(expectb)? {
                return cmds.execute(expectb);
            }
        }
        match &self.otherwise {
            Some(otherwise) => otherwise.execute(expectb),
            None => Ok(false),
        }
    }

    fn resolve(&mut self, r: &mut Resolver) {
        for (cond, cmds) in &mut self.branches {
            resolve_value(r, &mut cond.left);
            resolve_value(r, &mut cond.right);
            resolve_block(r, cmds);
        }
        if let Some(otherwise) = &mut self.otherwise {
            resolve_block(r, otherwise);
        }
    }

    fn match_sizing(&self) -> MatchSizing {
        let mut sizing = MatchSizing::default();
        for (_, cmds) in &self.branches {
            sizing.combine(&cmds.match_sizing());
        }
        if let Some(otherwise) = &self.otherwise {
            sizing.combine(&otherwise.match_sizing());
        }
        sizing
    }
}

/// An argument written in a call.
#[derive(Clone, Debug)]
pub enum CallArg {
    /// A value
    Value(ValueExpr),
    /// A word, such as `be`
    Word(String),
}

/// A call of a function: its name and arguments.
#[derive(Clone, Debug)]
pub struct CallExpr {
    /// The function's name
    name: String,
    /// The arguments
    args: Vec<CallArg>,
    /// The line of the call
    line: usize,
    /// The function, once resolved
    function: Option<FunctionRef>,
}

impl CallExpr {
    /// Make a call.
    ///
    /// # Arguments
    ///
    /// * `name` - The function's name
    /// * `args` - The arguments
    /// * `line` - The line of the call
    ///
    /// # Returns
    ///
    /// The call.
    pub fn new(name: &str, args: Vec<CallArg>, line: usize) -> CallExpr {
        CallExpr {
            name: name.to_string(),
            args,
            line,
            function: None,
        }
    }

    /// Resolve the call's arguments and find its function.
    ///
    /// # Arguments
    ///
    /// * `r` - The resolver
    ///
    /// # Returns
    ///
    /// The longest result the function gives, if known.
    fn resolve(&mut self, r: &mut Resolver) -> Option<u64> {
        let mut kinds = Vec::new();
        for arg in &mut self.args {
            match arg {
                CallArg::Value(v) => {
                    // received takes a value of any kind, so its names are
                    // looked up without requiring bytes
                    for name in v.names_mut() {
                        r.lookup(name);
                    }
                    kinds.push(ArgKind::Value);
                }
                CallArg::Word(_) => kinds.push(ArgKind::Word),
            }
        }
        let (function, max_len) = r.function(&self.name, self.line, &kinds)?;
        self.function = Some(function);
        max_len
    }

    /// Call the function.
    ///
    /// # Arguments
    ///
    /// * `expectb` - The running script
    ///
    /// # Returns
    ///
    /// The bytes it gives.
    ///
    /// # Errors
    ///
    /// Returns an error if an argument can't be worked out or the
    /// function fails.
    fn call(
        &self,
        expectb: &mut Expectb,
    ) -> Result<Vec<u8>, ExpectbExecutorError> {
        let mut args = Vec::with_capacity(self.args.len());
        for arg in &self.args {
            args.push(match arg {
                CallArg::Value(v) => Arg::Value(v.eval(expectb)?),
                CallArg::Word(w) => Arg::Word(w.clone()),
            });
        }
        let ctx = Context {
            line: self.line,
            received: expectb.last_received().to_vec(),
        };
        let mut out = Vec::new();
        let result = match &self.function {
            Some(FunctionRef::Crc(params)) => {
                crc_body(*params)(&ctx, &args, &mut out)
            }
            Some(FunctionRef::Table(name)) => {
                match expectb.functions_mut().get_mut(name) {
                    Some(f) => (f.body)(&ctx, &args, &mut out),
                    None => Err("it isn't in the table the script runs with"
                        .to_string()),
                }
            }
            None => Err("it wasn't resolved".to_string()),
        };
        result.map_err(|e| {
            ExpectbExecutorError::FunctionFailed(
                self.name.clone(),
                self.line,
                e,
            )
        })?;
        Ok(out)
    }
}

impl fmt::Display for CallExpr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "call {}(", self.name)?;
        for (i, arg) in self.args.iter().enumerate() {
            if i > 0 {
                write!(f, ", ")?;
            }
            match arg {
                CallArg::Value(v) => write!(f, "{}", v)?,
                CallArg::Word(w) => write!(f, "{}", w)?,
            }
        }
        write!(f, ")")
    }
}

/// `call f(...);`, whose result isn't kept.
#[derive(Clone, Debug)]
pub struct Call {
    /// The call
    call: CallExpr,
}

impl Call {
    /// Make the statement.
    ///
    /// # Arguments
    ///
    /// * `call` - The call
    ///
    /// # Returns
    ///
    /// The statement.
    pub fn new(call: CallExpr) -> Call {
        Call { call }
    }
}

impl fmt::Display for Call {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{};", self.call)
    }
}

impl Cmd for Call {
    fn execute(
        &self,
        expectb: &mut Expectb,
    ) -> Result<bool, ExpectbExecutorError> {
        self.call.call(expectb)?;
        Ok(false)
    }

    fn resolve(&mut self, r: &mut Resolver) {
        self.call.resolve(r);
    }
}

/// Declare a CRC, by its parameters, for the rest of its block.
#[derive(Clone, Debug)]
pub struct CrcDecl {
    /// Its name
    name: String,
    /// Its parameters
    params: CrcParams,
    /// The line of the declaration
    line: usize,
}

impl CrcDecl {
    /// Make a declaration.
    ///
    /// # Arguments
    ///
    /// * `name`   - The CRC's name
    /// * `params` - Its parameters
    /// * `line`   - The line of the declaration
    ///
    /// # Returns
    ///
    /// The declaration.
    pub fn new(name: &str, params: CrcParams, line: usize) -> CrcDecl {
        CrcDecl {
            name: name.to_string(),
            params,
            line,
        }
    }
}

impl fmt::Display for CrcDecl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let p = &self.params;
        write!(
            f,
            "crc {} {{ width {}; polynomial 0x{:x}; init 0x{:x}; \
             reflect_data {}; reflect_remainder {}; final_xor 0x{:x}; }}",
            self.name, p.width, p.poly, p.init, p.refin, p.refout, p.xorout
        )
    }
}

impl Cmd for CrcDecl {
    fn runs_without_allocating(&self) -> bool {
        true
    }

    fn execute(
        &self,
        _expectb: &mut Expectb,
    ) -> Result<bool, ExpectbExecutorError> {
        Ok(false)
    }

    fn resolve(&mut self, r: &mut Resolver) {
        r.declare_crc(&self.name, self.line, self.params);
    }
}

/// What an assignment's value comes from.
#[derive(Clone)]
pub enum Source {
    /// A value written in the script
    Value(ValueExpr),
    /// An expect: the bytes it matched, or why it didn't
    Expect(Expect, bool),
    /// A match: the winning try's bytes, or why none won
    Match(Match, bool),
    /// A loop: the value its break gives
    Loop(Loop),
    /// A call: the function's result
    Call(CallExpr),
    /// An environment variable, read when the script was parsed
    Env(String, Vec<u8>),
    /// A line typed at the terminal: true for echo off, as
    /// expect_tty_secret; true for unbounded, a line of any length,
    /// whatever --expect-tty-max says; and the prompt
    Ask(bool, bool, PrintExpr),
    /// A setting
    ConfigGet(String),
    /// A pattern
    Pattern(Pattern),
}

/// `$name = ...;`: bind a name to a value.
#[derive(Clone)]
pub struct Assign {
    /// The name bound
    target: NameRef,
    /// Where its value comes from
    source: Source,
    /// The longest value it can be, once resolved, if that is known
    max_len: Option<u64>,
}

impl Assign {
    /// Make an assignment.
    ///
    /// # Arguments
    ///
    /// * `target` - The name bound
    /// * `source` - Where its value comes from
    ///
    /// # Returns
    ///
    /// The statement.
    pub fn new(target: NameRef, source: Source) -> Assign {
        Assign {
            target,
            source,
            max_len: None,
        }
    }
}

impl fmt::Display for Assign {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let unbounded = |u: &bool| if *u { "unbounded " } else { "" };
        write!(f, "{} = ", self.target)?;
        match &self.source {
            Source::Value(v) => write!(f, "{};", v),
            Source::Expect(e, u) => write!(f, "{}{}", unbounded(u), e),
            Source::Match(m, u) => write!(f, "{}{}", unbounded(u), m),
            Source::Loop(l) => write!(f, "{}", l),
            Source::Call(c) => write!(f, "{};", c),
            Source::Env(name, _) => {
                write!(f, "env {};", crate::value::quote_text(name))
            }
            Source::Ask(secret, unbounded, prompt) => {
                let keyword = match secret {
                    true => "expect_tty_secret",
                    false => "expect_tty",
                };
                if *unbounded {
                    write!(f, "unbounded ")?;
                }
                match prompt.pieces.is_empty() {
                    true => write!(f, "{};", keyword),
                    false => write!(f, "{} {};", keyword, prompt),
                }
            }
            Source::ConfigGet(name) => write!(f, "config {};", name),
            Source::Pattern(p) => write!(f, "pattern {};", p),
        }
    }
}

impl Cmd for Assign {
    /// A value, expect or match stored in the name's own buffer, made
    /// before the run as its longest length is known; an environment
    /// variable; or a setting that is a number
    fn runs_without_allocating(&self) -> bool {
        match &self.source {
            Source::Value(_) => self.max_len.is_some(),
            Source::Expect(e, _) => {
                e.runs_without_allocating() && self.max_len.is_some()
            }
            Source::Match(m, _) => {
                m.runs_without_allocating() && self.max_len.is_some()
            }
            Source::Env(..) => true,
            Source::ConfigGet(name) => matches!(
                name.as_str(),
                "timeout"
                    | "max_retries"
                    | "log_user"
                    | "nocase"
                    | "continue_timer"
                    | "read_size"
                    | "max_match_memory"
                    | "expect_tty_max"
            ),
            _ => false,
        }
    }

    fn blocks(&self) -> Vec<&Cmds> {
        match &self.source {
            Source::Match(m, _) => m.blocks(),
            Source::Loop(l) => l.blocks(),
            _ => Vec::new(),
        }
    }

    fn execute(
        &self,
        expectb: &mut Expectb,
    ) -> Result<bool, ExpectbExecutorError> {
        let slot = self.target.slot;
        let value = match &self.source {
            // These store their value in the name's own buffer
            Source::Value(v) => {
                v.store(expectb, slot)?;
                return Ok(false);
            }
            Source::Expect(e, _) => {
                e.store(expectb, slot)?;
                return Ok(false);
            }
            Source::Match(m, _) => return m.run(expectb, Some(slot)),
            Source::Env(_, bytes) => {
                expectb.store_bytes(slot, BytesKind::Bytes, bytes);
                return Ok(false);
            }
            Source::Loop(l) => {
                l.execute(expectb)?;
                // The loop's break has bound its value
                return Ok(false);
            }
            Source::Call(c) => Value::Bytes(c.call(expectb)?),
            Source::Ask(secret, unbounded, prompt) => {
                let prompt = prompt.eval(expectb)?;
                let max = match unbounded {
                    true => None,
                    false => expectb.expect_tty_max(),
                };
                Value::Bytes(crate::ask::expect_tty(&prompt, *secret, max)?)
            }
            Source::ConfigGet(name) => {
                expectb.setting(name).ok_or_else(|| {
                    ExpectbExecutorError::AtLine(
                        self.target.line,
                        format!("no setting \"{}\"", name),
                    )
                })?
            }
            Source::Pattern(p) => Value::Pattern(p.clone()),
        };
        expectb.set_value(self.target.slot, value);
        Ok(false)
    }

    fn resolve(&mut self, r: &mut Resolver) {
        let line = self.target.line;
        let (ty, max_len) = match &mut self.source {
            Source::Value(v) => (NameType::Value, resolve_value(r, v)),
            Source::Expect(e, unbounded) => {
                e.compiled.pattern.resolve(r);
                let max =
                    check_capture(r, &e.compiled.pattern, *unbounded, line);
                e.options.check(r, max);
                (NameType::Value, max)
            }
            Source::Match(m, unbounded) => {
                m.resolve_match(r, line);
                let max = m.max_len(r);
                if max.is_none() && !*unbounded {
                    r.error(
                        line,
                        "a try of this match has no longest match, so \
                         assigning the match needs unbounded",
                    );
                }
                (NameType::Value, max)
            }
            Source::Loop(l) => {
                // The loop's breaks give the value, so its slot is made
                // first, and the name bound once the loop is resolved
                let slot = r.new_slot(NameType::Value, None);
                l.resolve_loop(r, Some(slot));
                r.bind(&mut self.target, slot);
                return;
            }
            Source::Call(c) => (NameType::Value, c.resolve(r)),
            Source::Env(_, bytes) => {
                (NameType::Value, Some(bytes.len() as u64))
            }
            Source::Ask(_, _, prompt) => {
                resolve_print(r, prompt);
                (NameType::Value, None)
            }
            Source::ConfigGet(name) => {
                if !SETTINGS.contains(&name.as_str())
                    && !READ_ONLY_SETTINGS.contains(&name.as_str())
                {
                    r.error(line, &format!("no setting \"{}\"", name));
                }
                (NameType::Value, None)
            }
            Source::Pattern(p) => {
                p.resolve(r);
                let max = p.max_len(r);
                (NameType::Pattern, max)
            }
        };
        self.max_len = max_len;
        r.bind_new(&mut self.target, ty, max_len);
    }

    fn match_sizing(&self) -> MatchSizing {
        match &self.source {
            Source::Expect(e, _) => e.match_sizing(),
            Source::Match(m, _) => m.match_sizing(),
            Source::Loop(l) => l.match_sizing(),
            _ => MatchSizing::default(),
        }
    }
}

/// What expect_before or expect_after adds to each expect and match:
/// tries, and what to do on a timeout or at the end of the input.
#[derive(Clone)]
pub struct Extra {
    /// The tries
    tries: Vec<Try>,
    /// The commands run on a timeout, if any
    timeout: Option<Cmds>,
    /// The commands run at the end of the input, if any
    eof: Option<Cmds>,
}

impl Extra {
    /// Make what expect_before or expect_after adds.
    ///
    /// # Arguments
    ///
    /// * `tries`   - The tries
    /// * `timeout` - The commands run on a timeout, if any
    /// * `eof`     - The commands run at the end of the input, if any
    ///
    /// # Returns
    ///
    /// What it adds.
    pub fn new(
        tries: Vec<Try>,
        timeout: Option<Cmds>,
        eof: Option<Cmds>,
    ) -> Extra {
        Extra {
            tries,
            timeout,
            eof,
        }
    }

    /// Give the commands for a timeout or the end of the input.
    ///
    /// # Arguments
    ///
    /// * `eof` - True for the end of the input
    ///
    /// # Returns
    ///
    /// The commands, if any.
    fn clause(&self, eof: bool) -> Option<&Cmds> {
        match eof {
            true => self.eof.as_ref(),
            false => self.timeout.as_ref(),
        }
    }
}

/// How matching with every clause went.
/// The clauses of a command that run when no try wins.
#[derive(Clone, Copy, Default)]
struct Ends<'a> {
    /// The commands for when nothing matched, or it was cut short and no
    /// clause below is for that
    otherwise: Option<&'a Cmds>,
    /// The commands for a timeout, or the reads running out
    timeout: Option<&'a Cmds>,
    /// The commands for the end of the input
    eof: Option<&'a Cmds>,
    /// True if a clause calls received(), so what came must be kept
    keep: bool,
}

enum Ran {
    /// A try won, or a clause handled what happened: whether a break left
    /// the block
    Done(bool),
    /// Nothing matched, and no clause handled it: the outcome
    Unhandled(Outcome),
}

/// Match with a command's own tries and what expect_before and
/// expect_after add, unless the command is assigned, and run the winner's
/// commands; or, if nothing matched, the clause that handles it, in
/// expect(1)'s order: expect_before's, then the command's own otherwise,
/// then expect_after's.
///
/// # Arguments
///
/// * `expectb`   - The running script
/// * `own`       - The command's tries
/// * `program`   - Their program, if compiled when parsed
/// * `ends`      - The command's own otherwise, timeout and eof clauses
/// * `target`    - The slot the command's value goes in, if it is
///                 assigned
/// * `options`   - How the command matches
///
/// # Returns
///
/// How it went.
///
/// # Errors
///
/// Returns an error if a read or a command fails, or expect continue.
fn run_clauses(
    expectb: &mut Expectb,
    own: &[Try],
    program: &Option<Program>,
    ends: Ends,
    target: Option<usize>,
    options: &MatchOptions,
) -> Result<Ran, ExpectbExecutorError> {
    let assigned = target.is_some();
    let (before, after) = match assigned {
        true => (None, None),
        false => expectb.extras(),
    };
    // Without expect_before and expect_after, the command's own tries are
    // used as they are, so that nothing is allocated
    let extras = before.is_some() || after.is_some();
    let mut joined: Vec<&Try> = Vec::new();
    if extras {
        if let Some(before) = &before {
            joined.extend(before.tries.iter());
        }
        joined.extend(own.iter());
        if let Some(after) = &after {
            joined.extend(after.tries.iter());
        }
    }
    let try_at = |i: usize| -> &Try {
        match extras {
            true => joined[i],
            false => &own[i],
        }
    };
    let count = if extras { joined.len() } else { own.len() };
    let compiled = match extras {
        false => program,
        true => &None,
    };
    let patterns: Vec<&Pattern> = match compiled {
        Some(_) => Vec::new(),
        None => (0..count).map(|i| &try_at(i).pattern).collect(),
    };
    let program = program_now(expectb, compiled, &patterns)?;
    // What came is kept when it is wanted: for a capture, the command's
    // value, or received() in one of the command's clauses or one of
    // expect_before's or expect_after's
    let capturing = assigned
        || before.is_some()
        || after.is_some()
        || ends.keep
        || (0..count).any(|i| try_at(i).capture.is_some());
    if capturing {
        expectb.start_capture();
    }
    let outcome = expectb.run_matcher(&program, options);
    match capturing {
        true => expectb.end_capture(),
        false => expectb.set_last_received(&[]),
    }
    let outcome = outcome?;
    let kind = match outcome.winner {
        Some(_) => BytesKind::Bytes,
        None => unmatched_kind(expectb, &outcome),
    };
    // The value goes in its name before any clause runs, as what was
    // captured may change once another command matches
    if let Some(slot) = target {
        expectb.store_capture(slot, kind);
    }

    if let Some(horn) = outcome.winner {
        let one_try = try_at(horn);
        if let Some(name) = &one_try.capture {
            expectb.store_capture(name.slot, BytesKind::Bytes);
        }
        let left = one_try.cmds.execute(expectb)?;
        return Ok(Ran::Done(left));
    }

    let eof = kind == BytesKind::Eof;
    let stopped = outcome.cut_short;
    // The command's own timeout or eof clause, for what cut it short
    let own_end = match (stopped, eof) {
        (false, _) => None,
        (true, true) => ends.eof,
        (true, false) => ends.timeout,
    };
    // An assigned match runs otherwise only when nothing matched; a
    // timeout or the end of input is its value, after its own clause for
    // it, if it has one
    if assigned && stopped {
        let left = match own_end {
            Some(cmds) => cmds.execute(expectb)?,
            None => false,
        };
        return Ok(Ran::Done(left));
    }
    // As in expect(1): expect_before's clause, then the command's own
    // timeout or eof, its otherwise, then expect_after's clause
    let handler = before
        .as_deref()
        .filter(|_| stopped)
        .and_then(|b| b.clause(eof))
        .or(own_end)
        .or(ends.otherwise)
        .or_else(|| {
            after
                .as_deref()
                .filter(|_| stopped)
                .and_then(|a| a.clause(eof))
        });
    match handler {
        Some(cmds) => {
            let left = cmds.execute(expectb)?;
            Ok(Ran::Done(left))
        }
        None => Ok(Ran::Unhandled(outcome)),
    }
}

/// expect_before or expect_after: add tries, and what to do on a timeout
/// or at the end of the input, to every expect and match that follows,
/// until another replaces them.
#[derive(Clone)]
pub struct ExpectExtra {
    /// True for expect_after, false for expect_before
    after: bool,
    /// What it adds
    extra: Extra,
}

impl ExpectExtra {
    /// Make the statement.
    ///
    /// # Arguments
    ///
    /// * `after` - True for expect_after, false for expect_before
    /// * `extra` - What it adds
    ///
    /// # Returns
    ///
    /// The statement.
    pub fn new(after: bool, extra: Extra) -> ExpectExtra {
        ExpectExtra { after, extra }
    }
}

impl fmt::Display for ExpectExtra {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let keyword = match self.after {
            true => "expect_after",
            false => "expect_before",
        };
        write!(f, "{} {{", keyword)?;
        for one_try in &self.extra.tries {
            write!(f, " {}", one_try)?;
        }
        if let Some(cmds) = &self.extra.timeout {
            write!(f, " timeout ")?;
            fmt_block(f, cmds)?;
        }
        if let Some(cmds) = &self.extra.eof {
            write!(f, " eof ")?;
            fmt_block(f, cmds)?;
        }
        write!(f, " }}")
    }
}

impl Cmd for ExpectExtra {
    fn execute(
        &self,
        expectb: &mut Expectb,
    ) -> Result<bool, ExpectbExecutorError> {
        let e = &self.extra;
        let extra = match e.tries.is_empty()
            && e.timeout.is_none()
            && e.eof.is_none()
        {
            true => None,
            false => Some(Rc::new(e.clone())),
        };
        expectb.set_extra(self.after, extra);
        Ok(false)
    }

    fn resolve(&mut self, r: &mut Resolver) {
        for one_try in &mut self.extra.tries {
            one_try.resolve_try(r, 0);
        }
        if let Some(cmds) = &mut self.extra.timeout {
            resolve_clause(r, cmds);
        }
        if let Some(cmds) = &mut self.extra.eof {
            resolve_clause(r, cmds);
        }
    }
}

/// expect continue, as expect(1)'s exp_continue: match again, from a
/// clause of an expect or match. The timer starts again, unless config
/// continue_timer is on.
#[derive(Clone, Debug)]
pub struct ExpectContinue {
    /// The line it is on
    line: usize,
}

impl ExpectContinue {
    /// Make the statement.
    ///
    /// # Arguments
    ///
    /// * `line` - The line it is on
    ///
    /// # Returns
    ///
    /// The statement.
    pub fn new(line: usize) -> ExpectContinue {
        ExpectContinue { line }
    }
}

impl fmt::Display for ExpectContinue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "expect continue;")
    }
}

impl Cmd for ExpectContinue {
    fn runs_without_allocating(&self) -> bool {
        true
    }

    fn execute(
        &self,
        expectb: &mut Expectb,
    ) -> Result<bool, ExpectbExecutorError> {
        Err(ExpectbExecutorError::Continue(expectb.keeps_timer()))
    }

    fn resolve(&mut self, r: &mut Resolver) {
        if !r.in_clause() {
            r.error(
                self.line,
                "expect continue is only allowed in the commands of a try, an \
                 otherwise, or a clause of expect_before or expect_after",
            );
        }
    }
}

/// `memory;`: report the memory allocated so far, on standard error,
/// without allocating any.
#[derive(Clone, Debug)]
pub struct Memory {
    /// The line it is on
    line: usize,
}

impl Memory {
    /// Make the statement.
    ///
    /// # Arguments
    ///
    /// * `line` - The line it is on
    ///
    /// # Returns
    ///
    /// The statement.
    pub fn new(line: usize) -> Memory {
        Memory { line }
    }
}

impl fmt::Display for Memory {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "memory;")
    }
}

impl Cmd for Memory {
    fn runs_without_allocating(&self) -> bool {
        true
    }

    fn execute(
        &self,
        expectb: &mut Expectb,
    ) -> Result<bool, ExpectbExecutorError> {
        // Standard error isn't buffered, so writing to it allocates
        // nothing
        let mut err = stderr();
        write!(err, "expectb: memory at line {}: ", self.line)?;
        expectb.write_memory_report(&mut err, "since")?;
        writeln!(err)?;
        Ok(false)
    }
}
