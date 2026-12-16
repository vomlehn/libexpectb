//! The commands of a script, as the parser builds them: each can be
//! displayed in script syntax, resolved once the script is parsed, so
//! that its names are bound to slots and its calls checked, and executed.

use crate::expr::{BinOp, NumKind, Type};
use crate::functions::{crc_call, Arg, ArgKind, Context, CrcParams, MAX_ARGS};
use crate::matcher::{MatchSizing, Outcome};
use crate::nfa::Program;
use crate::pattern::Pattern;
use crate::resolve::{
    self, BindHow, FunctionRef, Resolver, RunRoom, Size, XtceDecl,
};
use crate::send::SendExpr;
use crate::value::{
    ConstError, NameRef, NameType, Piece, PrintExpr, PrintPiece, Ty, Value,
    ValueExpr,
};
use crate::xtce::{XtceRef, XtceType, XtceValue};
use crate::{BytesKind, Expectb, ExpectbExecutorError, Keep, Pace};
use std::fmt;
use std::io::{stderr, Write};
use std::sync::Arc;
use std::thread::sleep;
use std::time::Duration;

/// A block of commands, executed in order.
pub struct Cmds {
    /// The commands
    cmds: Vec<Arc<Box<dyn Cmd>>>,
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
    slot_sizes: Vec<Option<Size>>,
    /// The most elements of an array each slot can hold, set with
    /// slot_sizes
    slot_elems: Vec<usize>,
    /// The most bytes a command joins in the scratch buffer, set with
    /// slot_sizes
    scratch_size: Size,
    /// The limit on the matcher's memory the script was compiled with,
    /// for config to give
    match_limit: Option<u64>,
    /// What the run needs besides the names' buffers, set with
    /// slot_sizes
    run_room: RunRoom,
    /// Where each procedure the script declares is among its commands,
    /// by the procedure's index, set on the script's outermost block
    procs: Vec<usize>,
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
            slot_elems: Vec::new(),
            scratch_size: Size::default(),
            match_limit: None,
            run_room: RunRoom::default(),
            procs: Vec::new(),
        }
    }

    /// Give a procedure the script declares.
    ///
    /// # Arguments
    ///
    /// * `index` - Its index
    ///
    /// # Returns
    ///
    /// Its declaration, or None if there is none of that index.
    pub(crate) fn procedure(
        &self,
        index: usize,
    ) -> Option<&crate::procs::FnDecl> {
        let at = *self.procs.get(index)?;
        self.cmds.get(at)?.procedure()
    }

    /// Add the commands of another block to the end, with their lines.
    ///
    /// # Arguments
    ///
    /// * `other` - The block
    pub fn append(&mut self, other: Cmds) {
        self.cmds.extend(other.cmds);
        self.places.extend(other.places);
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
        self.cmds.push(Arc::new(cmd));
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

    /// Give the line of the first command, here or in the blocks inside,
    /// that would allocate memory while the script runs, as allocating()
    /// lists them.
    ///
    /// # Returns
    ///
    /// The line, or None if none would.
    pub fn first_allocating_line(&self) -> Option<usize> {
        for (cmd, (line, _)) in self.cmds.iter().zip(&self.places) {
            if !cmd.runs_without_allocating() {
                return Some(*line);
            }
            for block in cmd.blocks() {
                if let Some(line) = block.first_allocating_line() {
                    return Some(line);
                }
            }
        }
        None
    }

    /// Find every match_max these commands, and those inside them, set.
    ///
    /// # Arguments
    ///
    /// * `out` - Where each is added, None for none
    pub fn match_max_settings(&self, out: &mut Vec<Option<usize>>) {
        for cmd in &self.cmds {
            out.extend(cmd.match_max_setting());
            for block in cmd.blocks() {
                block.match_max_settings(out);
            }
        }
    }

    /// Give the match_max memory is sized for: the largest of the one a
    /// run starts with and every one a config match_max in the script
    /// sets, or None if any of them is none.
    ///
    /// # Arguments
    ///
    /// * `start` - The match_max a run starts with, None for no limit
    ///
    /// # Returns
    ///
    /// The bytes, or None for no limit.
    pub fn most_match_max(&self, start: Option<usize>) -> Option<usize> {
        let mut sets = Vec::new();
        self.match_max_settings(&mut sets);
        sets.into_iter()
            .try_fold(start?, |most, set| set.map(|n| most.max(n)))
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
            let left = cmd.execute(expectb).map_err(|e| e.at_line(*line))?;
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
    pub fn as_slice(&self) -> &[Arc<Box<dyn Cmd>>] {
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
    pub fn slot_sizes(&self) -> &[Option<Size>] {
        &self.slot_sizes
    }

    /// Give the most elements of an array each slot can hold.
    ///
    /// # Returns
    ///
    /// The counts, by slot.
    pub fn slot_elems(&self) -> &[usize] {
        &self.slot_elems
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
    pub fn scratch_size(&self) -> Size {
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
            Arc::get_mut(cmd)
                .expect("internal error: a command is shared while parsing")
                .resolve(r);
        }
    }

    /// Resolve a script: its names and calls, in a block of its own, and
    /// record the slots they need. The variables are bound first, in a
    /// block around the script's; they are read-only, so the script may
    /// neither change one nor bind its name again.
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
        // A script may be resolved more than once, until its sizes settle
        self.initial.clear();
        for (name, value) in variables {
            let mut value = value.clone();
            let mut insts = None;
            let (ty, max_len) = match &mut value {
                Value::Pattern(p) => {
                    // It can use the variables given before it
                    let p = Arc::make_mut(p);
                    p.resolve(r);
                    insts = pattern_insts(r, p);
                    (NameType::Pattern, p.max_len(r))
                }
                Value::Number(_) | Value::NoneValue => (NameType::Value, None),
                // A typed number, or array, is as long as its bytes
                Value::Num(n) => (
                    NameType::Value,
                    Some(Size::bytes(match n.kind {
                        crate::expr::NumKind::Typed(t) => t.prim.size() as u64,
                        _ => 0,
                    })),
                ),
                Value::Array(a) => (
                    NameType::Value,
                    Some(Size::bytes(
                        (a.elem.prim.size() * a.data.len()) as u64,
                    )),
                ),
                other => (
                    NameType::Value,
                    other.received().map(|b| Size::bytes(b.len() as u64)),
                ),
            };
            let mut name = NameRef::new(name, 0);
            r.bind_new(&mut name, ty, max_len, BindHow::Given);
            // What the parser knows of its type, to check its uses
            let vty = match &value {
                Value::Num(n) => Ty::Num(n.kind),
                Value::Array(a) => Ty::Array(
                    Some(crate::expr::NumKind::Typed(a.elem)),
                    a.data.len(),
                ),
                v if v.received().is_some() => Ty::Bytes,
                _ => Ty::Unknown,
            };
            r.set_slot_type(name.slot, vty);
            // A typed value a program gives declares the name's type, so
            // that what the script assigns to it later is given that type
            let declared = match &value {
                Value::Num(n) => match n.kind {
                    crate::expr::NumKind::Typed(t) => Some(Type::Num(t)),
                    _ => None,
                },
                Value::Array(a) => Some(Type::Array(a.elem, a.data.len())),
                _ => None,
            };
            r.set_declared(name.slot, declared);
            if ty == NameType::Pattern {
                r.set_slot_insts(name.slot, insts);
            }
            self.initial.push((name.slot, value));
        }
        r.push();
        // Every procedure is declared first, so that it can be called
        // before its declaration
        self.procs.clear();
        for (at, cmd) in self.cmds.iter_mut().enumerate() {
            let cmd = Arc::get_mut(cmd)
                .expect("internal error: a command is shared while parsing");
            if let Some(decl) = cmd.procedure_mut() {
                decl.declare(r);
                self.procs.push(at);
            }
        }
        self.resolve(r);
        r.check_procs();
        for &at in &self.procs {
            let cmd = Arc::get_mut(&mut self.cmds[at])
                .expect("internal error: a command is shared while parsing");
            if let Some(decl) = cmd.procedure_mut() {
                decl.settle(r);
            }
        }
        r.pop();
        self.slots = r.slot_count();
        self.controls = r.controls().to_vec();
        self.slot_sizes = r.slot_sizes();
        self.slot_elems = r.slot_elems();
        self.scratch_size = r.scratch_size();
        self.run_room = r.run_room();
    }

    /// Find what would keep a run from keeping to
    /// --mem-alloc=parsing-only: each command, with its line, that would
    /// allocate while the script runs, what makes the script as a whole
    /// allocate, and what relies on a default limit that has none.
    ///
    /// # Arguments
    ///
    /// * `match_max`      - The default most an expect or match keeps, or
    ///                      None for no limit
    /// * `expect_tty_max` - The default longest line expect_tty takes, or
    ///                      None for no limit
    ///
    /// # Returns
    ///
    /// What would allocate, each said in words; nothing if all is well.
    pub fn parsing_only_problems(
        &self,
        match_max: Option<usize>,
        expect_tty_max: Option<usize>,
    ) -> Vec<String> {
        let mut wrong = Vec::new();
        self.allocating(&mut wrong);
        let room = &self.run_room;
        let match_max = self.most_match_max(match_max);
        wrong.extend(room.notes.iter().cloned());
        if let (Some(line), None) = (room.uses_match_max, match_max) {
            wrong.push(format!(
                "the expect or match at line {} keeps up to the default max \
                 of what came, which has no limit",
                line
            ));
        }
        if let (Some(line), None) = (room.uses_tty_max, expect_tty_max) {
            wrong.push(format!(
                "the expect_tty at line {} takes a line up to the default \
                 longest, which has no limit",
                line
            ));
        }
        wrong
    }

    /// Give the line of the first of parsing_only_problems(), in the
    /// order it lists them, that is at a line.
    ///
    /// # Arguments
    ///
    /// * `match_max`      - As for parsing_only_problems()
    /// * `expect_tty_max` - As for parsing_only_problems()
    ///
    /// # Returns
    ///
    /// The line, or None if no problem is at one.
    pub fn first_problem_line(
        &self,
        match_max: Option<usize>,
        expect_tty_max: Option<usize>,
    ) -> Option<usize> {
        let room = &self.run_room;
        let unlimited = |uses: Option<usize>, max: Option<usize>| match max {
            None => uses,
            Some(_) => None,
        };
        self.first_allocating_line()
            .or(room.note_line)
            .or(unlimited(
                room.uses_match_max,
                self.most_match_max(match_max),
            ))
            .or(unlimited(room.uses_tty_max, expect_tty_max))
    }

    /// Give what the run needs besides the names' buffers.
    ///
    /// # Returns
    ///
    /// The room.
    pub fn run_room(&self) -> &RunRoom {
        &self.run_room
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
        // fn name(...) is a procedure, named
        Some("fn") => match words.next().and_then(|w| w.split('(').next()) {
            Some(name) => format!("procedure {}", name),
            None => "procedure".to_string(),
        },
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
            slot_elems: self.slot_elems.clone(),
            scratch_size: self.scratch_size,
            match_limit: self.match_limit,
            run_room: self.run_room.clone(),
            procs: self.procs.clone(),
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

/// A command of a script. A compiled script is shared between the threads
/// that run it, so a command is Send and Sync.
pub trait Cmd: std::fmt::Display + std::marker::Send + Sync {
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

    /// Give the match_max the command sets, if it is a config match_max,
    /// so that memory can be sized for the largest.
    ///
    /// # Returns
    ///
    /// The setting, Some(None) for none; None, the default, for a command
    /// that doesn't set it.
    fn match_max_setting(&self) -> Option<Option<usize>> {
        None
    }

    /// Give the procedure the command declares, if it is a fn.
    ///
    /// # Returns
    ///
    /// The declaration; None, the default, for any other command.
    fn procedure(&self) -> Option<&crate::procs::FnDecl> {
        None
    }

    /// Give the procedure the command declares, if it is a fn, to resolve.
    ///
    /// # Returns
    ///
    /// The declaration; None, the default, for any other command.
    fn procedure_mut(&mut self) -> Option<&mut crate::procs::FnDecl> {
        None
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

/// Resolve the names of what a print statement or a prompt prints.
///
/// # Arguments
///
/// * `r`     - The resolver
/// * `print` - What it prints
fn resolve_print(r: &mut Resolver, print: &mut PrintExpr) {
    print.resolve(r);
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
    /// True once resolved if the value has a longest length
    bounded: bool,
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
            bounded: false,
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
            bounded: false,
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
    /// No value, or one with a longest length, stored in the loop's
    /// buffer
    fn runs_without_allocating(&self) -> bool {
        self.value.is_none() || self.bounded
    }

    fn execute(
        &self,
        expectb: &mut Expectb,
    ) -> Result<bool, ExpectbExecutorError> {
        if let (Some(value), Some(slot)) = (&self.value, self.target) {
            value.run_calls(expectb)?;
            value.store(expectb, slot, None)?;
        }
        Ok(true)
    }

    fn resolve(&mut self, r: &mut Resolver) {
        let mut max_len = None;
        let mut vty = Ty::Unknown;
        if let Some(value) = &mut self.value {
            let info = value.resolve(r);
            max_len = info.len;
            vty = stored_type(info.ty, None);
            self.bounded = max_len.is_some();
        }
        if let (Some(Some(slot)), Some(_)) = (r.innermost_loop(), &self.value) {
            let first = r.slot(slot).max_len == Some(Size::default())
                && r.slot(slot).vty == Ty::Unknown;
            r.widen_slot(slot, max_len);
            r.widen_slot_type(slot, vty, first);
        }
        match (r.innermost_loop(), &self.value) {
            // Outside a loop, break ends the script, but not from inside a
            // procedure, which return leaves
            (None, None) if r.in_proc().is_some() => r.error(
                self.line,
                "break isn't in a loop in the procedure; return leaves a \
                 procedure",
            ),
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

/// Give the most instructions a pattern compiles into once the names it
/// uses are filled in.
///
/// # Arguments
///
/// * `r`       - The resolver
/// * `pattern` - The pattern
///
/// # Returns
///
/// The instructions, or None if a name's value has no limit.
fn pattern_insts(r: &Resolver, pattern: &Pattern) -> Option<Size> {
    crate::nfa::size_bound(pattern, &|name| r.name_insts(name))
}

/// Give the most instructions horns compile into, with their names
/// filled in.
///
/// # Arguments
///
/// * `r`        - The resolver
/// * `patterns` - The horns' patterns
///
/// # Returns
///
/// The instructions, or None if a name's value has no limit.
fn horns_insts<'p>(
    r: &Resolver,
    mut patterns: impl Iterator<Item = &'p Pattern>,
) -> Option<Size> {
    patterns.try_fold(Size::default(), |total, p| {
        Some(total.plus(pattern_insts(r, p)?).plus(Size::bytes(1)))
    })
}

/// Match with a program: the one compiled when the script was parsed, or
/// one compiled now, with names filled in, in the room made for it before
/// the run.
///
/// # Arguments
///
/// * `expectb` - The running script
/// * `program` - The program compiled when parsed, if there is one
/// * `count`   - The number of horns
/// * `horn`    - Gives each horn's pattern, by index
/// * `options` - How the command matches
/// * `keep`    - What it keeps
///
/// # Returns
///
/// The outcome.
///
/// # Errors
///
/// Returns an error if a name holds a value that can't be matched, or a
/// read fails.
fn match_with<'p>(
    expectb: &mut Expectb,
    program: &Option<Program>,
    count: usize,
    horn: impl Fn(usize) -> &'p Pattern,
    options: &MatchOptions,
    keep: Keep,
) -> Result<Outcome, ExpectbExecutorError> {
    if let Some(program) = program {
        return expectb.run_matcher(program, options, keep);
    }
    let mut compiled = expectb.take_program();
    let result = compiled
        .compile_into(count, horn, expectb.values())
        .and_then(|_| {
            expectb.make_room(&compiled);
            expectb.run_matcher(&compiled, options, keep)
        });
    expectb.put_program(compiled);
    result
}

/// The horns a command matches with: expect_before's, its own, then
/// expect_after's, without copying them.
struct Horns<'a> {
    /// expect_before's tries
    before: &'a [Try],
    /// The command's own tries
    own: &'a [Try],
    /// expect_after's tries
    after: &'a [Try],
}

impl<'a> Horns<'a> {
    /// Give the number of horns.
    ///
    /// # Returns
    ///
    /// The number.
    fn len(&self) -> usize {
        self.before.len() + self.own.len() + self.after.len()
    }

    /// Give a horn.
    ///
    /// # Arguments
    ///
    /// * `i` - Its index
    ///
    /// # Returns
    ///
    /// The try.
    fn at(&self, i: usize) -> &'a Try {
        let own = self.before.len();
        let after = own + self.own.len();
        match i {
            i if i < own => &self.before[i],
            i if i < after => &self.own[i - own],
            i => &self.after[i - after],
        }
    }
}

/// Give the kind of value an expect or match that nothing matched has:
/// nomatch, timeout, eof or overrun.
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
    match outcome.cut_short {
        false => BytesKind::NoMatch,
        true => expectb.last_cut(),
    }
}

/// The most an expect or match keeps of what came, for its value and its
/// captures, as expect(1)'s match_max.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Limit {
    /// The default, given when the script is run, which applies to a
    /// pattern with no longest match
    #[default]
    Default,
    /// At most this many bytes, the newest
    Bytes(u64),
    /// Everything
    Unbounded,
}

impl Limit {
    /// Work out what a command keeps of what came, as the resolver sees
    /// it.
    ///
    /// # Arguments
    ///
    /// * `max_len` - The longest match of its pattern, or None if there
    ///               is no limit
    ///
    /// # Returns
    ///
    /// The most it keeps, or None if there is no limit, and whether it
    /// may drop the oldest bytes to keep to it.
    fn keep(&self, max_len: Option<Size>) -> (Option<Size>, bool) {
        match (self, max_len) {
            (Limit::Bytes(n), Some(len)) => {
                let fits = len.is_fixed() && len.fixed <= *n;
                (Some(len.at_most(*n)), !fits)
            }
            (Limit::Bytes(n), None) => (Some(Size::bytes(*n)), true),
            (_, Some(len)) => (Some(len), false),
            (Limit::Default, None) => (Some(Size::match_max()), true),
            (Limit::Unbounded, None) => (None, false),
        }
    }

    /// Work out what a command keeps of what came when nothing matched,
    /// as the resolver sees it: as much as could have come, for a pattern
    /// anchored with `^` that has a longest match, or else the limit, as
    /// a pattern is searched for and anything may come before it.
    ///
    /// # Arguments
    ///
    /// * `max_len`  - The longest match of its pattern, if known
    /// * `anchored` - True if every horn is anchored with `^`
    ///
    /// # Returns
    ///
    /// The most it keeps, or None if there is no limit.
    fn came(&self, max_len: Option<Size>, anchored: bool) -> Option<Size> {
        match (anchored, max_len, self) {
            (true, Some(len), _) => Some(len),
            (_, _, Limit::Default) => Some(Size::match_max()),
            (_, _, Limit::Bytes(n)) => Some(Size::bytes(*n)),
            (_, _, Limit::Unbounded) => None,
        }
    }

    /// Work out the sizes a command needs for what it keeps: its value,
    /// the most of a match or of what came, and the window it keeps what
    /// comes in, which must hold the longest match or what came.
    ///
    /// # Arguments
    ///
    /// * `max_len`  - The longest match of its pattern, if known
    /// * `anchored` - True if every horn is anchored with `^`
    ///
    /// # Returns
    ///
    /// The most its value can be, and the window, each None if there is
    /// no limit.
    fn sizes(
        &self,
        max_len: Option<Size>,
        anchored: bool,
    ) -> (Option<Size>, Option<Size>) {
        let (matched, _) = self.keep(max_len);
        let came = self.came(max_len, anchored);
        let value = resolve::most(matched, came);
        let window = resolve::most(max_len.or(matched), came);
        (value, window)
    }

    /// Give the most bytes kept while the script runs.
    ///
    /// # Arguments
    ///
    /// * `default` - The default, or None for no limit
    ///
    /// # Returns
    ///
    /// The number, or None for no limit.
    fn bytes(&self, default: Option<usize>) -> Option<usize> {
        match self {
            Limit::Default => default,
            Limit::Bytes(n) => Some(*n as usize),
            Limit::Unbounded => None,
        }
    }
}

impl fmt::Display for Limit {
    /// Write the limit as in a script, followed by a space, or nothing for
    /// the default.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Limit::Default => Ok(()),
            Limit::Bytes(n) => write!(f, "max {} ", n),
            Limit::Unbounded => write!(f, "max unbounded "),
        }
    }
}

/// One option of an expect or match, as the parser reads it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MatchOpt {
    /// within and its seconds
    Within(Duration),
    /// peek
    Peek,
    /// max and the limit
    Max(Limit),
    /// anycase
    Anycase,
}

/// How an expect or match matches, as expect(1)'s -timeout and
/// -notransfer say: written `within seconds`, `peek` and `max n` after the
/// command's keyword.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MatchOptions {
    /// The timeout for this command alone, in place of config timeout
    pub within: Option<Duration>,
    /// True to leave what matched unconsumed, so the next command sees it
    pub peek: bool,
    /// The most it keeps of what came
    pub max: Limit,
    /// True for letters to match in either case, for this command alone,
    /// as config anycase does for every command
    pub anycase: bool,
    /// The line of the command, for errors
    pub line: usize,
}

impl MatchOptions {
    /// Check, once names are resolved, that what peek gives back is
    /// bounded, as it must all be kept, unless the command has max
    /// unbounded.
    ///
    /// # Arguments
    ///
    /// * `r`       - The resolver
    /// * `max_len` - The longest the command's match can be, if known
    fn check(&self, r: &mut Resolver, max_len: Option<Size>) {
        if self.peek && max_len.is_none() && self.max != Limit::Unbounded {
            r.error(
                self.line,
                "this pattern has no longest match, so peek, which gives \
                 back all it matched, needs max unbounded, or bound the \
                 pattern, as with .{0,200}? in place of .*?",
            );
        }
    }

    /// Work out what the command keeps while the script runs: the window
    /// it keeps what comes in, the most of a match it stores, and the
    /// most of what came when nothing matched.
    ///
    /// # Arguments
    ///
    /// * `expectb`  - The running script
    /// * `max_len`  - The longest match of its horns, if known
    /// * `anchored` - True if every horn is anchored with `^`
    ///
    /// # Returns
    ///
    /// What it keeps.
    fn keep(
        &self,
        expectb: &Expectb,
        max_len: Option<Size>,
        anchored: bool,
    ) -> Keep {
        let limit = self.max.bytes(expectb.match_max());
        let len = max_len.and_then(|size| expectb.size_bytes(size));
        let matched = match (self.peek, self.max, len) {
            // What peek gives back must all be kept
            (true, _, _) => None,
            (_, Limit::Bytes(n), _) => Some(n as usize),
            (_, _, Some(_)) => None,
            (_, _, None) => limit,
        };
        let bounded_anchored = anchored && len.is_some();
        let came = match bounded_anchored {
            true => None,
            false => limit,
        };
        let match_need = len.or(matched);
        let came_need = match bounded_anchored {
            true => len,
            false => came,
        };
        // The window also holds the bytes read after a match, until they
        // are given back, at most a read
        let window = match (match_need, came_need) {
            (Some(a), Some(b)) => Some(a.max(b) + expectb.window_slack()),
            _ => None,
        };
        // More may come than a pattern anchored with ^ can match only up
        // to a max the command gives
        let overrun = match (self.max, bounded_anchored) {
            (Limit::Bytes(n), _) => Some(n as usize),
            (_, true) => None,
            (_, false) => limit,
        };
        Keep {
            window,
            matched,
            came,
            overrun,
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
        if self.anycase {
            write!(f, "anycase ")?;
        }
        write!(f, "{}", self.max)
    }
}

/// A clause of a match, expect_before or expect_after for when no try
/// wins, timeout, eof or otherwise: its commands, and the name, if any,
/// the command's value is bound to for them, what came with the kind
/// timeout, eof or nomatch.
#[derive(Clone)]
pub struct Clause {
    /// The name, if any
    name: Option<NameRef>,
    /// The commands
    cmds: Cmds,
    /// True if the name keeps at most the default max, as a clause of
    /// expect_before or expect_after does, since it runs in whichever
    /// command it is added to
    to_default: bool,
}

impl Clause {
    /// Make a clause.
    ///
    /// # Arguments
    ///
    /// * `name` - The name the value is bound to, if any
    /// * `cmds` - The commands
    ///
    /// # Returns
    ///
    /// The clause.
    pub fn new(name: Option<NameRef>, cmds: Cmds) -> Clause {
        Clause {
            name,
            cmds,
            to_default: false,
        }
    }

    /// Resolve the clause: its name and commands in a block of their own,
    /// where expect continue may be used.
    ///
    /// # Arguments
    ///
    /// * `r`    - The resolver
    /// * `keep` - The most the command keeps of what came, for the name
    fn resolve(&mut self, r: &mut Resolver, keep: Option<Size>) {
        r.push();
        if let Some(name) = &mut self.name {
            r.bind_new(name, NameType::Value, keep, BindHow::Untyped);
        }
        r.enter_clause();
        self.cmds.resolve(r);
        r.leave_clause();
        r.pop();
    }

    /// Run the clause, binding its name, if any, to what came.
    ///
    /// # Arguments
    ///
    /// * `expectb` - The running script
    /// * `kind`    - The kind of value: timeout, eof, overrun or nomatch
    ///
    /// # Returns
    ///
    /// True if a break left the block.
    ///
    /// # Errors
    ///
    /// Returns the error of a command that fails.
    fn execute(
        &self,
        expectb: &mut Expectb,
        kind: BytesKind,
    ) -> Result<bool, ExpectbExecutorError> {
        if let Some(name) = &self.name {
            let most = match self.to_default {
                true => expectb.match_max(),
                false => None,
            };
            expectb.store_capture_at_most(name.slot, kind, most);
        }
        self.cmds.execute(expectb)
    }
}

impl fmt::Display for Clause {
    /// Write the clause just after its keyword: the name, if any, in
    /// parentheses, as `timeout($t) { ... }`, then a space and the block.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(name) = &self.name {
            write!(f, "({})", name)?;
        }
        write!(f, " ")?;
        fmt_block(f, &self.cmds)
    }
}

/// Wait for input matching a pattern and consume it.
#[derive(Clone)]
pub struct Expect {
    /// The pattern and its program
    compiled: Compiled,
    /// How it matches
    options: MatchOptions,
    /// The pattern as a try, for matching with what expect_before and
    /// expect_after add, made once so that matching copies nothing
    own: Vec<Try>,
    /// The most instructions the pattern compiles into, once resolved, if
    /// that is known
    insts: Option<Size>,
    /// The longest match, once resolved, if that is known
    max_len: Option<Size>,
    /// True if the pattern is anchored with `^`, once resolved
    anchored: bool,
    /// The window it keeps what comes in, when it keeps it, once
    /// resolved, if that is known
    window: Option<Size>,
    /// True if it keeps what came, for its value or peek
    kept: bool,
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
            own: vec![Try::new(pattern.clone(), Cmds::new())],
            compiled: Compiled::new(pattern),
            options: MatchOptions::default(),
            insts: None,
            max_len: None,
            anchored: false,
            window: None,
            kept: false,
        }
    }

    /// Work out what the command keeps while the script runs.
    ///
    /// # Arguments
    ///
    /// * `expectb` - The running script
    ///
    /// # Returns
    ///
    /// What it keeps.
    fn keep(&self, expectb: &Expectb) -> Keep {
        self.options.keep(expectb, self.max_len, self.anchored)
    }

    /// Resolve the pattern's names and record what matching it needs.
    ///
    /// # Arguments
    ///
    /// * `r`        - The resolver
    /// * `assigned` - True if its value is assigned to a name, so that it
    ///                keeps what came
    ///
    /// # Returns
    ///
    /// The most it keeps of what came, if known.
    fn resolve_expect(
        &mut self,
        r: &mut Resolver,
        assigned: bool,
    ) -> Option<Size> {
        let line = self.options.line;
        self.compiled.pattern.resolve(r);
        self.compiled.pattern.check_varying(r);
        self.own[0].pattern = self.compiled.pattern.clone();
        self.insts = horns_insts(r, std::iter::once(&self.compiled.pattern));
        r.note_program(self.insts, 1, self.compiled.program.is_none(), line);
        let max_len = self.compiled.pattern.max_len(r);
        self.max_len = max_len;
        self.options.check(r, max_len);
        if let (true, Some(max)) = (self.options.peek, max_len) {
            r.note_peek(max, line);
        }
        self.anchored = self.compiled.pattern.anchored();
        let (value, window) = self.options.max.sizes(max_len, self.anchored);
        self.window = window;
        self.kept = assigned || self.options.peek;
        r.note_capture(window, true, line, assigned);
        value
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

    /// Give the XTCE container the expect's pattern is, if it is just one.
    ///
    /// # Returns
    ///
    /// The container's handle, or None.
    fn container(&self) -> Option<crate::xtce::XtceId> {
        self.compiled.pattern.container()
    }

    /// Give the expect a pattern if it has none, as an assignment of an
    /// XTCE container's type gives it that container.
    ///
    /// # Arguments
    ///
    /// * `pattern` - The pattern
    ///
    /// # Returns
    ///
    /// The expect, with its own pattern if it has one, and otherwise this.
    fn or_pattern(self, pattern: Pattern) -> Expect {
        match self.compiled.pattern.is_empty() {
            true => Expect::new(pattern).with_options(self.options),
            false => self,
        }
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
        let keep = self.keep(expectb);
        expectb.start_capture(keep);
        let outcome = match_with(
            expectb,
            &self.compiled.program,
            1,
            |_| &self.compiled.pattern,
            &self.options,
            keep,
        );
        expectb.end_capture();
        let outcome = outcome?;
        let kind = match outcome.winner {
            Some(_) => match settle(
                expectb,
                &self.compiled.pattern,
                self.options.line,
                self.options.peek,
            )? {
                Settled::Kept => BytesKind::Bytes,
                Settled::Lost => BytesKind::NoMatch,
                Settled::Cut => expectb.last_cut(),
            },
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
    /// A pattern whose program has a known size, compiled when parsed or
    /// in room made before the run; peek of a match with a longest length
    fn runs_without_allocating(&self) -> bool {
        self.insts.is_some()
            && (!self.kept || self.window.is_some())
            && (!self.options.peek || self.max_len.is_some())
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
            loop {
                match run_clauses(
                    expectb,
                    &self.own,
                    &None,
                    Ends::default(),
                    None,
                    &self.options,
                    (self.max_len, self.anchored),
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

        let keep = self.keep(expectb);
        // What an XTCE container matches is kept, to check it decodes
        let container = self.compiled.pattern.container().is_some();
        if container {
            expectb.start_capture(keep);
        }
        let outcome = match_with(
            expectb,
            &self.compiled.program,
            1,
            |_| &self.compiled.pattern,
            &self.options,
            keep,
        );
        if container {
            expectb.end_capture();
        }
        let outcome = outcome?;
        if outcome.winner.is_none() {
            return Err(self.failure(expectb, &outcome));
        }
        match settle(
            expectb,
            &self.compiled.pattern,
            self.options.line,
            self.options.peek,
        )? {
            Settled::Kept => Ok(false),
            Settled::Lost => Err(self.failure(expectb, &outcome)),
            Settled::Cut => Err(self.failure(
                expectb,
                &Outcome {
                    winner: None,
                    cut_short: true,
                },
            )),
        }
    }

    fn resolve(&mut self, r: &mut Resolver) {
        self.resolve_expect(r, false);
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
    /// The error: a mismatch, an overrun, or a timeout or the end of the
    /// input.
    fn failure(
        &self,
        expectb: &Expectb,
        outcome: &Outcome,
    ) -> ExpectbExecutorError {
        match (outcome.cut_short, expectb.last_cut()) {
            (false, _) => ExpectbExecutorError::ExpectMismatch(
                format!("{:#}", self.compiled.pattern),
                expectb.looked_at(),
            ),
            (true, BytesKind::Overrun) => ExpectbExecutorError::ExpectOverrun(
                format!("{:#}", self.compiled.pattern),
                expectb.last_most(),
                expectb.looked_at(),
            ),
            (true, _) => ExpectbExecutorError::ExpectTimeout(
                format!("{:#}", self.compiled.pattern),
                expectb.looked_at(),
            ),
        }
    }
}

/// Give the commands to run when the script ends, however it ends, as
/// expect(1)'s exit -onexit does: running it records them, in place of
/// any an earlier one recorded.
#[derive(Clone)]
pub struct OnExit {
    /// The commands
    cmds: Arc<Cmds>,
}

impl OnExit {
    /// Make an on_exit.
    ///
    /// # Arguments
    ///
    /// * `cmds` - The commands to run when the script ends
    ///
    /// # Returns
    ///
    /// The command.
    pub fn new(cmds: Cmds) -> OnExit {
        OnExit {
            cmds: Arc::new(cmds),
        }
    }
}

impl fmt::Display for OnExit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "on_exit ")?;
        fmt_block(f, &self.cmds)
    }
}

impl Cmd for OnExit {
    /// The commands are shared, not copied; they answer for themselves
    fn runs_without_allocating(&self) -> bool {
        true
    }

    fn blocks(&self) -> Vec<&Cmds> {
        vec![&self.cmds]
    }

    fn execute(
        &self,
        expectb: &mut Expectb,
    ) -> Result<bool, ExpectbExecutorError> {
        expectb.set_on_exit(self.cmds.clone());
        Ok(false)
    }

    fn resolve(&mut self, r: &mut Resolver) {
        let cmds = Arc::get_mut(&mut self.cmds)
            .expect("internal error: on_exit is shared while parsing");
        resolve_block(r, cmds);
    }

    fn match_sizing(&self) -> MatchSizing {
        self.cmds.match_sizing()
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
    /// Its commands, and its breaks, which store its value, answer for
    /// themselves
    fn runs_without_allocating(&self) -> bool {
        true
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
    /// The most the capture keeps, once resolved, if that is known, so
    /// that its name's buffer can be made before the run
    keep: Option<Size>,
    /// The pattern
    pattern: Pattern,
    /// The commands to execute if the pattern wins
    cmds: Cmds,
}

impl fmt::Display for Try {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Every try names what it matched; one made by a program without
        // a name is written with $_, as a script that has no use for it
        // writes it
        match &self.capture {
            Some(name) => write!(f, "try({})", name)?,
            None => write!(f, "try($_)")?,
        }
        write!(f, " {} ", self.pattern)?;
        fmt_block(f, &self.cmds)
    }
}

impl Try {
    /// Resolve a try's capture and commands in a block of their own,
    /// where expect continue may be used, once its pattern is resolved in
    /// the block around.
    ///
    /// # Arguments
    ///
    /// * `r`     - The resolver
    /// * `limit` - The most the command keeps
    fn resolve_body(&mut self, r: &mut Resolver, limit: Limit) {
        r.push();
        if let Some(name) = &mut self.capture {
            let (keep, _) = limit.keep(self.pattern.max_len(r));
            self.keep = keep;
            r.bind_new(name, NameType::Value, keep, BindHow::Untyped);
            // What a container matches has the container's type, so its
            // fields can be read
            if let Some(id) = self.pattern.container() {
                r.set_slot_type(name.slot, Ty::Container(id));
                r.set_declared(name.slot, Some(Type::Container(id)));
            }
        }
        r.enter_clause();
        self.cmds.resolve(r);
        r.leave_clause();
        r.pop();
    }

    /// Say whether the try's capture, if any, has room made for it before
    /// the run.
    ///
    /// # Returns
    ///
    /// True if it has, or it doesn't capture.
    fn bounded(&self) -> bool {
        self.capture.is_none() || self.keep.is_some()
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
        Try::capturing(None, pattern, cmds)
    }

    /// Make a try clause that binds what it matches to a name.
    ///
    /// # Arguments
    ///
    /// * `capture` - The name, if any
    /// * `pattern` - The pattern
    /// * `cmds`    - The commands to execute if the pattern wins
    ///
    /// # Returns
    ///
    /// The clause.
    pub fn capturing(
        capture: Option<NameRef>,
        pattern: Pattern,
        cmds: Cmds,
    ) -> Try {
        Try {
            capture,
            keep: None,
            pattern,
            cmds,
        }
    }
}

/// Give the longest match of any of some tries, once resolved.
///
/// # Arguments
///
/// * `r`     - The resolver
/// * `tries` - The tries
///
/// # Returns
///
/// The longest, or None if a try has no longest match.
fn tries_max_len(r: &Resolver, tries: &[Try]) -> Option<Size> {
    tries.iter().try_fold(Size::default(), |most, t| {
        Some(most.most(t.pattern.max_len(r)?))
    })
}

/// What a winning pattern's match comes to once an XTCE container's
/// packet, if it is one, has been read and checked.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Settled {
    /// It is what it matched
    Kept,
    /// It isn't the container, so it is as if nothing matched
    Lost,
    /// Reading the rest of a packet was cut short, as Expectb::last_cut
    /// says
    Cut,
}

/// Settle what a winning pattern matched: for an XTCE container whose
/// size varies, read the rest of its packet after the prefix; then, for
/// any container, check that the packet decodes as one; then drop what
/// is left of a datagram. What it matched
/// must have been captured.
///
/// # Arguments
///
/// * `expectb` - The running script
/// * `pattern` - The pattern that won
/// * `line`    - The line of the command, for an error
/// * `peek`    - True if the command peeks, leaving the rest of a
///               datagram for the next command
///
/// # Returns
///
/// What the match comes to.
///
/// # Errors
///
/// Returns an error if the script has no XTCE, or a read fails.
fn settle(
    expectb: &mut Expectb,
    pattern: &Pattern,
    line: usize,
    peek: bool,
) -> Result<Settled, ExpectbExecutorError> {
    if let Some((container, most)) = pattern.varying_container() {
        match expectb.take_measured(container, most, line)? {
            crate::Measured::Whole => {}
            crate::Measured::Not => return Ok(Settled::Lost),
            crate::Measured::Cut => return Ok(Settled::Cut),
        }
    }
    let settled = match pattern.container() {
        Some(container) if !expectb.captured_decodes(container, line)? => {
            Settled::Lost
        }
        _ => Settled::Kept,
    };
    // The command is over with this datagram, unless it peeked
    if !peek {
        expectb.end_datagram();
    }
    Ok(settled)
}

/// Warn of a match with more than one try of an XTCE container, any of
/// which searches, as a pattern does without `^`. When packets come one
/// after another on a stream, the first try written that matches what
/// came wins, as in expect(1), even if what it matches is a later
/// packet, and the packets before it are lost; `^ ${C}` matches each
/// where the last ended.
///
/// # Arguments
///
/// * `r`     - The resolver
/// * `line`  - The line the match starts on
/// * `tries` - Its tries, resolved
fn warn_searching_containers(r: &mut Resolver, line: usize, tries: &[Try]) {
    let containers: Vec<&Pattern> = tries
        .iter()
        .map(|t| &t.pattern)
        .filter(|p| p.container().is_some())
        .collect();
    let searching = containers.iter().filter(|p| !p.anchored()).count();
    if containers.len() > 1 && searching > 0 {
        r.warn(
            line,
            &format!(
                "this match has {} tries of XTCE containers, {} of them \
                 searching what came: when packets come one after another, \
                 the first try that matches any of them wins, and the \
                 packets before it are lost; start each with ^, as \
                 ^ ${{C}}, to match each where the last ended",
                containers.len(),
                searching
            ),
        );
    }
}

/// Wait for input that some try's pattern matches, then execute the
/// commands of the first try that matched.
#[derive(Clone)]
pub struct Match {
    /// The horns, in order
    tries: Vec<Try>,
    /// What to do if no horn matches, if anything
    otherwise: Option<Clause>,
    /// What to do if no horn matched before the timeout, or the reads,
    /// ran out, in place of otherwise, as expect(1)'s timeout pattern
    timeout: Option<Clause>,
    /// What to do if no horn matched before the input ended, in place of
    /// otherwise, as expect(1)'s eof pattern
    eof: Option<Clause>,
    /// What to do if more came than the command keeps with no horn
    /// matched, in place of otherwise, as expect(1)'s full_buffer pattern
    overrun: Option<Clause>,
    /// Every horn's pattern compiled into one program, if none uses names
    program: Option<Program>,
    /// How it matches
    options: MatchOptions,
    /// True if a clause binds a name to what came, so it is kept
    keeps: bool,
    /// The most instructions the tries compile into, once resolved, if
    /// that is known
    insts: Option<Size>,
    /// The longest match of any try, once resolved, if that is known
    max_len: Option<Size>,
    /// The most its value can be, once resolved, if that is known
    keep: Option<Size>,
    /// True if every try is anchored with `^`, once resolved
    anchored: bool,
    /// The window it keeps what comes in, when it keeps it, once
    /// resolved, if that is known
    window: Option<Size>,
    /// True if it keeps what came, for its value, a capture or a clause's
    /// name
    kept: bool,
}

impl Match {
    /// Make a match command, compiling the patterns of its horns.
    ///
    /// # Arguments
    ///
    /// * `tries`     - The horns, in order
    /// * `otherwise` - What to do if no horn matches, if anything
    ///
    /// # Returns
    ///
    /// The command.
    pub fn new(tries: Vec<Try>, otherwise: Option<Clause>) -> Match {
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
            overrun: None,
            program,
            options: MatchOptions::default(),
            keeps: false,
            insts: None,
            max_len: None,
            keep: None,
            anchored: false,
            window: None,
            kept: false,
        }
    }

    /// Give the match its timeout, eof and overrun clauses.
    ///
    /// # Arguments
    ///
    /// * `timeout` - What to do on a timeout, if anything
    /// * `eof`     - What to do at the end of the input, if anything
    /// * `overrun` - What to do if more comes than it keeps, if anything
    ///
    /// # Returns
    ///
    /// The command.
    pub fn with_ends(
        mut self,
        timeout: Option<Clause>,
        eof: Option<Clause>,
        overrun: Option<Clause>,
    ) -> Match {
        self.timeout = timeout;
        self.eof = eof;
        self.overrun = overrun;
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

    /// Give the clauses for when no try wins.
    ///
    /// # Returns
    ///
    /// The timeout, eof, overrun and otherwise clauses, those there are.
    fn ends(&self) -> impl Iterator<Item = &Clause> {
        [&self.timeout, &self.eof, &self.overrun, &self.otherwise]
            .into_iter()
            .flatten()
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
                    overrun: self.overrun.as_ref(),
                    keep: self.keeps,
                },
                target,
                &self.options,
                (self.max_len, self.anchored),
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

    /// Resolve the match: each try's pattern in the block around; then
    /// the name it is assigned to, if it is, so that its clauses see it;
    /// then each try's capture and commands, and each clause, in a block
    /// of their own.
    ///
    /// # Arguments
    ///
    /// * `r`        - The resolver
    /// * `target`   - The name the match is assigned to, if it is
    /// * `existing` - The slot the name is already bound to, for an
    ///                assignment that updates it
    /// * `how`      - How the name is bound, if it isn't already
    ///
    /// # Returns
    ///
    /// The most it keeps of what came, if known.
    fn resolve_match(
        &mut self,
        r: &mut Resolver,
        target: Option<&mut NameRef>,
        existing: Option<usize>,
        how: BindHow,
    ) -> Option<Size> {
        let line = self.options.line;
        for one_try in &mut self.tries {
            one_try.pattern.resolve(r);
            one_try.pattern.check_varying(r);
        }
        let max_len = tries_max_len(r, &self.tries);
        self.max_len = max_len;
        self.options.check(r, max_len);
        self.insts = horns_insts(r, self.tries.iter().map(|t| &t.pattern));
        r.note_program(
            self.insts,
            self.tries.len() as u64,
            self.program.is_none(),
            line,
        );
        if let (true, Some(max)) = (self.options.peek, max_len) {
            r.note_peek(max, line);
        }
        self.anchored = self.tries.iter().all(|t| t.pattern.anchored());
        warn_searching_containers(r, line, &self.tries);
        let limit = self.options.max;
        let (value, window) = limit.sizes(max_len, self.anchored);
        self.keep = value;
        self.window = window;
        let keeps = self.ends().any(|c| c.name.is_some());
        self.keeps = keeps;
        self.kept = target.is_some()
            || self.keeps
            || self.options.peek
            || self.tries.iter().any(|t| t.capture.is_some());
        r.note_capture(window, true, line, self.kept);
        match (target, existing) {
            (Some(target), Some(slot)) => {
                target.slot = slot;
                r.widen_slot(slot, value);
            }
            (Some(target), None) => {
                r.bind_new(target, NameType::Value, value, how)
            }
            (None, _) => {}
        }
        for one_try in &mut self.tries {
            one_try.resolve_body(r, limit);
        }
        // A clause's name holds what came, as nothing matched
        let came = limit.came(max_len, self.anchored);
        for clause in [
            &mut self.timeout,
            &mut self.eof,
            &mut self.overrun,
            &mut self.otherwise,
        ]
        .into_iter()
        .flatten()
        {
            clause.resolve(r, came);
        }
        value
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
            ("overrun", &self.overrun),
            ("otherwise", &self.otherwise),
        ] {
            if let Some(clause) = clause {
                write!(f, " {}{}", word, clause)?;
            }
        }
        write!(f, " }}")
    }
}

impl Cmd for Match {
    /// Tries whose program has a known size, compiled when parsed or in
    /// room made before the run, whose captures have room made for them;
    /// a clause's name only if what it keeps has room made for it; peek
    /// only if every try has a longest match
    fn runs_without_allocating(&self) -> bool {
        self.insts.is_some()
            && self.tries.iter().all(Try::bounded)
            && (!self.kept || self.window.is_some())
            && (!self.options.peek || self.max_len.is_some())
    }

    fn blocks(&self) -> Vec<&Cmds> {
        let mut blocks: Vec<&Cmds> =
            self.tries.iter().map(|t| &t.cmds).collect();
        blocks.extend(self.ends().map(|c| &c.cmds));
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
        self.resolve_match(r, None, None, BindHow::Untyped);
    }

    fn match_sizing(&self) -> MatchSizing {
        let mut sizing = self
            .program
            .as_ref()
            .map_or_else(MatchSizing::default, program_sizing);
        for block in self.blocks() {
            sizing.combine(&block.match_sizing());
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
    /// The log file alone, with no newline, as expect(1)'s send_log
    SendLog,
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
            PrintTo::SendLog => "send_log",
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
    /// Every piece is written as it is, with nothing joined or copied;
    /// opening /dev/tty, for send_tty, allocates nothing
    fn runs_without_allocating(&self) -> bool {
        true
    }

    fn execute(
        &self,
        expectb: &mut Expectb,
    ) -> Result<bool, ExpectbExecutorError> {
        let newline = matches!(self.to, PrintTo::Println | PrintTo::Eprintln);
        self.expr.check(expectb)?;
        let expr = &self.expr;
        match self.to {
            PrintTo::Print | PrintTo::Println => {
                expectb.print_stdout_with(|expectb, out| {
                    expr.write_to(expectb, out)?;
                    match newline {
                        true => out.write_all(b"\n"),
                        false => Ok(()),
                    }
                })?
            }
            PrintTo::Eprint | PrintTo::Eprintln => {
                let mut err = stderr();
                expr.write_to(expectb, &mut err)?;
                if newline {
                    err.write_all(b"\n")?;
                }
                err.flush()?;
            }
            PrintTo::SendTty => {
                crate::ask::send_tty(|out| expr.write_to(expectb, out))?
            }
            PrintTo::SendLog => {
                expectb.log_with(|expectb, out| expr.write_to(expectb, out))
            }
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
    /// How it is paced
    pace: SendPace,
    /// Its bytes, joined when parsed, if they are all written in the
    /// script
    literal: Option<Vec<u8>>,
    /// The longest it can be, once resolved, if that is known, so that
    /// its pieces can be joined in the scratch buffer
    max_len: Option<Size>,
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
        Send::paced(expr, SendPace::Plain)
    }

    /// Make a send of a value, paced as `send slow` or `send human` is.
    ///
    /// # Arguments
    ///
    /// * `expr` - The value
    /// * `pace` - How it is paced
    ///
    /// # Returns
    ///
    /// The command.
    pub fn paced(expr: ValueExpr, pace: SendPace) -> Send {
        let literal = expr.literal_bytes();
        Send {
            expr,
            pace,
            literal,
            max_len: None,
        }
    }
}

/// How a send is paced.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SendPace {
    /// All at once, as `send`
    Plain,
    /// A few bytes at a time, as `send slow`, with config slow
    Slow,
    /// Like a person typing, as `send human`, with config human
    Human,
}

impl fmt::Display for Send {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.pace {
            SendPace::Plain => write!(f, "send {};", self.expr),
            SendPace::Slow => write!(f, "send slow {};", self.expr),
            SendPace::Human => write!(f, "send human {};", self.expr),
        }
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
        let pace = match self.pace {
            SendPace::Plain => None,
            SendPace::Slow => {
                Some(expectb.slow().map(|(n, d)| Pace::Slow(n, d)))
            }
            SendPace::Human => Some(expectb.human().map(Pace::Human)),
        };
        let pace = match pace {
            None => None,
            Some(Some(pace)) => Some(pace),
            Some(None) => {
                let which = match self.pace {
                    SendPace::Slow => "slow",
                    _ => "human",
                };
                return Err(ExpectbExecutorError::AtLine(
                    self.expr.line,
                    format!(
                        "send {} needs config {} to say how to pace it",
                        which, which
                    ),
                ));
            }
        };
        if let Some(bytes) = &self.literal {
            expectb.send_bytes(bytes, pace)?;
            return Ok(false);
        }
        self.expr.run_calls(expectb)?;
        match self.expr.single_name() {
            // Bytes a name holds are sent from where they are
            Some(name)
                if pace.is_none()
                    && matches!(name.get(expectb), Value::Bytes(_)) =>
            {
                expectb.send_slot(name.slot, &name.name)?
            }
            _ => expectb.send_joined(&self.expr, pace)?,
        }
        Ok(false)
    }

    fn resolve(&mut self, r: &mut Resolver) {
        self.max_len = self.expr.resolve_bytes(r);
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
    /// True for letters to match in either case, the input's or the
    /// pattern's, as expect(1)'s -nocase does, in one direction, for
    /// every expect and match after it
    Anycase(bool),
    /// True for expect continue to keep the deadline of the command it
    /// continues, as expect(1)'s exp_continue -continue_timer does; false
    /// to start the timer again
    ContinueTimer(bool),
    /// Log the conversation to this file, as expect(1)'s log_file does,
    /// or None to stop
    LogFile(Option<Arc<str>>),
    /// True for log_file to append to the file it opens; false to empty
    /// it first, as expect(1)'s log_file -noappend does
    LogAppend(bool),
    /// True to log what is read even while log_user is off, as
    /// expect(1)'s log_file -a does
    LogAll(bool),
    /// The most an expect or match keeps of what came, unless it gives a
    /// max of its own, as expect(1)'s match_max, or None for no limit
    MatchMax(Option<usize>),
    /// The bit error rate injected into what is read, from 0 to 1
    InputBer(f64),
    /// The bit error rate injected into what is written, from 0 to 1
    OutputBer(f64),
    /// The bytes the layers below IP add to each message on the link, or
    /// None to go by the socket
    LinkOverhead(Option<usize>),
    /// The seed of the injected errors' random numbers
    BerSeed(u64),
    /// How send slow paces what it sends: this many bytes at a time,
    /// with this pause between, as expect(1)'s send_slow
    Slow(usize, Duration),
    /// How send human paces what it sends, as expect(1)'s send_human
    Human(crate::SendHuman),
}

/// The members of config slow, in order: the members of the XTCE
/// aggregate type /expectb/SlowType, in libexpectb's xtce/expectb.xtce.
pub const SLOW_MEMBERS: &[&str] = &["Bytes", "Seconds"];

/// The members of config human, in order: the members of the XTCE
/// aggregate type /expectb/HumanType, in libexpectb's xtce/expectb.xtce.
pub const HUMAN_MEMBERS: &[&str] =
    &["Average", "WordAverage", "Variability", "Min", "Max"];

/// Make the setting an aggregate config gives, as
/// `config slow = { Bytes = 10; Seconds = 0.5; };`, checking every member.
///
/// # Arguments
///
/// * `name`    - The setting, slow or human
/// * `members` - Each member given, by name, with its value
///
/// # Returns
///
/// The setting.
///
/// # Errors
///
/// Returns a message for a setting that isn't an aggregate, a member it
/// doesn't have, one missing or given twice, or a value out of range.
pub fn aggregate_setting(
    name: &str,
    members: &[(&str, f64)],
) -> Result<Setting, String> {
    let names = match name {
        "slow" => SLOW_MEMBERS,
        "human" => HUMAN_MEMBERS,
        _ => {
            return Err(format!(
                "config {} doesn't take members; only slow and human do",
                name
            ))
        }
    };
    let mut values = [None; 5];
    for (member, value) in members {
        let Some(i) = names.iter().position(|n| n == member) else {
            return Err(format!(
                "config {} has no member {}; its members are {}",
                name,
                member,
                names.join(", ")
            ));
        };
        if values[i].replace(*value).is_some() {
            return Err(format!("{}.{} is given twice", name, member));
        }
    }
    let mut got = [0.0; 5];
    for (i, member) in names.iter().enumerate() {
        got[i] = values[i]
            .ok_or_else(|| format!("config {} needs {} too", name, member))?;
        if !got[i].is_finite() || got[i] < 0.0 {
            return Err(format!(
                "{}.{} must be a number that isn't negative",
                name, member
            ));
        }
    }
    if name == "slow" {
        if got[0].fract() != 0.0 || got[0] < 1.0 || got[0] > u32::MAX as f64 {
            return Err("slow.Bytes must be a whole number, at least 1".into());
        }
        let pause = Duration::try_from_secs_f64(got[1])
            .map_err(|_| "slow.Seconds is too long".to_string())?;
        return Ok(Setting::Slow(got[0] as usize, pause));
    }
    if got[2] == 0.0 {
        return Err("human.Variability must be more than 0".into());
    }
    if got[4] < got[3] {
        return Err("human.Max must be at least human.Min".into());
    }
    Ok(Setting::Human(crate::SendHuman {
        average: got[0],
        word: got[1],
        variability: got[2],
        min: got[3],
        max: got[4],
    }))
}

/// Say whether a name is a member of an aggregate setting, as
/// `human.Average`, which `$x = config human.Average;` reads.
///
/// # Arguments
///
/// * `name` - The name
///
/// # Returns
///
/// True if it is.
pub fn is_setting_member(name: &str) -> bool {
    match name.split_once('.') {
        Some(("slow", m)) => SLOW_MEMBERS.contains(&m),
        Some(("human", m)) => HUMAN_MEMBERS.contains(&m),
        _ => false,
    }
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
    "anycase",
    "continue_timer",
    "log_file",
    "log_append",
    "log_all",
    "match_max",
    "input_ber",
    "output_ber",
    "link_overhead",
    "ber_seed",
    "slow",
    "human",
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
                write!(f, "config log_user = {};", on)
            }
            Setting::Anycase(on) => write!(f, "config anycase = {};", on),
            Setting::Slow(bytes, pause) => write!(
                f,
                "config slow = {{ Bytes = {}; Seconds = {}; }};",
                bytes,
                pause.as_secs_f64()
            ),
            Setting::Human(h) => write!(
                f,
                "config human = {{ Average = {}; WordAverage = {}; \
                 Variability = {}; Min = {}; Max = {}; }};",
                h.average, h.word, h.variability, h.min, h.max
            ),
            Setting::ContinueTimer(on) => {
                write!(f, "config continue_timer = {};", on)
            }
            Setting::InputBer(ber) => write!(f, "config input_ber = {};", ber),
            Setting::OutputBer(ber) => {
                write!(f, "config output_ber = {};", ber)
            }
            Setting::LinkOverhead(None) => {
                write!(f, "config link_overhead = none;")
            }
            Setting::LinkOverhead(Some(n)) => {
                write!(f, "config link_overhead = {};", n)
            }
            Setting::BerSeed(seed) => write!(f, "config ber_seed = {};", seed),
            Setting::LogAppend(on) => {
                write!(f, "config log_append = {};", on)
            }
            Setting::LogAll(on) => write!(f, "config log_all = {};", on),
            Setting::MatchMax(None) => write!(f, "config match_max = none;"),
            Setting::MatchMax(Some(n)) => {
                write!(f, "config match_max = {};", n)
            }
            Setting::LogFile(None) => write!(f, "config log_file = none;"),
            Setting::LogFile(Some(path)) => {
                write!(f, "config log_file = {};", crate::value::Quoted(path))
            }
        }
    }
}

impl Cmd for Config {
    /// The settings are numbers, or a log file's path, which is shared
    /// and opened without allocating
    fn runs_without_allocating(&self) -> bool {
        true
    }

    fn match_max_setting(&self) -> Option<Option<usize>> {
        match self.setting {
            Setting::MatchMax(max) => Some(max),
            _ => None,
        }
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
            Setting::Anycase(on) => expectb.set_anycase(*on),
            Setting::Slow(bytes, pause) => {
                expectb.set_slow(Some((*bytes, *pause)))
            }
            Setting::Human(human) => expectb.set_human(Some(*human)),
            Setting::ContinueTimer(on) => expectb.set_continue_timer(*on),
            Setting::LogFile(path) => expectb.open_log_file(path.clone())?,
            Setting::LogAppend(on) => expectb.set_log_append(*on),
            Setting::LogAll(on) => expectb.set_log_all(*on),
            Setting::MatchMax(max) => expectb.set_match_max(*max),
            Setting::InputBer(ber) => expectb.set_input_ber(*ber),
            Setting::OutputBer(ber) => expectb.set_output_ber(*ber),
            Setting::LinkOverhead(n) => expectb.set_link_overhead(*n),
            Setting::BerSeed(seed) => expectb.set_ber_seed(*seed),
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

/// The condition of an `if`: an expression that must give a bool.
#[derive(Clone, Debug)]
pub struct Cond {
    /// The expression, a single piece
    value: ValueExpr,
}

impl Cond {
    /// Make a condition.
    ///
    /// # Arguments
    ///
    /// * `value` - The expression, a single piece
    ///
    /// # Returns
    ///
    /// The condition.
    pub fn new(value: ValueExpr) -> Cond {
        Cond { value }
    }

    /// Work out the condition, running any calls in it first.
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
    /// Returns an error if it isn't a bool, or working it out fails.
    fn holds(
        &self,
        expectb: &mut Expectb,
    ) -> Result<bool, ExpectbExecutorError> {
        self.value.run_calls(expectb)?;
        self.value.truth(expectb)
    }

    /// Resolve the condition's names, reporting a condition known not to
    /// be a bool.
    ///
    /// # Arguments
    ///
    /// * `r` - The resolver
    fn resolve(&mut self, r: &mut Resolver) {
        let info = self.value.resolve(r);
        let wrong = match info.ty {
            Ty::Num(NumKind::Typed(t)) => {
                (t.prim != crate::expr::Prim::Bool).then(|| t.to_string())
            }
            Ty::Num(k) => Some(k.to_string()),
            Ty::Bytes | Ty::Container(_) => Some("bytes".to_string()),
            Ty::Other => Some("a kind".to_string()),
            Ty::Array(..) => Some("an array".to_string()),
            Ty::Unknown => None,
        };
        if let Some(wrong) = wrong {
            r.error(
                self.value.line,
                &format!("if takes a bool, such as $a == $b, not {}", wrong),
            );
        }
    }
}

impl fmt::Display for Cond {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.value)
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
    /// Comparing, piece by piece, copies nothing; the blocks answer for
    /// themselves
    fn runs_without_allocating(&self) -> bool {
        true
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
            cond.resolve(r);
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
    /// True once resolved if the result and each argument that is joined
    /// have a longest length, so that their room is made before the run
    bounded: bool,
    /// True if the call is a statement, whose result isn't kept
    discarded: bool,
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
            bounded: false,
            discarded: false,
        }
    }

    /// Give the arguments.
    ///
    /// # Returns
    ///
    /// The arguments.
    pub(crate) fn args(&self) -> &[CallArg] {
        &self.args
    }

    /// Give the line of the call.
    ///
    /// # Returns
    ///
    /// The line.
    pub(crate) fn line(&self) -> usize {
        self.line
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
    pub(crate) fn resolve(&mut self, r: &mut Resolver) -> Option<Size> {
        let mut kinds = Vec::new();
        // The longest of each argument that is joined, or nothing
        let mut joined = Vec::new();
        let mut args_bounded = true;
        let mut first_len = None;
        // Each value's longest length and type as the parser sees it, for
        // a procedure's, whose arguments are values, as an assignment's
        let mut values = Vec::new();
        let is_proc = r.proc_named(&self.name).is_some();
        for arg in &mut self.args {
            match arg {
                CallArg::Value(v) => {
                    // A value passed as it is may be of any kind; one
                    // joined must be bytes
                    let (len, ty) = match is_proc || single_value(v) {
                        true => {
                            let info = v.resolve(r);
                            (info.len, info.ty)
                        }
                        false => (v.resolve_bytes(r), Ty::Bytes),
                    };
                    values.push((len, ty));
                    if kinds.is_empty() {
                        first_len = len;
                    }
                    match (single_value(v), len) {
                        (true, _) => joined.push(Size::default()),
                        (false, Some(len)) => joined.push(len),
                        (false, None) => {
                            args_bounded = false;
                            joined.push(Size::default())
                        }
                    }
                    kinds.push(ArgKind::Value);
                }
                CallArg::Word(_) => {
                    joined.push(Size::default());
                    kinds.push(ArgKind::Word)
                }
            }
        }
        if self.name == "received" && kinds.is_empty() {
            r.error(
                self.line,
                "received needs the value whose bytes it gives: assign the \
                 expect or match to a name, or name the timeout, eof or \
                 otherwise clause's value, and give that",
            );
            return None;
        }
        if self.name == "truncated" {
            match self.args.as_slice() {
                [CallArg::Value(v)] if v.single_name().is_some() => {}
                _ => {
                    r.error(
                        self.line,
                        "truncated takes the name whose value it asks about",
                    );
                    return None;
                }
            }
        }
        let (function, mut max_len) =
            r.function(&self.name, self.line, &kinds)?;
        // A procedure's arguments go in its hidden slots, each sized for
        // the longest any call gives it
        if let FunctionRef::Proc(index) = function {
            let info = r.proc_info(index);
            let slots = info.arg_slots.clone();
            let types = info.arg_types.clone();
            let mut bounded = true;
            for ((slot, want), (len, ty)) in
                slots.into_iter().zip(types).zip(values)
            {
                // An argument is given its parameter's type as it is
                // stored, so it is checked against it here, at the call
                if let Some(want) = want {
                    check_typed(r, ty, want, self.line);
                }
                let ty = stored_type(ty, want);
                let len = match ty {
                    Ty::Num(NumKind::Typed(t)) => {
                        Some(Size::bytes(t.prim.size() as u64))
                    }
                    _ => len,
                };
                let first = r.slot(slot).max_len == Some(Size::default())
                    && r.slot(slot).vty == Ty::Unknown;
                r.widen_slot(slot, len);
                r.widen_slot_type(slot, ty, first);
                bounded &= len.is_some();
            }
            r.note_proc_call(index, self.line, !self.discarded);
            self.function = Some(function);
            self.bounded = bounded && max_len.is_some();
            return max_len;
        }
        // received(value) gives the value's bytes
        if self.name == "received" && kinds.len() == 1 {
            if let FunctionRef::Table(_) = function {
                max_len = first_len;
            }
        }
        self.function = Some(function);
        self.bounded = args_bounded && max_len.is_some();
        r.note_call(max_len, &joined, self.line);
        max_len
    }

    /// Call the function, putting its result in a buffer. The arguments
    /// are borrowed from the running script, or joined in room made for
    /// them before the run, so nothing is allocated if the function
    /// allocates nothing and the buffer has room.
    ///
    /// # Arguments
    ///
    /// * `expectb` - The running script
    /// * `out`     - Where the result goes
    ///
    /// # Errors
    ///
    /// Returns an error if an argument can't be worked out or the
    /// function fails.
    fn call_into(
        &self,
        expectb: &mut Expectb,
        out: &mut Vec<u8>,
    ) -> Result<(), ExpectbExecutorError> {
        let failed = |e: String| {
            ExpectbExecutorError::FunctionFailed(
                self.name.clone(),
                self.line,
                e,
            )
        };
        if self.args.len() > MAX_ARGS {
            return Err(failed(format!(
                "it takes at most {} arguments",
                MAX_ARGS
            )));
        }
        for arg in &self.args {
            if let CallArg::Value(v) = arg {
                v.run_calls(expectb)?;
            }
        }
        // Numbers written in the script, as values
        let mut scalars: [Value; MAX_ARGS] =
            std::array::from_fn(|_| Value::NoneValue);
        let mut joined = expectb.take_call_args();
        if joined.len() < self.args.len() {
            joined.resize_with(self.args.len(), || Value::Bytes(Vec::new()));
        }
        let mut prepared = Ok(());
        for (i, arg) in self.args.iter().enumerate() {
            let CallArg::Value(v) = arg else {
                continue;
            };
            if single_value(v) {
                if let [Piece::Number(n)] = v.pieces.as_slice() {
                    scalars[i] = Value::Number(n.as_f64().unwrap_or(f64::NAN));
                }
                continue;
            }
            if !matches!(joined[i], Value::Bytes(_)) {
                joined[i] = Value::Bytes(Vec::new());
            }
            if let Value::Bytes(buffer) = &mut joined[i] {
                buffer.clear();
                prepared = v.join_into(expectb, buffer);
            }
            if prepared.is_err() {
                break;
            }
        }
        let result = prepared.and_then(|_| {
            let mut functions = expectb.take_functions();
            let mut list = [Arg::Word(""); MAX_ARGS];
            for (i, arg) in self.args.iter().enumerate() {
                list[i] = match arg {
                    CallArg::Word(w) => Arg::Word(w),
                    CallArg::Value(v) => match v.pieces.as_slice() {
                        [Piece::Name(name)] => Arg::Value(name.get(expectb)),
                        [Piece::Kind(kind)] => Arg::Value(kind),
                        [Piece::Call(_, slot)] => {
                            Arg::Value(expectb.value(*slot))
                        }
                        _ if single_value(v) => Arg::Value(&scalars[i]),
                        _ => Arg::Value(&joined[i]),
                    },
                };
            }
            let args = &list[..self.args.len()];
            let ctx = Context { line: self.line };
            out.clear();
            let called = match &self.function {
                Some(FunctionRef::Crc(params)) => crc_call(*params, args, out),
                Some(FunctionRef::Table(name)) => match functions.get_mut(name)
                {
                    Some(f) => (f.body)(&ctx, args, out),
                    None => Err("it isn't in the table the script runs with"
                        .to_string()),
                },
                // call() runs a procedure before it gets here
                Some(FunctionRef::Proc(_)) | None => {
                    Err("it wasn't resolved".to_string())
                }
            };
            expectb.put_functions(functions);
            called.map_err(failed)
        });
        expectb.put_call_args(joined);
        result
    }

    /// Call the function, putting its result in the room made for calls'
    /// results, and pass it on.
    ///
    /// # Arguments
    ///
    /// * `expectb` - The running script
    /// * `then`    - Given the result
    ///
    /// # Errors
    ///
    /// As call_into().
    fn call(
        &self,
        expectb: &mut Expectb,
        then: impl FnOnce(&mut Expectb, Called),
    ) -> Result<(), ExpectbExecutorError> {
        if let Some(FunctionRef::Proc(index)) = self.function {
            return crate::procs::call_proc(expectb, index, self, None);
        }
        // truncated(), and the flag received() passes on, are about the
        // name, which a function in the table can't see
        let name = match self.args.as_slice() {
            [CallArg::Value(v)] => v.single_name().map(|n| n.slot),
            _ => None,
        };
        if self.name == "truncated" {
            if let Some(slot) = name {
                let truncated = expectb.is_truncated(slot);
                then(expectb, Called::Bool(truncated));
                return Ok(());
            }
        }
        let truncated = match (self.name.as_str(), name) {
            ("received", Some(slot)) => expectb.is_truncated(slot),
            _ => false,
        };
        let mut out = expectb.take_call_out();
        let result = self.call_into(expectb, &mut out);
        // A function that gives true or false wrote it as 1 or 0
        let gives = match &self.function {
            Some(FunctionRef::Table(name)) => expectb.function_gives(name),
            _ => None,
        };
        if result.is_ok() {
            match gives {
                Some(crate::functions::Gives::Bool) => {
                    then(expectb, Called::Bool(out.first() == Some(&1)))
                }
                _ => then(expectb, Called::Bytes(&out, truncated)),
            }
        }
        expectb.put_call_out(out);
        result
    }
}

impl CallExpr {
    /// Make the call and store its result in a slot, as an assignment
    /// of it does: bytes, with the truncation received() passes on, or a
    /// number.
    ///
    /// # Arguments
    ///
    /// * `expectb` - The running script
    /// * `slot`    - The slot
    ///
    /// # Errors
    ///
    /// Returns an error if the call fails.
    pub(crate) fn store_result(
        &self,
        expectb: &mut Expectb,
        slot: usize,
    ) -> Result<(), ExpectbExecutorError> {
        if let Some(FunctionRef::Proc(index)) = self.function {
            return crate::procs::call_proc(expectb, index, self, Some(slot));
        }
        self.call(expectb, |expectb, called| match called {
            Called::Bytes(out, truncated) => {
                expectb.store_bytes(slot, BytesKind::Bytes, out);
                expectb.set_truncated(slot, truncated);
            }
            Called::Bool(b) => {
                expectb.set_value(slot, Value::Num(crate::expr::Num::bool(b)))
            }
        })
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

/// What a call gives.
enum Called<'a> {
    /// Bytes, and whether they are truncated, as received() passes on
    Bytes(&'a [u8], bool),
    /// A bool, as truncated() gives
    Bool(bool),
}

/// Say whether a value given to a function is passed as it is, rather
/// than joined.
///
/// # Arguments
///
/// * `v` - The value
///
/// # Returns
///
/// True for a single name, kind or call, or a number written in the
/// script with no type, which is passed as a number.
fn single_value(v: &ValueExpr) -> bool {
    match v.pieces.as_slice() {
        [Piece::Name(_)] | [Piece::Kind(_)] | [Piece::Call(..)] => true,
        [Piece::Number(n)] => !matches!(n.kind, NumKind::Typed(_)),
        _ => false,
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
    pub fn new(mut call: CallExpr) -> Call {
        call.discarded = true;
        Call { call }
    }
}

impl fmt::Display for Call {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{};", self.call)
    }
}

impl Cmd for Call {
    /// Arguments and a result with longest lengths, whose room is made
    /// before the run; the function itself must not allocate, as the
    /// built-in ones don't
    fn runs_without_allocating(&self) -> bool {
        self.call.bounded
    }

    fn execute(
        &self,
        expectb: &mut Expectb,
    ) -> Result<bool, ExpectbExecutorError> {
        self.call.call(expectb, |_, _| {})?;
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

/// Give the longest value a setting can have, in bytes, so that the name
/// it is assigned to can have room made for it before the run.
///
/// # Arguments
///
/// * `name` - The setting
///
/// # Returns
///
/// The number of bytes: the longest host name, as gethostname and DNS
/// allow, the longest login name, the longest path, or none for a number.
fn setting_max_len(name: &str) -> u64 {
    match name {
        "host" | "peer_host" | "local_host" => 255,
        "user" => 256,
        "log_file" => 4096,
        _ => 0,
    }
}

/// What an assignment's value comes from.
#[derive(Clone)]
pub enum Source {
    /// A value written in the script
    Value(ValueExpr),
    /// An expect: the bytes it matched, or why it didn't
    Expect(Expect),
    /// A match: the winning try's bytes, or why none won. Boxed, as it
    /// is many times the size of the others, and made only as the script
    /// is parsed.
    Match(Box<Match>),
    /// A loop: the value its break gives
    Loop(Loop),
    /// An interact, whose break gives the value
    Interact(Box<crate::interact::Interact>),
    /// A call: the function's result
    Call(CallExpr),
    /// An environment variable, read when the script was parsed
    Env(String, Vec<u8>),
    /// A line typed at the terminal: true for echo off, as
    /// expect_tty_secret; the longest line taken; and the prompt
    Ask(bool, Limit, PrintExpr),
    /// A setting
    ConfigGet(String),
    /// A pattern, shared with the name it is bound to
    Pattern(Arc<Pattern>),
    /// An XTCE container, packed
    Pack(Pack),
    /// A block of an XTCE container's fields, `{ Field = value; ... }`,
    /// as the parser reads it; an assignment of a container's type makes
    /// it a Pack
    Fields(Vec<(XtceRef, ValueExpr)>),
    /// Bytes unpacked as an XTCE container: the bytes, or nomatch with
    /// them if they don't decode
    Unpack(Unpack),
}

/// `$name = ...;`: bind a name to a value.
#[derive(Clone)]
pub struct Assign {
    /// The name bound
    target: NameRef,
    /// Where its value comes from
    source: Source,
    /// The longest value it can be, once resolved, if that is known
    max_len: Option<Size>,
    /// The type it is given, after `:`, if any
    ty: Option<Type>,
    /// The operator, for an assignment such as `+=`, which is written as
    /// the name and the operator applied to it
    op: Option<BinOp>,
    /// The type the value is given when stored: the assignment's own, or
    /// the one the name it updates was declared with
    store_ty: Option<Type>,
    /// The XTCE container or parameter type the assignment gives the name
    /// as its type, as written after `:`, if any
    decl: Option<XtceRef>,
    /// The XTCE parameter type the value stored is checked to be one of,
    /// once resolved: the assignment's own, or the one the name it
    /// updates was declared with, whose path names it in an error
    xtce_check: Option<XtceRef>,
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
            ty: None,
            op: None,
            store_ty: None,
            decl: None,
            xtce_check: None,
        }
    }

    /// Make an assignment that may give the name a type, as
    /// `$x: u16be = 1;`.
    ///
    /// # Arguments
    ///
    /// * `target` - The name bound
    /// * `ty`     - The type, if any
    /// * `source` - Where its value comes from
    ///
    /// # Returns
    ///
    /// The statement.
    ///
    /// # Errors
    ///
    /// Returns what is wrong if the source gives bytes and the type isn't
    /// bytes.
    pub fn typed(
        target: NameRef,
        ty: Option<Type>,
        source: Source,
    ) -> Result<Assign, &'static str> {
        let line = target.line;
        let source = match (ty, source) {
            (None, source) | (Some(Type::Bytes), source) => source,
            (Some(_), Source::Value(v)) => Source::Value(v),
            (Some(_), Source::Call(c)) => Source::Value(ValueExpr::at_line(
                vec![Piece::Call(Box::new(c), usize::MAX)],
                line,
            )),
            (Some(_), _) => {
                return Err(
                    "only a value worked out from an expression can be \
                     given a number or array type; this gives bytes",
                )
            }
        };
        Ok(Assign {
            ty,
            store_ty: ty,
            ..Assign::new(target, source)
        })
    }

    /// Make an assignment that gives the name an XTCE container's type, as
    /// `$r: /SC/Tlm/HK = ...;`: a block of its fields builds one, and any
    /// other value is checked to be one, giving nomatch if it isn't.
    ///
    /// # Arguments
    ///
    /// * `target`    - The name bound
    /// * `container` - The container
    /// * `source`    - Where its value comes from
    ///
    /// # Returns
    ///
    /// The statement.
    pub fn of_container(
        target: NameRef,
        container: XtceRef,
        source: Source,
    ) -> Assign {
        let source = match source {
            Source::Fields(fields) => {
                Source::Pack(Pack::new(container.clone(), Some(fields)))
            }
            // An expect with no pattern expects the container
            Source::Expect(e) => Source::Expect(
                e.or_pattern(Pattern::Xtce(container.clone(), None)),
            ),
            source => source,
        };
        Assign {
            decl: Some(container),
            ..Assign::new(target, source)
        }
    }

    /// Check that the value an assignment stored is one of the XTCE
    /// parameter type the name is declared with, as setting a parameter
    /// of the type checks it. It allocates nothing.
    ///
    /// # Arguments
    ///
    /// * `expectb` - The running script
    /// * `ty`      - The type
    ///
    /// # Errors
    ///
    /// Returns an error, with the line, if the value isn't one of the
    /// type, or there is no XTCE.
    fn check_xtce_value(
        &self,
        expectb: &mut Expectb,
        ty: &XtceRef,
    ) -> Result<(), ExpectbExecutorError> {
        let line = self.target.line;
        let xtce = expectb.take_xtce(line)?;
        let result = match expectb.value(self.target.slot) {
            Value::Num(n) => {
                let n = *n;
                xtce.check_value(ty.id, 1, &mut |_| XtceValue::Num(n))
            }
            Value::Array(a) => {
                xtce.check_value(ty.id, a.data.len(), &mut |i| {
                    XtceValue::Num(a.data[i])
                })
            }
            Value::Bytes(b) => {
                xtce.check_value(ty.id, 1, &mut |_| XtceValue::Bytes(b))
            }
            // A value of another kind, such as nomatch, isn't checked
            _ => Ok(()),
        };
        expectb.put_xtce(xtce);
        result.map_err(|m| {
            ExpectbExecutorError::AtLine(
                line,
                format!("{} isn't a value of {}: {}", self.target, ty.path, m),
            )
        })
    }

    /// Check that the bytes an assignment of a container's type stored
    /// are that container, making them nomatch if they aren't.
    ///
    /// # Arguments
    ///
    /// * `expectb`   - The running script
    /// * `container` - The container
    ///
    /// # Errors
    ///
    /// Returns an error if there is no XTCE, or the container uses
    /// something expectb's XTCE can't handle, so the bytes can't be
    /// checked.
    fn check_container(
        &self,
        expectb: &mut Expectb,
        container: crate::xtce::XtceId,
    ) -> Result<(), ExpectbExecutorError> {
        let slot = self.target.slot;
        let mut scratch = expectb.take_scratch();
        if let Value::Bytes(b) = expectb.value(slot) {
            scratch.extend_from_slice(b);
        } else {
            expectb.put_scratch(scratch);
            return Ok(());
        }
        let line = self.target.line;
        let result = expectb.take_xtce(line).and_then(|mut xtce| {
            let checked = xtce.check(container, &scratch);
            expectb.put_xtce(xtce);
            crate::decodes(checked, line)
        });
        if let Ok(false) = result {
            let truncated = expectb.is_truncated(slot);
            expectb.store_bytes(slot, BytesKind::NoMatch, &scratch);
            expectb.set_truncated(slot, truncated);
        }
        expectb.put_scratch(scratch);
        result.map(|_| ())
    }

    /// Make an assignment with an operator, as `$x += 1;`, which binds
    /// the name anew to the operator applied to its value.
    ///
    /// # Arguments
    ///
    /// * `target` - The name bound
    /// * `op`     - The operator
    /// * `rhs`    - The right side
    /// * `line`   - The line it is on
    ///
    /// # Returns
    ///
    /// The statement.
    pub fn compound(
        target: NameRef,
        op: BinOp,
        rhs: Piece,
        line: usize,
    ) -> Assign {
        let left = Piece::Name(NameRef::new(&target.name, target.line));
        let value = Piece::Binary(op, Box::new(left), Box::new(rhs), line);
        Assign {
            op: Some(op),
            ..Assign::new(
                target,
                Source::Value(ValueExpr::at_line(vec![value], line)),
            )
        }
    }
}

/// Give the type a value is stored with: the assignment's, or the one it
/// has, with a number written in the script made an i64 or an f64.
///
/// # Arguments
///
/// * `ty`       - The value's type
/// * `declared` - The assignment's type, if any
///
/// # Returns
///
/// The type stored.
pub(crate) fn stored_type(ty: Ty, declared: Option<Type>) -> Ty {
    let settle = |k: NumKind| match k {
        NumKind::Int => {
            NumKind::Typed(crate::expr::NumType::plain(crate::expr::Prim::I64))
        }
        NumKind::Float => {
            NumKind::Typed(crate::expr::NumType::plain(crate::expr::Prim::F64))
        }
        k => k,
    };
    match (declared, ty) {
        (Some(Type::Num(t)), _) => Ty::Num(NumKind::Typed(t)),
        (Some(Type::Array(t, n)), _) => Ty::Array(Some(NumKind::Typed(t)), n),
        (Some(Type::Bytes), _) => Ty::Bytes,
        (Some(Type::Container(id)), _) => Ty::Container(id),
        (None, Ty::Num(k)) => Ty::Num(settle(k)),
        (None, Ty::Array(k, n)) => Ty::Array(k.map(settle), n),
        (None, ty) => ty,
    }
}

/// Report a value known not to fit the type an assignment gives it.
///
/// # Arguments
///
/// * `r`    - The resolver
/// * `ty`   - The value's type
/// * `want` - The assignment's type
/// * `line` - The line
pub(crate) fn check_typed(r: &mut Resolver, ty: Ty, want: Type, line: usize) {
    let fits = |k: NumKind, t: crate::expr::NumType| match k {
        NumKind::Typed(x) => x == t,
        NumKind::Int => t.prim != crate::expr::Prim::Bool,
        NumKind::Float => t.prim.is_float(),
    };
    let found = match (want, ty) {
        (_, Ty::Unknown) => return,
        (Type::Bytes, Ty::Bytes | Ty::Other | Ty::Container(_)) => return,
        (Type::Container(_), Ty::Bytes | Ty::Other) => return,
        (Type::Container(a), Ty::Container(b)) if a == b => return,
        (_, Ty::Container(_)) => "a container of another type".to_string(),
        (Type::Num(t), Ty::Num(k)) if fits(k, t) => return,
        (Type::Array(t, _), Ty::Array(None, _)) => {
            let _ = t;
            return;
        }
        (Type::Array(t, _), Ty::Array(Some(k), _)) if fits(k, t) => return,
        (_, Ty::Num(k)) => format!("a {}", k),
        (_, Ty::Array(Some(k), n)) => format!("a [{}; {}]", k, n),
        (_, Ty::Array(None, _)) => "an array".to_string(),
        (_, Ty::Bytes) => "bytes".to_string(),
        (_, Ty::Other) => "a kind".to_string(),
    };
    let hint = match (want, ty) {
        (Type::Num(_), Ty::Bytes) => ": read bytes as a number with as",
        (_, Ty::Num(NumKind::Typed(_)) | Ty::Array(..)) => {
            ": convert it with as"
        }
        _ => "",
    };
    r.error(
        line,
        &format!("{} can't be given the type {}{}", found, want, hint),
    );
}

impl fmt::Display for Assign {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let (Some(op), Source::Value(v)) = (self.op, &self.source) {
            if let [Piece::Binary(_, _, rhs, _)] = v.pieces.as_slice() {
                return write!(f, "{} {}= {};", self.target, op.symbol(), rhs);
            }
        }
        write!(f, "{}", self.target)?;
        match (&self.decl, self.ty) {
            (Some(container), _) => write!(f, ": {}", container.path)?,
            (None, Some(ty)) => write!(f, ": {}", ty)?,
            (None, None) => {}
        }
        write!(f, " = ")?;
        match &self.source {
            Source::Value(v) => write!(f, "{};", v),
            Source::Expect(e) => write!(f, "{}", e),
            Source::Match(m) => write!(f, "{}", m),
            Source::Loop(l) => write!(f, "{}", l),
            Source::Interact(i) => write!(f, "{}", i),
            Source::Call(c) => write!(f, "{};", c),
            Source::Env(name, _) => {
                write!(f, "env {};", crate::value::Quoted(name))
            }
            Source::Ask(secret, max, prompt) => {
                let keyword = match secret {
                    true => "expect_tty_secret",
                    false => "expect_tty",
                };
                write!(f, "{} {}", keyword, max)?;
                match prompt.pieces.is_empty() {
                    true => write!(f, ";"),
                    false => write!(f, "{};", prompt),
                }
            }
            Source::ConfigGet(name) => write!(f, "config {};", name),
            Source::Pattern(p) => write!(f, "pattern {};", p),
            Source::Pack(p) if self.decl.is_some() => {
                p.write_block(f)?;
                write!(f, ";")
            }
            Source::Pack(p) => write!(f, "{};", p),
            Source::Fields(_) => write!(f, "{{ ... }};"),
            Source::Unpack(u) => write!(f, "{};", u),
        }
    }
}

impl Cmd for Assign {
    /// A value stored in the name's own buffer, made before the run, as
    /// its longest length is known: a value, expect, match, call, line
    /// typed or setting; a loop, whose breaks answer for themselves; an
    /// environment variable; or a pattern, which is shared
    fn runs_without_allocating(&self) -> bool {
        match &self.source {
            Source::Value(_) => self.max_len.is_some(),
            Source::Expect(e) => {
                e.runs_without_allocating() && self.max_len.is_some()
            }
            Source::Match(m) => {
                m.runs_without_allocating() && self.max_len.is_some()
            }
            Source::Call(c) => c.bounded,
            Source::Ask(..) => self.max_len.is_some(),
            Source::Pack(_) | Source::Unpack(_) => self.max_len.is_some(),
            Source::Fields(_) => false,
            Source::Loop(_)
            | Source::Interact(_)
            | Source::Env(..)
            | Source::ConfigGet(_)
            | Source::Pattern(_) => true,
        }
    }

    fn blocks(&self) -> Vec<&Cmds> {
        match &self.source {
            Source::Match(m) => m.blocks(),
            Source::Loop(l) => l.blocks(),
            Source::Interact(i) => i.blocks(),
            _ => Vec::new(),
        }
    }

    fn execute(
        &self,
        expectb: &mut Expectb,
    ) -> Result<bool, ExpectbExecutorError> {
        let ended = self.execute_source(expectb)?;
        if let Some(ty) = &self.xtce_check {
            self.check_xtce_value(expectb, ty)?;
        }
        // A value of a container's type, but for one its fields built, is
        // checked to be one
        if let (Some(Type::Container(id)), false) =
            (self.store_ty, matches!(self.source, Source::Pack(_)))
        {
            self.check_container(expectb, id)?;
        }
        Ok(ended)
    }

    fn resolve(&mut self, r: &mut Resolver) {
        let line = self.target.line;
        if let Source::Fields(_) = self.source {
            r.error(
                line,
                "a block of fields gives a value of an XTCE container's type: \
                 write the type, as $v: /SC/Tlm/HK = { ... };",
            );
            return;
        }
        if let Some(decl) = &mut self.decl {
            if !r.has_xtce() && !decl.path.contains('/') {
                r.error(
                    line,
                    &format!(
                        "{} isn't a built-in type: u8 to u64, i8 to i64, f32, \
                         f64, bool, each wider than a byte with be or le, or \
                         bytes; an XTCE type needs an XTCE document",
                        decl.path
                    ),
                );
            } else {
                match r.xtce_decl(decl) {
                    Some(XtceDecl::Container) => {
                        self.ty = Some(Type::Container(decl.id));
                    }
                    // A parameter type is held as the type a parameter of
                    // it is, and its values are checked to be of it
                    Some(XtceDecl::ParameterType(t)) => {
                        self.ty = match t {
                            XtceType::Num(t) => Some(Type::Num(t)),
                            XtceType::Array(t, n) => Some(Type::Array(t, n)),
                            XtceType::Bytes(_) => Some(Type::Bytes),
                            XtceType::Aggregate(_) => None,
                        };
                        self.xtce_check = Some(decl.clone());
                    }
                    None => {}
                }
            }
        }
        // An assignment with no type to a name bound here updates its
        // binding; one with a type, or of a pattern, binds it anew
        let existing = match (&self.source, self.ty) {
            (Source::Pattern(_), _) | (_, Some(_)) => None,
            _ => r.find_value(&self.target),
        };
        // Only a type may hide a name bound in a block outside
        let how = match self.ty {
            Some(_) => BindHow::Typed,
            None => BindHow::Untyped,
        };
        let declared = match existing {
            Some(slot) => r.slot(slot).declared,
            None => self.ty,
        };
        if let Some(slot) = existing {
            self.xtce_check = r.xtce_ty(slot).cloned();
        }
        self.store_ty = declared;
        let container_ty = match declared {
            Some(Type::Container(id)) => Some(Ty::Container(id)),
            _ => None,
        };
        let mut vty = Ty::Bytes;
        let (ty, max_len) = match &mut self.source {
            Source::Value(v) => {
                let info = v.resolve(r);
                if let Some(want) = declared {
                    check_typed(r, info.ty, want, v.line);
                }
                // A constant is checked now: that it fits the type, and,
                // for an XTCE parameter type, that it is one of it
                if let Some(Type::Num(t)) = declared {
                    let n = constant_fitting(r, v, Some(t));
                    // The type is this assignment's own, or the one the
                    // name it updates was declared with
                    if let (Some(x), Some(n)) = (&self.xtce_check, n) {
                        r.check_xtce_constant(x, n, v.line);
                    }
                } else if declared.is_none() {
                    constant_fitting(r, v, None);
                }
                vty = stored_type(info.ty, declared);
                let len = match vty {
                    Ty::Num(NumKind::Typed(t)) => {
                        Some(Size::bytes(t.prim.size() as u64))
                    }
                    Ty::Array(Some(NumKind::Typed(t)), n) => {
                        Some(Size::bytes((t.prim.size() * n) as u64))
                    }
                    _ => info.len,
                };
                (NameType::Value, len)
            }
            Source::Expect(e) => {
                let len = e.resolve_expect(r, true);
                // What a container matches has the container's type
                if let (None, Some(id)) = (container_ty, e.container()) {
                    vty = Ty::Container(id);
                }
                (NameType::Value, len)
            }
            Source::Match(m) => {
                // The match binds the name once its patterns are
                // resolved, so that its clauses see it
                self.max_len =
                    m.resolve_match(r, Some(&mut self.target), existing, how);
                r.widen_slot_type(
                    self.target.slot,
                    container_ty.unwrap_or(Ty::Bytes),
                    existing.is_none(),
                );
                if existing.is_none() {
                    r.set_declared(self.target.slot, self.ty);
                }
                return;
            }
            Source::Loop(l) => {
                // The loop's breaks give the value, so its slot is made
                // first, and the name bound once the loop is resolved
                let slot = match existing {
                    Some(slot) => slot,
                    None => r.new_slot(NameType::Value, Some(Size::default())),
                };
                l.resolve_loop(r, Some(slot));
                match existing {
                    Some(slot) => self.target.slot = slot,
                    None => r.bind(&mut self.target, slot, how),
                }
                return;
            }
            Source::Interact(i) => {
                // As a loop: its breaks give the value
                let slot = match existing {
                    Some(slot) => slot,
                    None => r.new_slot(NameType::Value, Some(Size::default())),
                };
                i.resolve_interact(r, Some(slot));
                match existing {
                    Some(slot) => self.target.slot = slot,
                    None => r.bind(&mut self.target, slot, how),
                }
                return;
            }
            Source::Call(c) => {
                vty = Ty::Unknown;
                (NameType::Value, c.resolve(r))
            }
            Source::Env(_, bytes) => {
                (NameType::Value, Some(Size::bytes(bytes.len() as u64)))
            }
            Source::Ask(_, max, prompt) => {
                resolve_print(r, prompt);
                let max = match max {
                    Limit::Default => Some(Size::tty_max()),
                    Limit::Bytes(n) => Some(Size::bytes(*n)),
                    Limit::Unbounded => None,
                };
                if let Some(max) = max {
                    r.note_size(max, line);
                }
                (NameType::Value, max)
            }
            Source::Pack(p) => (NameType::Value, p.resolve_pack(r)),
            Source::Unpack(u) => (NameType::Value, u.resolve_unpack(r)),
            Source::Fields(_) => (NameType::Value, None),
            Source::ConfigGet(name) => {
                vty = Ty::Unknown;
                if name == "slow" || name == "human" {
                    r.error(
                        line,
                        &format!(
                            "config {} is an aggregate, which isn't a \
                             value: read one of its members, as config {}.{}",
                            name,
                            name,
                            if name == "slow" { "Bytes" } else { "Average" }
                        ),
                    );
                } else if !SETTINGS.contains(&name.as_str())
                    && !READ_ONLY_SETTINGS.contains(&name.as_str())
                    && !is_setting_member(name)
                {
                    r.error(line, &format!("no setting \"{}\"", name));
                }
                (NameType::Value, Some(Size::bytes(setting_max_len(name))))
            }
            Source::Pattern(p) => {
                let p = Arc::make_mut(p);
                p.resolve(r);
                let max = p.max_len(r);
                let insts = pattern_insts(r, p);
                self.max_len = max;
                r.bind_new(&mut self.target, NameType::Pattern, max, how);
                r.set_slot_insts(self.target.slot, insts);
                return;
            }
        };
        self.max_len = max_len;
        if let Some(ty) = container_ty {
            vty = ty;
        }
        match existing {
            Some(slot) => {
                self.target.slot = slot;
                r.widen_slot(slot, max_len);
                r.widen_slot_type(slot, vty, false);
            }
            None => {
                r.bind_new(&mut self.target, ty, max_len, how);
                r.set_slot_type(self.target.slot, vty);
                r.set_declared(self.target.slot, self.ty);
                r.set_xtce_ty(self.target.slot, self.xtce_check.clone());
            }
        }
    }

    fn match_sizing(&self) -> MatchSizing {
        match &self.source {
            Source::Expect(e) => e.match_sizing(),
            Source::Match(m) => m.match_sizing(),
            Source::Loop(l) => l.match_sizing(),
            Source::Interact(i) => i.match_sizing(),
            _ => MatchSizing::default(),
        }
    }
}

impl Assign {
    /// Work out the assignment's value and store it in the name's slot.
    ///
    /// # Arguments
    ///
    /// * `expectb` - The running script
    ///
    /// # Returns
    ///
    /// True if a loop's break or an exit was run.
    ///
    /// # Errors
    ///
    /// Returns an error if working out the value fails.
    fn execute_source(
        &self,
        expectb: &mut Expectb,
    ) -> Result<bool, ExpectbExecutorError> {
        let slot = self.target.slot;
        let value = match &self.source {
            // These store their value in the name's own buffer
            Source::Value(v) => {
                v.run_calls(expectb)?;
                v.store(expectb, slot, self.store_ty)?;
                return Ok(false);
            }
            Source::Expect(e) => {
                e.store(expectb, slot)?;
                return Ok(false);
            }
            Source::Match(m) => return m.run(expectb, Some(slot)),
            Source::Env(_, bytes) => {
                expectb.store_bytes(slot, BytesKind::Bytes, bytes);
                return Ok(false);
            }
            Source::Loop(l) => {
                l.execute(expectb)?;
                // The loop's break has bound its value
                return Ok(false);
            }
            Source::Interact(i) => {
                // Its break has bound its value, or it is none
                i.run(expectb)?;
                return Ok(false);
            }
            Source::Call(c) => {
                c.store_result(expectb, slot)?;
                return Ok(false);
            }
            Source::Ask(secret, max, prompt) => {
                prompt.check(expectb)?;
                let max = max.bytes(expectb.expect_tty_max());
                // The line is read into the scratch buffer, as the prompt
                // may show the name's own value
                let mut line = expectb.take_scratch();
                let result = crate::ask::expect_tty(
                    |out| prompt.write_to(expectb, out),
                    *secret,
                    max,
                    &mut line,
                );
                if result.is_ok() {
                    expectb.store_bytes(slot, BytesKind::Bytes, &line);
                }
                expectb.put_scratch(line);
                result?;
                return Ok(false);
            }
            Source::ConfigGet(name) => {
                if !expectb.store_setting(slot, name) {
                    return Err(ExpectbExecutorError::AtLine(
                        self.target.line,
                        format!("no setting \"{}\"", name),
                    ));
                }
                return Ok(false);
            }
            Source::Pattern(p) => Value::Pattern(Arc::clone(p)),
            Source::Pack(p) => {
                p.pack_into(expectb, slot)?;
                return Ok(false);
            }
            Source::Unpack(u) => {
                u.unpack_into(expectb, Some(slot))?;
                return Ok(false);
            }
            Source::Fields(_) => {
                unreachable!("internal error: a block of fields wasn't packed")
            }
        };
        expectb.set_value(self.target.slot, value);
        Ok(false)
    }
}

/// What expect_before or expect_after adds to each expect and match:
/// tries, and what to do on a timeout or at the end of the input.
#[derive(Clone)]
pub struct Extra {
    /// The tries
    tries: Vec<Try>,
    /// What to do on a timeout, if anything
    timeout: Option<Clause>,
    /// What to do at the end of the input, if anything
    eof: Option<Clause>,
    /// What to do if more comes than the command keeps, if anything
    overrun: Option<Clause>,
    /// True if a clause binds a name to what came, so it is kept
    keep: bool,
    /// The longest match of its tries, once resolved, if known
    max_len: Option<Size>,
    /// True if all its tries are anchored with `^`, once resolved
    anchored: bool,
}

impl Extra {
    /// Make what expect_before or expect_after adds.
    ///
    /// # Arguments
    ///
    /// * `tries`   - The tries
    /// * `timeout` - What to do on a timeout, if anything
    /// * `eof`     - What to do at the end of the input, if anything
    /// * `overrun` - What to do if more comes than the command keeps, if
    ///               anything
    ///
    /// # Returns
    ///
    /// What it adds.
    pub fn new(
        tries: Vec<Try>,
        timeout: Option<Clause>,
        eof: Option<Clause>,
        overrun: Option<Clause>,
    ) -> Extra {
        Extra {
            tries,
            timeout,
            eof,
            overrun,
            keep: false,
            max_len: Some(Size::default()),
            anchored: true,
        }
    }

    /// Give the clause for what cut a command short.
    ///
    /// # Arguments
    ///
    /// * `cut` - What cut it short: Timeout, Eof or Overrun
    ///
    /// # Returns
    ///
    /// The clause, if any.
    fn clause(&self, cut: BytesKind) -> Option<&Clause> {
        match cut {
            BytesKind::Eof => self.eof.as_ref(),
            BytesKind::Overrun => self.overrun.as_ref(),
            _ => self.timeout.as_ref(),
        }
    }
}

/// The clauses of a command that run when no try wins.
#[derive(Clone, Copy, Default)]
struct Ends<'a> {
    /// The clause for when nothing matched, or it was cut short and no
    /// clause below is for that
    otherwise: Option<&'a Clause>,
    /// The clause for a timeout, or the reads running out
    timeout: Option<&'a Clause>,
    /// The clause for the end of the input
    eof: Option<&'a Clause>,
    /// The clause for more coming than the command keeps
    overrun: Option<&'a Clause>,
    /// True if a clause binds a name to what came, so it must be kept
    keep: bool,
}

/// How matching with every clause went.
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
/// * `sizes`     - The longest match of the command's own tries, if
///                 known, and whether they are all anchored with `^`
///
/// # Returns
///
/// How it went.
///
/// # Errors
///
/// Returns an error if a read or a command fails, or expect continue.
#[allow(clippy::too_many_arguments)]
fn run_clauses(
    expectb: &mut Expectb,
    own: &[Try],
    program: &Option<Program>,
    ends: Ends,
    target: Option<usize>,
    options: &MatchOptions,
    sizes: (Option<Size>, bool),
) -> Result<Ran, ExpectbExecutorError> {
    let assigned = target.is_some();
    let (before, after) = match assigned {
        true => (None, None),
        false => expectb.extras(),
    };
    // Without expect_before and expect_after, the command's own program
    // is used as it is
    let extras = before.is_some() || after.is_some();
    let horns = Horns {
        before: before.as_deref().map_or(&[], |b| b.tries.as_slice()),
        own,
        after: after.as_deref().map_or(&[], |a| a.tries.as_slice()),
    };
    let compiled = match extras {
        false => program,
        true => &None,
    };
    // What came is kept when it is wanted: for a capture, the command's
    // value, or a name one of the command's clauses binds, or one of
    // expect_before's or expect_after's
    let capturing = assigned
        || ends.keep
        || before.as_deref().is_some_and(|b| b.keep)
        || after.as_deref().is_some_and(|a| a.keep)
        || (0..horns.len()).any(|i| horns.at(i).capture.is_some())
        // A container's match is checked to decode, so it is kept too
        || (0..horns.len()).any(|i| horns.at(i).pattern.container().is_some());
    // expect_before's and expect_after's tries are matched with the
    // command's own, so what is kept is for all of them
    let (mut max_len, mut anchored) = sizes;
    for extra in [&before, &after].into_iter().flatten() {
        max_len = resolve::most(max_len, extra.max_len);
        anchored = anchored && extra.anchored;
    }
    let keep = options.keep(expectb, max_len, anchored);
    if capturing {
        expectb.start_capture(keep);
    }
    let outcome = match_with(
        expectb,
        compiled,
        horns.len(),
        |i| &horns.at(i).pattern,
        options,
        keep,
    );
    if capturing {
        expectb.end_capture();
    }
    let outcome = outcome?;
    // A try of an XTCE container wins only if what it matched decodes as
    // the container: a packet whose CRC is wrong matches the pattern but
    // isn't one. Its bytes are taken, and it is as if nothing matched,
    // so otherwise runs with them
    let mut winner = outcome.winner;
    let mut cut_short = outcome.cut_short;
    if let Some(horn) = winner {
        match settle(
            expectb,
            &horns.at(horn).pattern,
            options.line,
            options.peek,
        )? {
            Settled::Kept => {}
            Settled::Lost => winner = None,
            Settled::Cut => (winner, cut_short) = (None, true),
        }
    }
    let outcome = Outcome { winner, cut_short };
    let kind = match winner {
        Some(_) => BytesKind::Bytes,
        None => unmatched_kind(expectb, &outcome),
    };
    // The value goes in its name before any clause runs, as what was
    // captured may change once another command matches
    if let Some(slot) = target {
        expectb.store_capture(slot, kind);
    }

    if let Some(horn) = winner {
        let one_try = horns.at(horn);
        if let Some(name) = &one_try.capture {
            expectb.store_capture(name.slot, BytesKind::Bytes);
        }
        let left = one_try.cmds.execute(expectb)?;
        return Ok(Ran::Done(left));
    }

    let stopped = outcome.cut_short;
    // The command's own timeout, eof or overrun clause, for what cut it
    // short
    let own_end = match (stopped, kind) {
        (false, _) => None,
        (true, BytesKind::Eof) => ends.eof,
        (true, BytesKind::Overrun) => ends.overrun,
        (true, _) => ends.timeout,
    };
    // An assigned match runs otherwise only when nothing matched; a
    // timeout or the end of input is its value, after its own clause for
    // it, if it has one
    if assigned && stopped {
        let left = match own_end {
            Some(clause) => clause.execute(expectb, kind)?,
            None => false,
        };
        return Ok(Ran::Done(left));
    }
    // As in expect(1): expect_before's clause, then the command's own
    // timeout or eof, its otherwise, then expect_after's clause
    let handler = before
        .as_deref()
        .filter(|_| stopped)
        .and_then(|b| b.clause(kind))
        .or(own_end)
        .or(ends.otherwise)
        .or_else(|| {
            after
                .as_deref()
                .filter(|_| stopped)
                .and_then(|a| a.clause(kind))
        });
    match handler {
        Some(clause) => {
            let left = clause.execute(expectb, kind)?;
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
    /// What it adds, shared with the running script, which holds it while
    /// it applies, or None if it adds nothing
    extra: Option<Arc<Extra>>,
    /// The line it is on
    line: usize,
    /// True once resolved if its tries compile into a program of known
    /// size, their captures have longest lengths and, if a clause calls
    /// received(), so do their matches
    bounded: bool,
}

impl ExpectExtra {
    /// Make the statement.
    ///
    /// # Arguments
    ///
    /// * `after` - True for expect_after, false for expect_before
    /// * `extra` - What it adds
    /// * `line`  - The line it is on
    ///
    /// # Returns
    ///
    /// The statement.
    pub fn new(after: bool, extra: Extra, line: usize) -> ExpectExtra {
        let empty = extra.tries.is_empty()
            && extra.timeout.is_none()
            && extra.eof.is_none()
            && extra.overrun.is_none();
        ExpectExtra {
            after,
            extra: (!empty).then(|| Arc::new(extra)),
            line,
            bounded: false,
        }
    }
}

impl fmt::Display for ExpectExtra {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let keyword = match self.after {
            true => "expect_after",
            false => "expect_before",
        };
        write!(f, "{} {{", keyword)?;
        if let Some(extra) = &self.extra {
            for one_try in &extra.tries {
                write!(f, " {}", one_try)?;
            }
            if let Some(clause) = &extra.timeout {
                write!(f, " timeout{}", clause)?;
            }
            if let Some(clause) = &extra.eof {
                write!(f, " eof{}", clause)?;
            }
            if let Some(clause) = &extra.overrun {
                write!(f, " overrun{}", clause)?;
            }
        }
        write!(f, " }}")
    }
}

impl Cmd for ExpectExtra {
    /// Sharing what it adds copies nothing; the commands it adds to match
    /// with its tries in room made before the run
    fn runs_without_allocating(&self) -> bool {
        self.extra.is_none() || self.bounded
    }

    fn blocks(&self) -> Vec<&Cmds> {
        let mut blocks = Vec::new();
        if let Some(extra) = &self.extra {
            blocks.extend(extra.tries.iter().map(|t| &t.cmds));
            blocks.extend(
                [&extra.timeout, &extra.eof, &extra.overrun]
                    .into_iter()
                    .flatten()
                    .map(|c| &c.cmds),
            );
        }
        blocks
    }

    fn execute(
        &self,
        expectb: &mut Expectb,
    ) -> Result<bool, ExpectbExecutorError> {
        expectb.set_extra(self.after, self.extra.clone());
        Ok(false)
    }

    fn match_sizing(&self) -> MatchSizing {
        let mut sizing = MatchSizing::default();
        for block in self.blocks() {
            sizing.combine(&block.match_sizing());
        }
        sizing
    }

    fn resolve(&mut self, r: &mut Resolver) {
        let Some(extra) = &mut self.extra else {
            return;
        };
        let extra = Arc::get_mut(extra)
            .expect("internal error: expect_before is shared while parsing");
        for one_try in &mut extra.tries {
            one_try.pattern.resolve(r);
            one_try.pattern.check_varying(r);
        }
        let insts = horns_insts(r, extra.tries.iter().map(|t| &t.pattern));
        let max_len = tries_max_len(r, &extra.tries);
        extra.max_len = max_len;
        extra.anchored = extra.tries.iter().all(|t| t.pattern.anchored());
        // What its clauses' names keep is what the command it is added to
        // keeps, which keeps to the default
        let (_, window) = Limit::Default.sizes(max_len, extra.anchored);
        for one_try in &mut extra.tries {
            one_try.resolve_body(r, Limit::Default);
        }
        for clause in [&mut extra.timeout, &mut extra.eof, &mut extra.overrun]
            .into_iter()
            .flatten()
        {
            clause.to_default = true;
            clause.resolve(r, Some(Size::match_max()));
        }
        extra.keep = [&extra.timeout, &extra.eof, &extra.overrun]
            .into_iter()
            .flatten()
            .any(|c| c.name.is_some())
            || extra.tries.iter().any(|t| t.capture.is_some());
        self.bounded = insts.is_some() && extra.tries.iter().all(Try::bounded);
        r.note_extra(
            self.after,
            insts.unwrap_or_default(),
            extra.tries.len() as u64,
            self.line,
        );
        r.note_capture(window, true, self.line, extra.keep);
        if extra.keep {
            r.note_extras_keep(self.line);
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

/// Set an XTCE parameter's current value from a value worked out in the
/// script: a number given the parameter's type, or bytes joined.
///
/// # Arguments
///
/// * `expectb` - The running script
/// * `target`  - The parameter, resolved
/// * `value`   - The value
///
/// # Errors
///
/// Returns an error if the value doesn't fit the parameter, or working it
/// out fails.
fn set_xtce(
    expectb: &mut Expectb,
    target: &XtceRef,
    value: &ValueExpr,
) -> Result<(), ExpectbExecutorError> {
    value.run_calls(expectb)?;
    let failed = |m: String| {
        ExpectbExecutorError::AtLine(target.line, format!("{}: {}", target, m))
    };
    match target.ty.expect("internal error: XTCE name not resolved") {
        XtceType::Num(t) => {
            let n = value.number(expectb)?.fit(t).map_err(failed)?;
            let mut xtce = expectb.take_xtce(target.line)?;
            let result = xtce.set(target.id, XtceValue::Num(n));
            expectb.put_xtce(xtce);
            // The message ends the run, so making it may allocate
            result.map_err(|e| failed(e.to_string()))
        }
        XtceType::Bytes(_) => {
            let mut scratch = expectb.take_scratch();
            let joined = value.join_into(expectb, &mut scratch);
            let result = joined.and_then(|_| {
                let mut xtce = expectb.take_xtce(target.line)?;
                let set = xtce.set(target.id, XtceValue::Bytes(&scratch));
                expectb.put_xtce(xtce);
                set.map_err(|e| failed(e.to_string()))
            });
            expectb.put_scratch(scratch);
            result
        }
        // An array is set element by element, from an array of at most as
        // many, those past its end left with no value, which ends an array
        // whose count varies there
        XtceType::Array(t, n) => {
            let mut xtce = expectb.take_xtce(target.line)?;
            let fewer = xtce.count_varies(target.id);
            let result = value.each_element(expectb, n, fewer, |i, num| {
                let element = target.elements[i];
                match num {
                    Some(num) => xtce.set(element, XtceValue::Num(num.fit(t)?)),
                    None => xtce.clear(element),
                }
                .map_err(|e| e.to_string())
            });
            expectb.put_xtce(xtce);
            result.map_err(|e| match e {
                ExpectbExecutorError::AtLine(_, m) => failed(m),
                e => e,
            })
        }
        XtceType::Aggregate(_) => {
            unreachable!("internal error: an aggregate is set by its members")
        }
    }
}

/// Work out, when the script is parsed, a value assigned to something,
/// if it is a constant number, reporting one that overflows the type it
/// is given, or whose arithmetic overflows, as it would be when the
/// script ran; one worked out from what isn't known until then can't be.
///
/// # Arguments
///
/// * `r`     - The resolver
/// * `value` - The value
/// * `t`     - The number type it is given, or None for none, when an
///             integer written without a type is held as an i64
///
/// # Returns
///
/// The constant, as the type, or None if it isn't a constant, or doesn't
/// fit the type.
fn constant_fitting(
    r: &mut Resolver,
    value: &ValueExpr,
    t: Option<crate::expr::NumType>,
) -> Option<crate::expr::Num> {
    use crate::expr::{NumType, Prim};
    let [piece] = value.pieces.as_slice() else {
        return None;
    };
    let overflow = |r: &mut Resolver, m: String| {
        r.error(
            value.line,
            &format!(
                "{}; this overflow was found as the script was parsed, but \
                 not every overflow can be, so others are errors only when \
                 the script runs",
                m
            ),
        )
    };
    match piece.constant_or_why(&|_| None) {
        // An integer written without a type is given the type, if it fits;
        // a number of another type is reported by check_typed()
        Ok(n) if n.kind == NumKind::Int => {
            let held = t.unwrap_or(NumType::plain(Prim::I64));
            match n.within(held) {
                Ok(()) => n.fit(held).ok(),
                Err(m) => {
                    overflow(r, m);
                    None
                }
            }
        }
        Ok(n) => match t {
            Some(t) => n.fit(t).ok(),
            None => Some(n),
        },
        Err(ConstError::Overflow(m)) => {
            overflow(r, m);
            None
        }
        // Another failure is reported as it was: by check_typed(), or when
        // the script runs
        Err(ConstError::Failed(_) | ConstError::NotConstant(_)) => None,
    }
}

/// Resolve the parameter and the value of a setting of an XTCE parameter,
/// reporting a value known not to fit its type.
///
/// # Arguments
///
/// * `r`      - The resolver
/// * `target` - The parameter, resolved already
/// * `value`  - The value
fn resolve_xtce_value(
    r: &mut Resolver,
    target: &XtceRef,
    value: &mut ValueExpr,
) {
    let info = match target.ty {
        Some(XtceType::Bytes(_)) => {
            let len = value.resolve_bytes(r);
            if let Some(len) = len {
                r.note_scratch(len);
            }
            return;
        }
        Some(XtceType::Aggregate(_)) => {
            r.error(
                value.line,
                &format!(
                    "{} is an aggregate, which is set by its members, as \
                     {} = {{ x = ...; y = ...; }};",
                    target, target
                ),
            );
            value.resolve(r);
            return;
        }
        _ => value.resolve(r),
    };
    match target.ty {
        Some(XtceType::Num(t)) => {
            check_typed(r, info.ty, Type::Num(t), value.line);
            constant_fitting(r, value, Some(t));
        }
        // An array whose count varies may be given fewer elements
        Some(XtceType::Array(t, n)) => match info.ty {
            Ty::Array(_, m)
                if m > n || (m < n && !r.xtce_count_varies(target)) =>
            {
                r.error(
                    value.line,
                    &format!(
                        "{} is a [{}; {}], so can't be given an array of {}",
                        target, t, n, m
                    ),
                )
            }
            _ => check_typed(r, info.ty, Type::Array(t, n), value.line),
        },
        _ => {}
    }
}

/// `${/SC/Tlm/Temp} = value;`: set an XTCE parameter's current value.
#[derive(Clone, Debug)]
pub struct XtceSet {
    /// Each parameter set, with its value: one, or the members of an
    /// aggregate set whole, as `${/A} = { x = 1; y = 2; };`
    sets: Vec<(XtceRef, ValueExpr)>,
}

impl XtceSet {
    /// Make a setting of an XTCE parameter.
    ///
    /// # Arguments
    ///
    /// * `target` - The parameter
    /// * `value`  - Its value
    ///
    /// # Returns
    ///
    /// The command.
    pub fn new(target: XtceRef, value: ValueExpr) -> XtceSet {
        XtceSet {
            sets: vec![(target, value)],
        }
    }

    /// Make a setting of an XTCE aggregate's members.
    ///
    /// # Arguments
    ///
    /// * `target`  - The aggregate
    /// * `members` - Each member, by its name in the aggregate, and its
    ///               value
    ///
    /// # Returns
    ///
    /// The command.
    pub fn members(
        target: XtceRef,
        members: Vec<(XtceRef, ValueExpr)>,
    ) -> XtceSet {
        let sets = members
            .into_iter()
            .map(|(m, v)| {
                let path = format!("{}.{}", target.path, m.path);
                (XtceRef::new(&path, m.line), v)
            })
            .collect();
        XtceSet { sets }
    }
}

impl fmt::Display for XtceSet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, (target, value)) in self.sets.iter().enumerate() {
            if i > 0 {
                write!(f, " ")?;
            }
            write!(f, "{} = {};", target, value)?;
        }
        Ok(())
    }
}

impl Cmd for XtceSet {
    /// The XTCE holds the value, in room of its own
    fn runs_without_allocating(&self) -> bool {
        true
    }

    fn execute(
        &self,
        expectb: &mut Expectb,
    ) -> Result<bool, ExpectbExecutorError> {
        for (target, value) in &self.sets {
            set_xtce(expectb, target, value)?;
        }
        Ok(false)
    }

    fn resolve(&mut self, r: &mut Resolver) {
        for (target, value) in &mut self.sets {
            if r.xtce_parameter(target).is_some() {
                resolve_xtce_value(r, target, value);
            } else {
                value.resolve(r);
            }
        }
    }
}

/// `pack ${container} { name = value; ... }`: pack an XTCE container from
/// its parameters' current values, after setting those the block gives.
#[derive(Clone, Debug)]
pub struct Pack {
    /// The container
    container: XtceRef,
    /// The entries the block sets, each with its value
    entries: Vec<(XtceRef, ValueExpr)>,
    /// Whether the block is written
    block: bool,
}

impl Pack {
    /// Make a packing of a container.
    ///
    /// # Arguments
    ///
    /// * `container` - The container
    /// * `entries`   - The entries the block sets, each with its value, or
    ///                 None for no block
    ///
    /// # Returns
    ///
    /// The packing.
    pub fn new(
        container: XtceRef,
        entries: Option<Vec<(XtceRef, ValueExpr)>>,
    ) -> Pack {
        Pack {
            container,
            block: entries.is_some(),
            entries: entries.unwrap_or_default(),
        }
    }

    /// Resolve the container and the block's entries.
    ///
    /// # Arguments
    ///
    /// * `r` - The resolver
    ///
    /// # Returns
    ///
    /// The most bytes it packs into, if that is known.
    fn resolve_pack(&mut self, r: &mut Resolver) -> Option<Size> {
        let max = r.xtce_container(&mut self.container);
        for (name, value) in &mut self.entries {
            match max.is_some() && r.xtce_entry(&self.container, name).is_some()
            {
                true => resolve_xtce_value(r, name, value),
                false => {
                    value.resolve(r);
                }
            }
        }
        let max = max.flatten().map(|n| Size::bytes(n as u64));
        if let Some(max) = max {
            r.note_scratch(max);
        }
        max
    }

    /// Set the block's entries, then pack the container into a slot.
    ///
    /// # Arguments
    ///
    /// * `expectb` - The running script
    /// * `slot`    - The slot
    ///
    /// # Errors
    ///
    /// Returns an error if a value doesn't fit, or the container can't be
    /// packed.
    fn pack_into(
        &self,
        expectb: &mut Expectb,
        slot: usize,
    ) -> Result<(), ExpectbExecutorError> {
        for (name, value) in &self.entries {
            set_xtce(expectb, name, value)?;
        }
        let line = self.container.line;
        let mut xtce = expectb.take_xtce(line)?;
        let mut scratch = expectb.take_scratch();
        let packed = xtce.pack(self.container.id, &mut scratch);
        expectb.put_xtce(xtce);
        if packed.is_ok() {
            expectb.store_bytes(slot, BytesKind::Bytes, &scratch);
        }
        expectb.put_scratch(scratch);
        packed.map_err(|m| {
            ExpectbExecutorError::AtLine(
                line,
                format!("{} can't be packed: {}", self.container, m),
            )
        })
    }
}

impl Pack {
    /// Write the block of fields, as a value of the container's type is
    /// written: `{ Field = value; ... }`.
    ///
    /// # Arguments
    ///
    /// * `f` - Where to write
    ///
    /// # Errors
    ///
    /// Returns an error if the writing fails.
    fn write_block(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{{")?;
        for (name, value) in &self.entries {
            write!(f, " {} = {};", name.path, value)?;
        }
        write!(f, " }}")
    }
}

impl fmt::Display for Pack {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "pack {}", self.container)?;
        if self.block {
            write!(f, " {{")?;
            for (name, value) in &self.entries {
                write!(f, " {} = {};", name.path, value)?;
            }
            write!(f, " }}")?;
        }
        Ok(())
    }
}

/// `unpack ${container} value;`: unpack bytes as an XTCE container,
/// setting its parameters' current values if they decode.
#[derive(Clone, Debug)]
pub struct Unpack {
    /// The container
    container: XtceRef,
    /// The bytes
    value: ValueExpr,
}

impl Unpack {
    /// Make an unpacking.
    ///
    /// # Arguments
    ///
    /// * `container` - The container
    /// * `value`     - The bytes
    ///
    /// # Returns
    ///
    /// The unpacking.
    pub fn new(container: XtceRef, value: ValueExpr) -> Unpack {
        Unpack { container, value }
    }

    /// Resolve the container and the bytes.
    ///
    /// # Arguments
    ///
    /// * `r` - The resolver
    ///
    /// # Returns
    ///
    /// The longest the bytes can be, if that is known.
    fn resolve_unpack(&mut self, r: &mut Resolver) -> Option<Size> {
        r.xtce_container(&mut self.container);
        let len = self.value.resolve_bytes(r);
        if let Some(len) = len {
            r.note_scratch(len);
        }
        len
    }

    /// Unpack the bytes, and store them in a slot: of kind bytes if they
    /// decode, and nomatch if they don't.
    ///
    /// # Arguments
    ///
    /// * `expectb` - The running script
    /// * `slot`    - The slot, or None for a bare unpack, which fails if
    ///               the bytes don't decode
    ///
    /// # Errors
    ///
    /// Returns an error if working out the bytes fails, or, for a bare
    /// unpack, if they don't decode.
    fn unpack_into(
        &self,
        expectb: &mut Expectb,
        slot: Option<usize>,
    ) -> Result<(), ExpectbExecutorError> {
        self.value.run_calls(expectb)?;
        let line = self.container.line;
        let mut scratch = expectb.take_scratch();
        let result =
            self.value.join_into(expectb, &mut scratch).and_then(|_| {
                let mut xtce = expectb.take_xtce(line)?;
                let unpacked = xtce.unpack(self.container.id, &scratch);
                expectb.put_xtce(xtce);
                Ok(unpacked)
            });
        let outcome = match result {
            Err(e) => Err(e),
            Ok(unpacked) => {
                match (slot, &unpacked) {
                    (Some(slot), Ok(())) => {
                        expectb.store_bytes(slot, BytesKind::Bytes, &scratch)
                    }
                    (Some(slot), Err(_)) => {
                        expectb.store_bytes(slot, BytesKind::NoMatch, &scratch)
                    }
                    (None, _) => {}
                }
                match (slot, unpacked) {
                    (None, Err(m)) => Err(ExpectbExecutorError::AtLine(
                        line,
                        format!("the bytes aren't a {}: {}", self.container, m),
                    )),
                    _ => Ok(()),
                }
            }
        };
        expectb.put_scratch(scratch);
        outcome
    }
}

impl fmt::Display for Unpack {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "unpack {} {}", self.container, self.value)
    }
}

impl fmt::Display for UnpackCmd {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{};", self.0)
    }
}

/// A bare `unpack ...;`, which ends the script if the bytes don't decode.
#[derive(Clone, Debug)]
pub struct UnpackCmd(pub Unpack);

impl Cmd for UnpackCmd {
    fn runs_without_allocating(&self) -> bool {
        true
    }

    fn execute(
        &self,
        expectb: &mut Expectb,
    ) -> Result<bool, ExpectbExecutorError> {
        self.0.unpack_into(expectb, None)?;
        Ok(false)
    }

    fn resolve(&mut self, r: &mut Resolver) {
        self.0.resolve_unpack(r);
    }
}

/// `space_system ${path} { ... }`: commands whose relative XTCE paths are
/// taken from a SpaceSystem.
#[derive(Clone)]
pub struct SpaceSystem {
    /// The SpaceSystem
    space: XtceRef,
    /// The commands
    cmds: Cmds,
}

impl SpaceSystem {
    /// Make a block of commands in a SpaceSystem.
    ///
    /// # Arguments
    ///
    /// * `space` - The SpaceSystem
    /// * `cmds`  - The commands
    ///
    /// # Returns
    ///
    /// The command.
    pub fn new(space: XtceRef, cmds: Cmds) -> SpaceSystem {
        SpaceSystem { space, cmds }
    }
}

impl fmt::Display for SpaceSystem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "space_system {} ", self.space)?;
        fmt_block(f, &self.cmds)
    }
}

impl Cmd for SpaceSystem {
    fn runs_without_allocating(&self) -> bool {
        true
    }

    fn blocks(&self) -> Vec<&Cmds> {
        vec![&self.cmds]
    }

    fn execute(
        &self,
        expectb: &mut Expectb,
    ) -> Result<bool, ExpectbExecutorError> {
        self.cmds.execute(expectb)
    }

    fn resolve(&mut self, r: &mut Resolver) {
        let entered = r.enter_space_system(&mut self.space);
        resolve_block(r, &mut self.cmds);
        if entered {
            r.leave_space_system();
        }
    }

    fn match_sizing(&self) -> MatchSizing {
        self.cmds.match_sizing()
    }
}
