//! Resolving names once a script is parsed: each binding gets a slot of
//! its own, each use of a name is found in the blocks around it, and each
//! call is checked against the table of functions. A name used where it
//! isn't bound, or a call of an unknown function, is a parse error.

use crate::functions::{ArgKind, CrcParams, Functions};
use crate::value::{NameRef, NameType};

/// What the resolver knows of a slot.
#[derive(Clone, Copy, Debug)]
pub struct SlotInfo {
    /// What it holds
    pub ty: NameType,
    /// The longest value it can hold, in bytes, if that is known
    pub max_len: Option<u64>,
}

/// A function as a call finds it: in the table, or declared by the script.
#[derive(Clone, Debug)]
pub enum FunctionRef {
    /// A function in the table, by name
    Table(String),
    /// A CRC the script declares
    Crc(CrcParams),
}

/// What to do when a name is bound in a block inside one where it is
/// already bound, overriding it there, which is allowed.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Overrides {
    /// Say nothing
    #[default]
    Allow,
    /// Give a warning
    Warn,
    /// Make it an error, so the script doesn't compile
    Error,
}

/// A name bound in a block.
struct Binding {
    /// The name, without its `$`
    name: String,
    /// The slot it is bound to
    slot: usize,
    /// The line it is bound on, or 0 if it is from the variable list
    line: usize,
}

/// The state of resolving a script's names.
pub struct Resolver<'f> {
    /// The names bound in each block around the current command,
    /// innermost last
    frames: Vec<Vec<Binding>>,
    /// The CRCs declared in each block, as frames does for names
    crcs: Vec<Vec<(String, CrcParams)>>,
    /// Every slot, by number
    slots: Vec<SlotInfo>,
    /// For each loop around the current command, innermost last, the slot
    /// its value goes in if it is assigned
    loops: Vec<Option<usize>>,
    /// The functions a script may call
    functions: &'f Functions,
    /// The errors found, each with its line
    errors: Vec<String>,
    /// What to do when a name overrides one bound outside its block
    overrides: Overrides,
    /// The warnings given, each with its line
    warnings: Vec<String>,
    /// The most bytes a command joins in the scratch buffer, as a send of
    /// several pieces does
    scratch_size: u64,
    /// The number of calls of received() with no argument found, which
    /// want what an expect or match took in
    received_calls: usize,
    /// The control actions found: each one's I/O types, action and line
    controls: Vec<(Vec<String>, String, usize)>,
    /// How many clauses of expect, match, expect_before or expect_after
    /// enclose the current command, where expect continue may be used
    clauses: usize,
}

impl<'f> Resolver<'f> {
    /// Make a resolver for a script, with one block, the script's own.
    ///
    /// # Arguments
    ///
    /// * `functions` - The functions the script may call
    /// * `overrides` - What to do when a name overrides one bound outside
    ///                 its block
    ///
    /// # Returns
    ///
    /// The resolver.
    pub fn new(functions: &'f Functions, overrides: Overrides) -> Resolver<'f> {
        Resolver {
            frames: vec![Vec::new()],
            crcs: vec![Vec::new()],
            slots: Vec::new(),
            loops: Vec::new(),
            functions,
            errors: Vec::new(),
            overrides,
            warnings: Vec::new(),
            controls: Vec::new(),
            received_calls: 0,
            scratch_size: 0,
            clauses: 0,
        }
    }

    /// Start a block.
    pub fn push(&mut self) {
        self.frames.push(Vec::new());
        self.crcs.push(Vec::new());
    }

    /// End a block: its names and CRCs go out of scope.
    pub fn pop(&mut self) {
        self.frames.pop();
        self.crcs.pop();
    }

    /// Make a slot that no name is bound to yet.
    ///
    /// # Arguments
    ///
    /// * `ty`      - What it holds
    /// * `max_len` - The longest value it can hold, if known
    ///
    /// # Returns
    ///
    /// The slot.
    pub fn new_slot(&mut self, ty: NameType, max_len: Option<u64>) -> usize {
        self.slots.push(SlotInfo { ty, max_len });
        self.slots.len() - 1
    }

    /// Bind a name to a slot, in the current block. Binding a name that is
    /// already bound replaces it from here on; if it is bound in a block
    /// outside this one, it overrides it until this block ends, and is
    /// reported as the overrides setting says.
    ///
    /// # Arguments
    ///
    /// * `name` - The name being bound, whose slot is set
    /// * `slot` - The slot
    pub fn bind(&mut self, name: &mut NameRef, slot: usize) {
        name.slot = slot;
        if self.overrides != Overrides::Allow {
            self.check_override(name);
        }
        self.frames
            .last_mut()
            .expect("internal error: no block")
            .push(Binding {
                name: name.name.clone(),
                slot,
                line: name.line,
            });
    }

    /// Report a binding that overrides a name bound in a block outside
    /// the current one, as the overrides setting says.
    ///
    /// # Arguments
    ///
    /// * `name` - The name being bound
    fn check_override(&mut self, name: &NameRef) {
        let (_, outer) =
            self.frames.split_last().expect("internal error: no block");
        if self
            .frames
            .last()
            .is_some_and(|f| f.iter().any(|b| b.name == name.name))
        {
            // Already bound in this block, so it was reported then
            return;
        }
        let found = outer
            .iter()
            .rev()
            .find_map(|frame| frame.iter().rev().find(|b| b.name == name.name));
        let line = match found {
            Some(binding) => binding.line,
            None => return,
        };
        let message = match line {
            0 => format!("{} overrides the variable given to the script", name),
            line => {
                format!("{} overrides the one bound on line {}", name, line)
            }
        };
        match self.overrides {
            Overrides::Allow => {}
            Overrides::Warn => self.warn(name.line, &message),
            Overrides::Error => self.error(name.line, &message),
        }
    }

    /// Bind a name to a new slot.
    ///
    /// # Arguments
    ///
    /// * `name`    - The name being bound
    /// * `ty`      - What it holds
    /// * `max_len` - The longest value it can hold, if known
    pub fn bind_new(
        &mut self,
        name: &mut NameRef,
        ty: NameType,
        max_len: Option<u64>,
    ) {
        let slot = self.new_slot(ty, max_len);
        self.bind(name, slot);
    }

    /// Find the slot a name is bound to, innermost first, and set it in
    /// the use.
    ///
    /// # Arguments
    ///
    /// * `name` - The use of the name
    ///
    /// # Returns
    ///
    /// What the slot holds, or None, with an error recorded, if the name
    /// isn't bound here.
    pub fn lookup(&mut self, name: &mut NameRef) -> Option<SlotInfo> {
        for frame in self.frames.iter().rev() {
            if let Some(binding) =
                frame.iter().rev().find(|b| b.name == name.name)
            {
                name.slot = binding.slot;
                return Some(self.slots[binding.slot]);
            }
        }
        self.error(name.line, &format!("{} isn't bound here", name));
        None
    }

    /// Find the slot of a name whose value is wanted, as bytes or another
    /// value, not as a pattern.
    ///
    /// # Arguments
    ///
    /// * `name` - The use of the name
    ///
    /// # Returns
    ///
    /// What the slot holds, or None, with an error recorded, if the name
    /// isn't bound or holds a pattern.
    pub fn lookup_value(&mut self, name: &mut NameRef) -> Option<SlotInfo> {
        let info = self.lookup(name)?;
        if info.ty == NameType::Pattern {
            self.error(
                name.line,
                &format!(
                    "{} holds a pattern, which can only be used in a pattern",
                    name
                ),
            );
            return None;
        }
        Some(info)
    }

    /// Give what the resolver knows of a slot.
    ///
    /// # Arguments
    ///
    /// * `slot` - The slot
    ///
    /// # Returns
    ///
    /// What it knows.
    pub fn slot(&self, slot: usize) -> SlotInfo {
        self.slots[slot]
    }

    /// Give the longest value each slot can hold, if that is known; none
    /// for a slot that holds a pattern.
    ///
    /// # Returns
    ///
    /// The sizes, by slot.
    pub fn slot_sizes(&self) -> Vec<Option<u64>> {
        self.slots
            .iter()
            .map(|s| match s.ty {
                NameType::Value => s.max_len,
                NameType::Pattern => None,
            })
            .collect()
    }

    /// Give the number of slots.
    ///
    /// # Returns
    ///
    /// The number.
    pub fn slot_count(&self) -> usize {
        self.slots.len()
    }

    /// Enter the commands of a clause, where expect continue may be used.
    pub fn enter_clause(&mut self) {
        self.clauses += 1;
    }

    /// Leave the commands of a clause.
    pub fn leave_clause(&mut self) {
        self.clauses -= 1;
    }

    /// Say whether the current command is in a clause's commands.
    ///
    /// # Returns
    ///
    /// True if expect continue may be used here.
    pub fn in_clause(&self) -> bool {
        self.clauses > 0
    }

    /// Enter a loop.
    ///
    /// # Arguments
    ///
    /// * `slot` - The slot its value goes in, if it is assigned
    pub fn enter_loop(&mut self, slot: Option<usize>) {
        self.loops.push(slot);
    }

    /// Leave a loop.
    pub fn leave_loop(&mut self) {
        self.loops.pop();
    }

    /// Give the innermost loop around the current command.
    ///
    /// # Returns
    ///
    /// None if there is no loop; otherwise Some of the slot its value goes
    /// in, if it is assigned.
    pub fn innermost_loop(&self) -> Option<Option<usize>> {
        self.loops.last().copied()
    }

    /// Declare a CRC in the current block.
    ///
    /// # Arguments
    ///
    /// * `name`   - Its name
    /// * `line`   - The line of the declaration
    /// * `params` - Its parameters
    pub fn declare_crc(&mut self, name: &str, line: usize, params: CrcParams) {
        if self.functions.get(name).is_some() || Functions::is_keyword(name) {
            self.error(
                line,
                &format!(
                    "a CRC can't be called \"{}\", which is a built-in \
                     function or a keyword",
                    name
                ),
            );
            return;
        }
        self.crcs
            .last_mut()
            .expect("internal error: no block")
            .push((name.to_string(), params));
    }

    /// Find the function a call names, and check the call's arguments
    /// against it.
    ///
    /// # Arguments
    ///
    /// * `name`  - The function's name
    /// * `line`  - The line of the call
    /// * `kinds` - The kinds of the arguments given
    ///
    /// # Returns
    ///
    /// The function and the longest result it gives, if known; or None,
    /// with an error recorded, if it is unknown or the arguments are
    /// wrong.
    pub fn function(
        &mut self,
        name: &str,
        line: usize,
        kinds: &[ArgKind],
    ) -> Option<(FunctionRef, Option<u64>)> {
        if name == "received" && kinds.is_empty() {
            self.received_calls += 1;
        }
        let declared = self
            .crcs
            .iter()
            .rev()
            .find_map(|frame| frame.iter().rev().find(|(n, _)| n == name))
            .map(|(_, params)| *params);
        let (want, min, function, max_len) = match declared {
            Some(params) => (
                vec![ArgKind::Value, ArgKind::Word],
                2,
                FunctionRef::Crc(params),
                Some(params.bytes() as u64),
            ),
            None => match self.functions.get(name) {
                Some(f) => (
                    f.args.clone(),
                    f.min_args,
                    FunctionRef::Table(name.to_string()),
                    f.max_len.map(|n| n as u64),
                ),
                None => {
                    self.error(line, &format!("unknown function \"{}\"", name));
                    return None;
                }
            },
        };
        if kinds.len() < min || kinds.len() > want.len() {
            let count = if min == want.len() {
                min.to_string()
            } else {
                format!("{} to {}", min, want.len())
            };
            self.error(
                line,
                &format!(
                    "{} takes {} arguments, not {}",
                    name,
                    count,
                    kinds.len()
                ),
            );
            return None;
        }
        for (i, (given, wanted)) in kinds.iter().zip(&want).enumerate() {
            if given != wanted {
                let what = match wanted {
                    ArgKind::Value => "a value",
                    ArgKind::Word => "a word, such as be or le",
                };
                self.error(
                    line,
                    &format!("argument {} of {} must be {}", i + 1, name, what),
                );
                return None;
            }
        }
        Some((function, max_len))
    }

    /// Record an error.
    ///
    /// # Arguments
    ///
    /// * `line`    - The line it is on
    /// * `message` - What is wrong
    pub fn error(&mut self, line: usize, message: &str) {
        self.errors.push(format!("line {}: {}", line, message));
    }

    /// Give the errors found.
    ///
    /// # Returns
    ///
    /// The errors, each with its line, in the order found.
    pub fn errors(&self) -> &[String] {
        &self.errors
    }

    /// Record a warning.
    ///
    /// # Arguments
    ///
    /// * `line`    - The line it is on
    /// * `message` - What it warns of
    pub fn warn(&mut self, line: usize, message: &str) {
        self.warnings
            .push(format!("line {}: warning: {}", line, message));
    }

    /// Record a control action, to be checked against the I/O object
    /// before the script runs.
    ///
    /// # Arguments
    ///
    /// * `types`  - The I/O types it is for
    /// * `action` - The action
    /// * `line`   - The line it is on
    pub fn note_control(
        &mut self,
        types: &[String],
        action: &str,
        line: usize,
    ) {
        self.controls
            .push((types.to_vec(), action.to_string(), line));
    }

    /// Record that a command joins this many bytes in the scratch buffer.
    ///
    /// # Arguments
    ///
    /// * `bytes` - The most it joins
    pub fn note_scratch(&mut self, bytes: u64) {
        self.scratch_size = self.scratch_size.max(bytes);
    }

    /// Give the most bytes any command joins in the scratch buffer.
    ///
    /// # Returns
    ///
    /// The number.
    pub fn scratch_size(&self) -> u64 {
        self.scratch_size
    }

    /// Give the number of calls of received() with no argument found so
    /// far, so that a match can tell whether its clauses have one.
    ///
    /// # Returns
    ///
    /// The number.
    pub fn received_calls(&self) -> usize {
        self.received_calls
    }

    /// Give the control actions found.
    ///
    /// # Returns
    ///
    /// Each one's I/O types, action and line.
    pub fn controls(&self) -> &[(Vec<String>, String, usize)] {
        &self.controls
    }

    /// Give the warnings given.
    ///
    /// # Returns
    ///
    /// The warnings, each with its line, in the order found.
    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }
}
