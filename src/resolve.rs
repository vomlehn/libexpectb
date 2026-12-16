//! Resolving names once a script is parsed: each binding gets a slot of
//! its own, each use of a name is found in the blocks around it, and each
//! call is checked against the table of functions. A name used where it
//! isn't bound, or a call of an unknown function, is a parse error.

use crate::expr::Type;
use crate::functions::{ArgKind, CrcParams, Functions};
use crate::value::{NameRef, NameType, Ty};

/// The longest a value can be, in bytes, when the script is parsed: a
/// number of bytes, plus a number of times each limit that is only known
/// when the script is run, the default max of expect and match and the
/// longest line expect_tty takes. Its operations give an upper bound, so
/// the room made from it is never too little.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Size {
    /// Bytes known when parsed
    pub fixed: u64,
    /// Times the default max of expect and match
    pub per_match: u64,
    /// Times the longest line expect_tty takes
    pub per_tty: u64,
}

impl Size {
    /// Make a size of a number of bytes.
    ///
    /// # Arguments
    ///
    /// * `n` - The bytes
    ///
    /// # Returns
    ///
    /// The size.
    pub fn bytes(n: u64) -> Size {
        Size {
            fixed: n,
            ..Size::default()
        }
    }

    /// Give the size of the default max of expect and match.
    ///
    /// # Returns
    ///
    /// The size.
    pub fn match_max() -> Size {
        Size {
            per_match: 1,
            ..Size::default()
        }
    }

    /// Give the size of the longest line expect_tty takes.
    ///
    /// # Returns
    ///
    /// The size.
    pub fn tty_max() -> Size {
        Size {
            per_tty: 1,
            ..Size::default()
        }
    }

    /// Add two sizes, saturating rather than overflowing.
    ///
    /// # Arguments
    ///
    /// * `other` - The other size
    ///
    /// # Returns
    ///
    /// The sum.
    pub fn plus(self, other: Size) -> Size {
        Size {
            fixed: self.fixed.saturating_add(other.fixed),
            per_match: self.per_match.saturating_add(other.per_match),
            per_tty: self.per_tty.saturating_add(other.per_tty),
        }
    }

    /// Give a size at least as big as either of two.
    ///
    /// # Arguments
    ///
    /// * `other` - The other size
    ///
    /// # Returns
    ///
    /// The bigger of each part.
    pub fn most(self, other: Size) -> Size {
        Size {
            fixed: self.fixed.max(other.fixed),
            per_match: self.per_match.max(other.per_match),
            per_tty: self.per_tty.max(other.per_tty),
        }
    }

    /// Multiply a size, saturating rather than overflowing.
    ///
    /// # Arguments
    ///
    /// * `k` - The multiplier
    ///
    /// # Returns
    ///
    /// The product.
    pub fn times(self, k: u64) -> Size {
        Size {
            fixed: self.fixed.saturating_mul(k),
            per_match: self.per_match.saturating_mul(k),
            per_tty: self.per_tty.saturating_mul(k),
        }
    }

    /// Give a size no bigger than a number of bytes, nor than this one.
    ///
    /// # Arguments
    ///
    /// * `n` - The bytes
    ///
    /// # Returns
    ///
    /// The size: this one if it is known when parsed and smaller, else n.
    pub fn at_most(self, n: u64) -> Size {
        match self.is_fixed() && self.fixed < n {
            true => self,
            false => Size::bytes(n),
        }
    }

    /// Say whether the size is known when the script is parsed.
    ///
    /// # Returns
    ///
    /// True if it doesn't depend on a limit given when it runs.
    pub fn is_fixed(&self) -> bool {
        self.per_match == 0 && self.per_tty == 0
    }

    /// Work out the size, once the limits are known.
    ///
    /// # Arguments
    ///
    /// * `match_max` - The default max of expect and match, or None for
    ///                 no limit
    /// * `tty_max`   - The longest line expect_tty takes, or None for no
    ///                 limit
    ///
    /// # Returns
    ///
    /// The bytes, saturating, or None if it uses a limit that is none.
    pub fn eval(
        &self,
        match_max: Option<u64>,
        tty_max: Option<u64>,
    ) -> Option<u64> {
        let part = |per: u64, limit: Option<u64>| match per {
            0 => Some(0),
            per => limit.map(|l| l.saturating_mul(per)),
        };
        Some(
            self.fixed
                .saturating_add(part(self.per_match, match_max)?)
                .saturating_add(part(self.per_tty, tty_max)?),
        )
    }
}

/// Add two sizes that may have no limit.
///
/// # Arguments
///
/// * `a` - A size, or None for no limit
/// * `b` - Another
///
/// # Returns
///
/// Their sum, or None if either has no limit.
pub fn plus(a: Option<Size>, b: Option<Size>) -> Option<Size> {
    Some(a?.plus(b?))
}

/// Give a size at least as big as either of two that may have no limit.
///
/// # Arguments
///
/// * `a` - A size, or None for no limit
/// * `b` - Another
///
/// # Returns
///
/// The bigger, or None if either has no limit.
pub fn most(a: Option<Size>, b: Option<Size>) -> Option<Size> {
    Some(a?.most(b?))
}

/// What the resolver knows of a slot.
#[derive(Clone, Copy, Debug)]
pub struct SlotInfo {
    /// What it holds
    pub ty: NameType,
    /// The longest value it can hold, if that is known
    pub max_len: Option<Size>,
    /// The most instructions its value compiles into when a pattern uses
    /// it, if that is known: one a byte for bytes
    pub insts: Option<Size>,
    /// The type of its value, as far as the parser can tell
    pub vty: Ty,
    /// The most elements of an array it can hold
    pub elems: usize,
    /// The type it was declared with, after `:`, which every value
    /// assigned to it is given
    pub declared: Option<Type>,
    /// The XTCE parameter type it was declared with, if any, which every
    /// value assigned to it is checked to be one of: its index in the
    /// resolver's table of them, where its path is, to name it in an error
    pub xtce_ty: Option<usize>,
}

/// What an XTCE path after `:` names.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum XtceDecl {
    /// A container
    Container,
    /// A parameter type, and the type a script holds a value of it as
    ParameterType(crate::xtce::XtceType),
}

/// The room the matcher and the program compiled while a script runs need,
/// worked out by the resolver.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ProgramRoom {
    /// The most instructions
    pub insts: Size,
    /// The most horns
    pub horns: u64,
}

impl ProgramRoom {
    /// Widen to take another program.
    ///
    /// # Arguments
    ///
    /// * `insts` - Its instructions
    /// * `horns` - Its horns
    fn widen(&mut self, insts: Size, horns: u64) {
        self.insts = self.insts.most(insts);
        self.horns = self.horns.max(horns);
    }
}

/// What the resolver works out about the memory a script needs while it
/// runs, so that it can all be allocated first, once the limits given
/// when it runs are known.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RunRoom {
    /// The program compiled while the script runs, for a pattern that
    /// uses names or a command that expect_before or expect_after add to
    pub program: ProgramRoom,
    /// The most bytes an expect or match keeps of what came, for its
    /// value or a capture
    pub capture: Size,
    /// The most bytes kept by a command whose match has no longest
    /// length, which drops the oldest beyond its max, and so needs room
    /// for twice that, to drop them a block at a time
    pub truncating: Size,
    /// The most bytes peek gives back to the input
    pub peek: Size,
    /// The longest result of a call
    pub call_out: Size,
    /// The longest value of several pieces given as each argument of a
    /// call, by argument
    pub call_args: Vec<Size>,
    /// The line of the first command that keeps up to the default max of
    /// expect and match, which must then be a number for room to be made
    pub uses_match_max: Option<usize>,
    /// The line of the first expect_tty or expect_tty_secret that takes
    /// up to the default longest line, which must then be a number
    pub uses_tty_max: Option<usize>,
    /// What makes the script as a whole allocate while it runs, as
    /// --mem-alloc=parsing-only reports it
    pub notes: Vec<String>,
    /// The line the first of the notes is at
    pub note_line: Option<usize>,
    /// If the script has an interact, what the room for one needs
    pub interact: Option<InteractNeeds>,
}

/// What the room an interact runs in needs, the most any of the script's
/// interacts needs, so that one room serves them all.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct InteractNeeds {
    /// The most it holds back of what the person types
    pub held: Size,
    /// The most it keeps of what the I/O object sends
    pub window: Size,
    /// What the matcher of what the person types needs
    pub input: crate::matcher::MatchSizing,
    /// What the matcher of what the I/O object sends needs
    pub output: crate::matcher::MatchSizing,
}

impl InteractNeeds {
    /// Take, for each need, the larger of these and another's.
    ///
    /// # Arguments
    ///
    /// * `other` - The other interact's needs
    fn most(&mut self, other: &InteractNeeds) {
        self.held = self.held.most(other.held);
        self.window = self.window.most(other.window);
        self.input.most(&other.input);
        self.output.most(&other.output);
    }
}

impl RunRoom {
    /// Record a size, and the line of the first that uses each limit.
    ///
    /// # Arguments
    ///
    /// * `size` - The size
    /// * `line` - Where it is
    fn uses(&mut self, size: Size, line: usize) {
        if size.per_match > 0 && self.uses_match_max.is_none() {
            self.uses_match_max = Some(line);
        }
        if size.per_tty > 0 && self.uses_tty_max.is_none() {
            self.uses_tty_max = Some(line);
        }
    }
}

/// A function as a call finds it: in the table, or declared by the script.
#[derive(Clone, Debug)]
pub enum FunctionRef {
    /// A function in the table, by name
    Table(String),
    /// A CRC the script declares
    Crc(CrcParams),
    /// A procedure the script declares with fn, by its index
    Proc(usize),
}

/// What to do when a procedure calls itself, directly or through others.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Recursion {
    /// Make it an error, so the script doesn't compile: the default, the
    /// more restrictive choice, as the memory a recursive script needs
    /// can't be known before it runs
    #[default]
    Error,
    /// Allow it, with a warning
    Warn,
    /// Allow it, saving the procedure's names at each call
    Allow,
}

/// What the resolver knows of a procedure the script declares.
#[derive(Clone, Debug)]
pub struct ProcInfo {
    /// Its name
    pub name: String,
    /// The line of its declaration
    pub line: usize,
    /// The slot each argument is given in, by parameter
    pub arg_slots: Vec<usize>,
    /// Each parameter's built-in type, if it has one, which its argument
    /// is given
    pub arg_types: Vec<Option<crate::expr::Type>>,
    /// The slot a return puts its value in
    pub result_slot: usize,
    /// The type it returns, after `->`, if any
    pub ret: Option<crate::expr::Type>,
    /// Whether its returns give a value: None until one is resolved
    pub returns_value: Option<bool>,
    /// The slots its body binds, which a call saves when it recurses
    pub body_slots: std::ops::Range<usize>,
    /// Whether it calls itself, directly or through others
    pub recursive: bool,
}

/// What resolving a procedure's body sets aside, to put back afterwards.
pub struct ProcScope {
    /// The blocks around the declaration, but for the variables given
    frames: Vec<Vec<Binding>>,
    /// The CRCs declared in them
    crcs: Vec<Vec<(String, CrcParams)>>,
    /// The loops around it
    loops: Vec<Option<usize>>,
    /// The clauses around it
    clauses: usize,
    /// The procedure the declaration is in, which is none
    proc: Option<usize>,
}

/// How a name comes to be bound, which decides whether it may hide one
/// of the same name bound in a block outside.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BindHow {
    /// By an assignment with a type, which may hide one, since the type
    /// shows that it may
    Typed,
    /// By an assignment of a pattern, a loop or an untyped value bound
    /// for the first time, a try's capture or a clause's name, none of
    /// which may hide one
    Untyped,
    /// As a variable given to the script, which is read-only
    Given,
}

/// The name that discards what is bound to it: it is never bound, so it
/// never hides another, and can't be read.
pub const DISCARD: &str = "_";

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
    /// The XTCE the script's `${...}` names are looked up in, if any
    xtce: Option<&'f dyn crate::xtce::Xtce>,
    /// Whether the piece about to be resolved is a value print shows
    /// whole, which may be an XTCE aggregate: resolving a piece clears it
    pub print_whole: bool,
    /// The SpaceSystems of the `space_system` blocks the resolver is in,
    /// innermost last, which relative XTCE paths are taken from
    spaces: Vec<crate::xtce::XtceId>,
    /// The longest value each slot was found to hold by the pass before,
    /// by slot: a slot is never given less, so that what reads a slot's
    /// size before a later assignment widens it sees the widest
    floor: Vec<Option<Size>>,
    /// The names bound in each block around the current command,
    /// innermost last
    frames: Vec<Vec<Binding>>,
    /// The CRCs declared in each block, as frames does for names
    crcs: Vec<Vec<(String, CrcParams)>>,
    /// Every slot, by number
    slots: Vec<SlotInfo>,
    /// The XTCE parameter types names are declared with, which a slot's
    /// xtce_ty indexes
    xtce_types: Vec<crate::xtce::XtceRef>,
    /// For each loop around the current command, innermost last, the slot
    /// its value goes in if it is assigned
    loops: Vec<Option<usize>>,
    /// The functions a script may call
    functions: &'f Functions,
    /// The errors found, each with its line
    errors: Vec<String>,
    /// The line of each of the errors
    error_lines: Vec<usize>,
    /// The warnings given, each with its line
    warnings: Vec<String>,
    /// The most bytes a command joins in the scratch buffer, as a send of
    /// several pieces does
    scratch_size: Size,
    /// The control actions found: each one's I/O types, action and line
    controls: Vec<(Vec<String>, String, usize)>,
    /// How many clauses of expect, match, expect_before or expect_after
    /// enclose the current command, where expect continue may be used
    clauses: usize,
    /// What the run needs, worked out so far
    room: RunRoom,
    /// The largest program of any expect or match
    own_programs: ProgramRoom,
    /// The largest program a command whose pattern uses names compiles
    dynamic_programs: ProgramRoom,
    /// The largest of what expect_before adds, if there is one
    before: Option<ProgramRoom>,
    /// The largest of what expect_after adds, if there is one
    after: Option<ProgramRoom>,
    /// What every expect and match would keep, if expect_before or
    /// expect_after makes them keep what came: the most bytes, the most
    /// that drops the oldest, or None if one has no limit
    possible: Option<(Size, Size)>,
    /// The line of an expect_before or expect_after whose clauses bind a
    /// name to what came, or whose tries capture
    extras_keep: Option<usize>,
    /// The line of the first expect or match that would keep everything
    /// that came, with max unbounded and no longest match
    keeps_all: Option<usize>,
    /// The procedures the script declares, by index
    procs: Vec<ProcInfo>,
    /// The procedure whose body is being resolved, if any
    current_proc: Option<usize>,
    /// Each call of a procedure: the procedure it is in, if any, the one
    /// it calls, and its line
    proc_calls: Vec<(Option<usize>, usize, usize)>,
    /// Each call of a procedure whose result is used: the one it calls,
    /// and its line
    proc_values: Vec<(usize, usize)>,
    /// What to do when a procedure calls itself
    recursion: Recursion,
    /// True while an interact's clauses are resolved
    in_interact: bool,
}

impl<'f> Resolver<'f> {
    /// Make a resolver for a script, with one block, the script's own.
    ///
    /// # Arguments
    ///
    /// * `functions` - The functions the script may call
    ///
    /// # Returns
    ///
    /// The resolver.
    pub fn new(functions: &'f Functions) -> Resolver<'f> {
        Resolver {
            xtce: None,
            print_whole: false,
            spaces: Vec::new(),
            floor: Vec::new(),
            frames: vec![Vec::new()],
            crcs: vec![Vec::new()],
            slots: Vec::new(),
            xtce_types: Vec::new(),
            loops: Vec::new(),
            functions,
            errors: Vec::new(),
            error_lines: Vec::new(),
            warnings: Vec::new(),
            controls: Vec::new(),
            scratch_size: Size::default(),
            clauses: 0,
            room: RunRoom::default(),
            own_programs: ProgramRoom::default(),
            dynamic_programs: ProgramRoom::default(),
            before: None,
            after: None,
            possible: Some((Size::default(), Size::default())),
            extras_keep: None,
            keeps_all: None,
            procs: Vec::new(),
            current_proc: None,
            proc_calls: Vec::new(),
            proc_values: Vec::new(),
            recursion: Recursion::default(),
            in_interact: false,
        }
    }

    /// Record the most instructions a pattern slot's value compiles into.
    ///
    /// # Arguments
    ///
    /// * `slot`  - The slot
    /// * `insts` - The instructions, or None if there is no limit
    pub fn set_slot_insts(&mut self, slot: usize, insts: Option<Size>) {
        self.slots[slot].insts = insts;
    }

    /// Set the type of the value a slot holds, as far as the parser can
    /// tell, and the most elements of an array it holds.
    ///
    /// # Arguments
    ///
    /// * `slot` - The slot
    /// * `vty`  - The type
    pub fn set_slot_type(&mut self, slot: usize, vty: Ty) {
        let info = &mut self.slots[slot];
        info.vty = vty;
        if let Ty::Array(_, n) = vty {
            info.elems = info.elems.max(n);
        }
    }

    /// Widen what a slot can hold to take a value of another type too,
    /// as a loop's breaks give: a type that differs is not known.
    ///
    /// # Arguments
    ///
    /// * `slot`  - The slot
    /// * `vty`   - The type
    /// * `first` - True if this is the first value given to the slot
    pub fn widen_slot_type(&mut self, slot: usize, vty: Ty, first: bool) {
        if self.slots[slot].declared.is_some() {
            return;
        }
        let have = self.slots[slot].vty;
        let wider = match (first, have == vty) {
            (true, _) | (_, true) => vty,
            _ => Ty::Unknown,
        };
        self.set_slot_type(slot, wider);
        if let Ty::Array(_, n) = vty {
            let info = &mut self.slots[slot];
            info.elems = info.elems.max(n);
        }
    }

    /// Start each slot at the longest value the pass before found it to
    /// hold.
    ///
    /// # Arguments
    ///
    /// * `floor` - The longest, by slot
    ///
    /// # Returns
    ///
    /// The resolver.
    pub fn with_floor(mut self, floor: Vec<Option<Size>>) -> Resolver<'f> {
        self.floor = floor;
        self
    }

    /// Look the script's `${...}` names up in an XTCE.
    ///
    /// # Arguments
    ///
    /// * `xtce` - The XTCE, or None if there is none
    ///
    /// # Returns
    ///
    /// The resolver.
    pub fn with_xtce(
        mut self,
        xtce: Option<&'f dyn crate::xtce::Xtce>,
    ) -> Resolver<'f> {
        self.xtce = xtce;
        self
    }

    /// Give the XTCE the script's names are looked up in, reporting it if
    /// there is none.
    ///
    /// # Arguments
    ///
    /// * `x` - The name, for the error
    ///
    /// # Returns
    ///
    /// The XTCE, or None.
    fn xtce_for(
        &mut self,
        x: &crate::xtce::XtceRef,
    ) -> Option<&'f dyn crate::xtce::Xtce> {
        if self.xtce.is_none() {
            self.error(
                x.line,
                &format!(
                    "{} is an XTCE name, but no XTCE document was given",
                    x
                ),
            );
        }
        self.xtce
    }

    /// Say whether a whole XTCE array's count may vary, so that it may be
    /// given fewer elements than it may hold.
    ///
    /// # Arguments
    ///
    /// * `x` - The array, resolved
    ///
    /// # Returns
    ///
    /// True if it may.
    pub fn xtce_count_varies(&self, x: &crate::xtce::XtceRef) -> bool {
        self.xtce.is_some_and(|xtce| xtce.count_varies(x.id))
    }

    /// Resolve an XTCE parameter's name.
    ///
    /// # Arguments
    ///
    /// * `x` - The name, whose handle and type are set
    ///
    /// # Returns
    ///
    /// The type of its value, or None if it isn't a parameter.
    pub fn xtce_parameter(
        &mut self,
        x: &mut crate::xtce::XtceRef,
    ) -> Option<crate::xtce::XtceType> {
        let xtce = self.xtce_for(x)?;
        let base = self.spaces.last().copied();
        match xtce.parameter(base, &x.path) {
            Ok((id, ty)) => {
                x.id = id;
                x.ty = Some(ty);
                self.xtce_elements(x, |path| xtce.parameter(base, path))?;
                Some(ty)
            }
            Err(message) => {
                self.error(x.line, &format!("{}: {}", x, message));
                None
            }
        }
    }

    /// Resolve an XTCE container's name.
    ///
    /// # Arguments
    ///
    /// * `x` - The name, whose handle is set
    ///
    /// # Returns
    ///
    /// The most bytes it packs into, if that is known, or None if it
    /// isn't a container.
    pub fn xtce_container(
        &mut self,
        x: &mut crate::xtce::XtceRef,
    ) -> Option<Option<usize>> {
        let xtce = self.xtce_for(x)?;
        match xtce.container(self.spaces.last().copied(), &x.path) {
            Ok((id, max)) => {
                x.id = id;
                Some(max)
            }
            Err(message) => {
                self.error(x.line, &format!("{}: {}", x, message));
                None
            }
        }
    }

    /// Resolve the XTCE type an assignment declares a name with, after
    /// `:`: a container, or else a parameter type.
    ///
    /// # Arguments
    ///
    /// * `x` - The type's path, whose handle, and type for a parameter
    ///         type, are set
    ///
    /// # Returns
    ///
    /// What it names, or None, reported, if it is neither.
    pub fn xtce_decl(
        &mut self,
        x: &mut crate::xtce::XtceRef,
    ) -> Option<XtceDecl> {
        let xtce = self.xtce_for(x)?;
        let base = self.spaces.last().copied();
        let container = match xtce.container(base, &x.path) {
            Ok((id, _)) => {
                x.id = id;
                return Some(XtceDecl::Container);
            }
            Err(message) => message,
        };
        match xtce.parameter_type(base, &x.path) {
            Ok((id, ty)) => {
                x.id = id;
                x.ty = Some(ty);
                Some(XtceDecl::ParameterType(ty))
            }
            Err(message) => {
                self.error(
                    x.line,
                    &format!(
                        "{} is neither an XTCE container ({}) nor a \
                         parameter type ({})",
                        x.path, container, message
                    ),
                );
                None
            }
        }
    }

    /// Check, when the script is parsed, that a constant assigned to a name
    /// declared with an XTCE parameter type is one of the type, reporting
    /// it if it isn't.
    ///
    /// # Arguments
    ///
    /// * `x`    - The type, resolved
    /// * `n`    - The constant, given the type a script holds the type as
    /// * `line` - The line of the assignment
    pub fn check_xtce_constant(
        &mut self,
        x: &crate::xtce::XtceRef,
        n: crate::expr::Num,
        line: usize,
    ) {
        let Some(xtce) = self.xtce else {
            return;
        };
        let value = crate::xtce::XtceValue::Num(n);
        if let Err(message) = xtce.check_value(x.id, 1, &mut |_| value) {
            self.error(
                line,
                &format!("{} isn't one of {}: {}", n, x.path, message),
            );
        }
    }

    /// Resolve the XTCE parameter type `as` converts to.
    ///
    /// # Arguments
    ///
    /// * `x` - The type's path, whose handle and type are set
    ///
    /// # Returns
    ///
    /// The type a script holds a value of it as, or None, reported, if
    /// there is no such type.
    pub fn xtce_parameter_type(
        &mut self,
        x: &mut crate::xtce::XtceRef,
    ) -> Option<crate::xtce::XtceType> {
        let xtce = self.xtce_for(x)?;
        match xtce.parameter_type(self.spaces.last().copied(), &x.path) {
            Ok((id, ty)) => {
                x.id = id;
                x.ty = Some(ty);
                Some(ty)
            }
            Err(message) => {
                self.error(x.line, &format!("{}: {}", x.path, message));
                None
            }
        }
    }

    /// Record the XTCE parameter type a name is declared with, which every
    /// value assigned to it is checked to be one of.
    ///
    /// # Arguments
    ///
    /// * `slot` - The name's slot
    /// * `ty`   - The type, resolved, or None
    pub fn set_xtce_ty(
        &mut self,
        slot: usize,
        ty: Option<crate::xtce::XtceRef>,
    ) {
        self.slots[slot].xtce_ty = ty.map(|ty| {
            self.xtce_types.push(ty);
            self.xtce_types.len() - 1
        });
    }

    /// Give the XTCE parameter type a name was declared with.
    ///
    /// # Arguments
    ///
    /// * `slot` - The name's slot
    ///
    /// # Returns
    ///
    /// The type, or None if it was declared with none, or the name isn't
    /// resolved to a slot, as one that is an error isn't.
    pub fn xtce_ty(&self, slot: usize) -> Option<&crate::xtce::XtceRef> {
        self.slots.get(slot)?.xtce_ty.map(|i| &self.xtce_types[i])
    }

    /// Give an XTCE container's name and its entries' names, for printing
    /// a value of its type.
    ///
    /// # Arguments
    ///
    /// * `container` - The container
    ///
    /// # Returns
    ///
    /// Its name and its entries' names, or None if they can't be had.
    pub fn xtce_entries(
        &mut self,
        container: crate::xtce::XtceId,
    ) -> Option<(String, Vec<String>)> {
        self.xtce?.entries(container).ok()
    }

    /// Look up the elements of an XTCE name that is an array, as
    /// `Arr[0]`, `Arr[1]` and so on, for using it whole.
    ///
    /// # Arguments
    ///
    /// * `x`      - The name, resolved, whose elements are set
    /// * `lookup` - Looks a path up as the name was
    ///
    /// # Returns
    ///
    /// Some(()), or None, with the error reported, if an element can't be
    /// looked up.
    fn xtce_elements(
        &mut self,
        x: &mut crate::xtce::XtceRef,
        lookup: impl Fn(
            &str,
        ) -> Result<
            (crate::xtce::XtceId, crate::xtce::XtceType),
            String,
        >,
    ) -> Option<()> {
        x.elements.clear();
        let Some(crate::xtce::XtceType::Array(_, n)) = x.ty else {
            return Some(());
        };
        for i in 0..n {
            match lookup(&format!("{}[{}]", x.path, i)) {
                Ok((id, _)) => x.elements.push(id),
                Err(message) => {
                    self.error(x.line, &format!("{}[{}]: {}", x, i, message));
                    return None;
                }
            }
        }
        Some(())
    }

    /// Give an XTCE aggregate's members.
    ///
    /// # Arguments
    ///
    /// * `aggregate` - The aggregate's handle
    /// * `line`      - The line, for the error
    ///
    /// # Returns
    ///
    /// Each member's name and type, or None, with the error reported.
    pub fn xtce_members(
        &mut self,
        aggregate: crate::xtce::XtceId,
        line: usize,
    ) -> Option<Vec<(String, crate::xtce::XtceType)>> {
        match self.xtce?.members(aggregate) {
            Ok(members) => Some(members),
            Err(message) => {
                self.error(line, &message);
                None
            }
        }
    }

    /// Say whether the script has an XTCE to look its names up in.
    ///
    /// # Returns
    ///
    /// True if it has.
    pub fn has_xtce(&self) -> bool {
        self.xtce.is_some()
    }

    /// Enter a `space_system` block: resolve its SpaceSystem, which the
    /// relative XTCE paths in the block are then taken from.
    ///
    /// # Arguments
    ///
    /// * `x` - The SpaceSystem's name, whose handle is set
    ///
    /// # Returns
    ///
    /// True if it was found, so that leave_space_system() must be called
    /// when the block ends.
    pub fn enter_space_system(&mut self, x: &mut crate::xtce::XtceRef) -> bool {
        let Some(xtce) = self.xtce_for(x) else {
            return false;
        };
        match xtce.space_system(self.spaces.last().copied(), &x.path) {
            Ok(id) => {
                x.id = id;
                self.spaces.push(id);
                true
            }
            Err(message) => {
                self.error(x.line, &format!("{}: {}", x, message));
                false
            }
        }
    }

    /// Leave the innermost `space_system` block.
    pub fn leave_space_system(&mut self) {
        self.spaces.pop();
    }

    /// Resolve an XTCE container in a pattern into the bytes its packets
    /// have.
    ///
    /// # Arguments
    ///
    /// * `x` - The container's name, whose handle is set
    ///
    /// # Returns
    ///
    /// The bytes, those the XTCE fixes matched exactly and the others any
    /// byte, or None if it can't be matched.
    pub fn xtce_pattern(
        &mut self,
        x: &mut crate::xtce::XtceRef,
    ) -> Option<Vec<crate::pattern::ByteAtom>> {
        x.most = self.xtce_container(x)?;
        let xtce = self.xtce?;
        // A container whose size varies is matched by its prefix, and the
        // rest of a packet is measured
        let bytes = match (xtce.pattern(x.id), xtce.prefix(x.id)) {
            (Ok(bytes), _) => bytes,
            (Err(_), Ok(prefix)) if prefix.is_empty() => {
                self.error(
                    x.line,
                    &format!(
                        "{} can't be matched: its size varies, and it has no \
                         fixed bytes at its start to find it by",
                        x
                    ),
                );
                return None;
            }
            (Err(_), Ok(prefix)) => {
                x.varies = true;
                prefix
            }
            (Err(message), Err(_)) => {
                self.error(
                    x.line,
                    &format!("{} can't be matched: {}", x, message),
                );
                return None;
            }
        };
        Some(
            bytes
                .into_iter()
                .map(|(value, mask)| crate::pattern::ByteAtom::Mask {
                    value: value & mask,
                    mask,
                })
                .collect(),
        )
    }

    /// Resolve the name of one of an XTCE container's entries, given the
    /// container's handle.
    ///
    /// # Arguments
    ///
    /// * `container` - The container's handle
    /// * `x`         - The entry's name, whose handle and type are set
    ///
    /// # Returns
    ///
    /// The type of its value, or None if the container has no such entry.
    pub fn xtce_entry_in(
        &mut self,
        container: crate::xtce::XtceId,
        x: &mut crate::xtce::XtceRef,
    ) -> Option<crate::xtce::XtceType> {
        let xtce = self.xtce_for(x)?;
        match xtce.entry(container, &x.path) {
            Ok((id, ty)) => {
                x.id = id;
                x.ty = Some(ty);
                self.xtce_elements(x, |path| xtce.entry(container, path))?;
                Some(ty)
            }
            Err(message) => {
                self.error(
                    x.line,
                    &format!("no field {}: {}", x.path, message),
                );
                None
            }
        }
    }

    /// Resolve the name of one of an XTCE container's entries.
    ///
    /// # Arguments
    ///
    /// * `container` - The container, resolved
    /// * `x`         - The entry's name, whose handle and type are set
    ///
    /// # Returns
    ///
    /// The type of its value, or None if the container has no such entry.
    pub fn xtce_entry(
        &mut self,
        container: &crate::xtce::XtceRef,
        x: &mut crate::xtce::XtceRef,
    ) -> Option<crate::xtce::XtceType> {
        let xtce = self.xtce_for(x)?;
        let container = container.clone();
        match xtce.entry(container.id, &x.path) {
            Ok((id, ty)) => {
                x.id = id;
                x.ty = Some(ty);
                self.xtce_elements(x, |path| xtce.entry(container.id, path))?;
                Some(ty)
            }
            Err(message) => {
                self.error(
                    x.line,
                    &format!("{} in {}: {}", x.path, container, message),
                );
                None
            }
        }
    }

    /// Give the longest value each slot holds, of every kind, to start
    /// the next pass from.
    ///
    /// # Returns
    ///
    /// The longest, by slot.
    pub fn slot_lens(&self) -> Vec<Option<Size>> {
        self.slots.iter().map(|s| s.max_len).collect()
    }

    /// Record the type a slot was declared with.
    ///
    /// # Arguments
    ///
    /// * `slot`     - The slot
    /// * `declared` - The type, if any
    pub fn set_declared(&mut self, slot: usize, declared: Option<Type>) {
        self.slots[slot].declared = declared;
    }

    /// Find the slot of a value a name is bound to here, for an
    /// assignment to update, with an error if the name is a variable
    /// given to the script, which is read-only.
    ///
    /// # Arguments
    ///
    /// * `name` - The name
    ///
    /// # Returns
    ///
    /// The slot, or None if the name isn't bound here to a value.
    pub fn find_value(&mut self, name: &NameRef) -> Option<usize> {
        let binding = self.frames.iter().rev().find_map(|frame| {
            frame.iter().rev().find(|b| b.name == name.name)
        })?;
        let (slot, line) = (binding.slot, binding.line);
        if self.slots[slot].ty != NameType::Value {
            return None;
        }
        if line == 0 {
            self.error(
                name.line,
                &format!(
                    "{} is a variable given to the script, which can't be \
                     changed: assign to another name",
                    name
                ),
            );
        }
        Some(slot)
    }

    /// Give the most elements of an array each slot can hold.
    ///
    /// # Returns
    ///
    /// The counts, by slot.
    pub fn slot_elems(&self) -> Vec<usize> {
        self.slots.iter().map(|s| s.elems).collect()
    }

    /// Set the longest value a slot can hold, once it is worked out after
    /// the slot is bound.
    ///
    /// # Arguments
    ///
    /// * `slot`    - The slot
    /// * `max_len` - The longest, or None if there is no limit
    pub fn set_slot_len(&mut self, slot: usize, max_len: Option<Size>) {
        let max_len = match self.floor.get(slot) {
            Some(floor) => most(max_len, *floor),
            None => max_len,
        };
        let info = &mut self.slots[slot];
        info.max_len = max_len;
        if info.ty == NameType::Value {
            info.insts = max_len;
        }
    }

    /// Widen what a slot can hold to take another value, as each break of
    /// a loop gives the loop's.
    ///
    /// # Arguments
    ///
    /// * `slot`    - The slot
    /// * `max_len` - The longest the other value can be, or None
    pub fn widen_slot(&mut self, slot: usize, max_len: Option<Size>) {
        let wider = most(self.slots[slot].max_len, max_len);
        self.set_slot_len(slot, wider);
    }

    /// Give the most instructions a name's value compiles into, once the
    /// name is resolved.
    ///
    /// # Arguments
    ///
    /// * `name` - The name
    ///
    /// # Returns
    ///
    /// The instructions, or None if there is no limit or the name isn't
    /// bound.
    pub fn name_insts(&self, name: &NameRef) -> Option<Size> {
        self.slots.get(name.slot).and_then(|s| s.insts)
    }

    /// Record the program of an expect or match.
    ///
    /// # Arguments
    ///
    /// * `insts`   - Its instructions, or the most it can have, or None
    ///               if there is no limit
    /// * `horns`   - Its horns
    /// * `dynamic` - True if it is compiled each time the command runs
    /// * `line`    - Its line
    pub fn note_program(
        &mut self,
        insts: Option<Size>,
        horns: u64,
        dynamic: bool,
        line: usize,
    ) {
        if let Some(insts) = insts {
            self.room.uses(insts, line);
            self.own_programs.widen(insts, horns);
            if dynamic {
                self.dynamic_programs.widen(insts, horns);
            }
        }
    }

    /// Record what an expect_before or expect_after adds.
    ///
    /// # Arguments
    ///
    /// * `after` - True for expect_after
    /// * `insts` - The most instructions its tries compile into
    /// * `horns` - Its tries
    /// * `line`  - Its line
    pub fn note_extra(
        &mut self,
        after: bool,
        insts: Size,
        horns: u64,
        line: usize,
    ) {
        self.room.uses(insts, line);
        let room = match after {
            true => &mut self.after,
            false => &mut self.before,
        };
        room.get_or_insert_with(ProgramRoom::default)
            .widen(insts, horns);
    }

    /// Record how much of what came an expect or match keeps, if it
    /// keeps it, and would keep, if expect_before or expect_after makes
    /// it.
    ///
    /// # Arguments
    ///
    /// * `keep`       - The most it keeps, or None if there is no limit
    /// * `truncating` - True if it drops the oldest beyond that
    /// * `line`       - Its line
    /// * `kept`       - True if it keeps what came for itself
    pub fn note_capture(
        &mut self,
        keep: Option<Size>,
        truncating: bool,
        line: usize,
        kept: bool,
    ) {
        let Some(keep) = keep else {
            self.possible = None;
            if self.keeps_all.is_none() {
                self.keeps_all = Some(line);
            }
            return;
        };
        let trunc = match truncating {
            true => keep,
            false => Size::default(),
        };
        if let Some((most, most_trunc)) = &mut self.possible {
            *most = most.most(keep);
            *most_trunc = most_trunc.most(trunc);
        }
        if kept {
            self.room.uses(keep, line);
            self.room.capture = self.room.capture.most(keep);
            self.room.truncating = self.room.truncating.most(trunc);
        }
    }

    /// Record that an expect_before or expect_after keeps what came, so
    /// that every expect and match it is added to does.
    ///
    /// # Arguments
    ///
    /// * `line` - Its line
    pub fn note_extras_keep(&mut self, line: usize) {
        if self.extras_keep.is_none() {
            self.extras_keep = Some(line);
        }
    }

    /// Record how much a peek gives back to the input.
    ///
    /// # Arguments
    ///
    /// * `max_len` - The longest it matches
    /// * `line`    - Its line
    pub fn note_peek(&mut self, max_len: Size, line: usize) {
        self.room.uses(max_len, line);
        self.room.peek = self.room.peek.most(max_len);
        self.room.capture = self.room.capture.most(max_len);
    }

    /// Record what a call needs.
    ///
    /// # Arguments
    ///
    /// * `out`  - The longest result, if known
    /// * `args` - The longest of each argument that is joined
    /// * `line` - Its line
    pub fn note_call(&mut self, out: Option<Size>, args: &[Size], line: usize) {
        if let Some(out) = out {
            self.room.uses(out, line);
            self.room.call_out = self.room.call_out.most(out);
        }
        let room = &mut self.room.call_args;
        if room.len() < args.len() {
            room.resize(args.len(), Size::default());
        }
        for (have, want) in room.iter_mut().zip(args) {
            *have = have.most(*want);
        }
        for want in args {
            self.room.uses(*want, line);
        }
    }

    /// Record a size, for the limits it uses, as a name's or a join's.
    ///
    /// # Arguments
    ///
    /// * `size` - The size
    /// * `line` - Where it is
    pub fn note_size(&mut self, size: Size, line: usize) {
        self.room.uses(size, line);
    }

    /// Give what the run needs, once the whole script is resolved.
    ///
    /// # Returns
    ///
    /// The room.
    pub fn run_room(&self) -> RunRoom {
        let mut room = self.room.clone();
        room.program = self.dynamic_programs;
        if let Some(line) = self.extras_keep {
            match self.possible {
                Some((most, trunc)) => {
                    room.uses(most, line);
                    room.capture = room.capture.most(most);
                    room.truncating = room.truncating.most(trunc);
                }
                None => {
                    room.note_line = room.note_line.or(Some(line));
                    room.notes.push(format!(
                        "the expect_before or expect_after at line {} keeps \
                     what came for every expect and match, but the one at \
                     line {} keeps it all, with max unbounded",
                        line,
                        self.keeps_all.unwrap_or(0)
                    ))
                }
            }
        }
        // A command with expect_before's and expect_after's tries added
        // is compiled with them when it runs
        if self.before.is_some() || self.after.is_some() {
            let before = self.before.unwrap_or_default();
            let after = self.after.unwrap_or_default();
            room.program.widen(
                before.insts.plus(self.own_programs.insts).plus(after.insts),
                before
                    .horns
                    .saturating_add(self.own_programs.horns)
                    .saturating_add(after.horns),
            );
        }
        room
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
    pub fn new_slot(&mut self, ty: NameType, max_len: Option<Size>) -> usize {
        let insts = match ty {
            NameType::Value => max_len,
            NameType::Pattern => None,
        };
        self.slots.push(SlotInfo {
            ty,
            max_len,
            insts,
            vty: Ty::Unknown,
            elems: 0,
            declared: None,
            xtce_ty: None,
        });
        let slot = self.slots.len() - 1;
        // A slot starts at least as wide as the pass before found it
        if slot < self.floor.len() {
            self.set_slot_len(slot, max_len);
        }
        slot
    }

    /// Bind a name to a slot, in the current block. A name may be bound
    /// only once in a block, and may hide one bound in a block outside
    /// only when it is bound with a type; a variable given to the script
    /// may not be hidden at all. The discard, `$_`, is never bound.
    ///
    /// # Arguments
    ///
    /// * `name` - The name being bound, whose slot is set
    /// * `slot` - The slot
    /// * `how`  - How it is bound
    pub fn bind(&mut self, name: &mut NameRef, slot: usize, how: BindHow) {
        name.slot = slot;
        if name.name == DISCARD {
            return;
        }
        if how != BindHow::Given {
            self.check_hiding(name, how);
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

    /// Report a binding that isn't allowed: of a name already bound in
    /// the current block, of one bound in a block outside without a
    /// type, or of a variable given to the script.
    ///
    /// # Arguments
    ///
    /// * `name` - The name being bound
    /// * `how`  - How it is bound
    fn check_hiding(&mut self, name: &NameRef, how: BindHow) {
        let (current, outer) =
            self.frames.split_last().expect("internal error: no block");
        let here = current.iter().find(|b| b.name == name.name);
        let message = match here {
            Some(binding) if binding.line == 0 => Some(format!(
                "{} is a variable given to the script, which can't be \
                 bound again: use another name",
                name
            )),
            Some(binding) => Some(format!(
                "{} is already bound in this block, on line {}: use another \
                 name",
                name, binding.line
            )),
            None => outer
                .iter()
                .rev()
                .find_map(|frame| {
                    frame.iter().rev().find(|b| b.name == name.name)
                })
                .and_then(|binding| match (binding.line, how) {
                    (0, _) => Some(format!(
                        "{} is a variable given to the script, which can't \
                         be hidden: use another name",
                        name
                    )),
                    (_, BindHow::Typed) => None,
                    (line, _) => Some(format!(
                        "{} would hide the one bound on line {}: use another \
                         name, or give a type, as {}: T = ..., to hide it",
                        name, line, name
                    )),
                }),
        };
        if let Some(message) = message {
            self.error(name.line, &message);
        }
    }

    /// Bind a name to a new slot.
    ///
    /// # Arguments
    ///
    /// * `name`    - The name being bound
    /// * `ty`      - What it holds
    /// * `max_len` - The longest value it can hold, if known
    /// * `how`     - How it is bound
    pub fn bind_new(
        &mut self,
        name: &mut NameRef,
        ty: NameType,
        max_len: Option<Size>,
        how: BindHow,
    ) {
        let slot = self.new_slot(ty, max_len);
        self.bind(name, slot, how);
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
        let message = match name.name.as_str() {
            DISCARD => format!(
                "{} discards what is bound to it, so it can't be read",
                name
            ),
            _ => format!("{} isn't bound here", name),
        };
        self.error(name.line, &message);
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
    pub fn slot_sizes(&self) -> Vec<Option<Size>> {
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

    /// Start resolving an interact's clauses: expect continue can't reach
    /// out of them, and another interact can't be in them.
    ///
    /// # Arguments
    ///
    /// * `line` - The line of the interact
    ///
    /// # Returns
    ///
    /// What is set aside, for leave_interact() to put back.
    pub fn enter_interact(&mut self, line: usize) -> usize {
        if self.in_interact {
            self.error(line, "interact is in another interact's clause");
        }
        self.in_interact = true;
        std::mem::replace(&mut self.clauses, 0)
    }

    /// Finish resolving an interact's clauses.
    ///
    /// # Arguments
    ///
    /// * `clauses` - What enter_interact() set aside
    pub fn leave_interact(&mut self, clauses: usize) {
        self.in_interact = false;
        self.clauses = clauses;
    }

    /// Record what an interact needs, so that its room is made before the
    /// run.
    ///
    /// # Arguments
    ///
    /// * `needs` - What it needs
    pub fn note_interact(&mut self, needs: InteractNeeds) {
        match &mut self.room.interact {
            Some(most) => most.most(&needs),
            None => self.room.interact = Some(needs),
        }
    }

    /// Say what to do when a procedure calls itself.
    ///
    /// # Arguments
    ///
    /// * `recursion` - What to do
    ///
    /// # Returns
    ///
    /// The resolver.
    pub fn with_recursion(mut self, recursion: Recursion) -> Resolver<'f> {
        self.recursion = recursion;
        self
    }

    /// Declare a procedure, before any call is resolved, so that it can be
    /// called before its declaration: give it a slot for each argument
    /// and one for its result.
    ///
    /// # Arguments
    ///
    /// * `name`      - Its name
    /// * `line`      - The line of its declaration
    /// * `arg_types` - Each parameter's built-in type, if it has one
    /// * `ret`       - The type it returns, after `->`, if any
    ///
    /// # Returns
    ///
    /// Its index.
    pub fn declare_proc(
        &mut self,
        name: &str,
        line: usize,
        arg_types: Vec<Option<crate::expr::Type>>,
        ret: Option<crate::expr::Type>,
    ) -> usize {
        let clash = if self.functions.get(name).is_some() {
            Some("a built-in function, or one the program gives,".to_string())
        } else {
            self.procs
                .iter()
                .find(|p| p.name == name)
                .map(|p| format!("the procedure declared on line {}", p.line))
        };
        if let Some(clash) = clash {
            self.error(
                line,
                &format!("fn {}: {} has that name already", name, clash),
            );
        }
        let arg_slots = (0..arg_types.len())
            .map(|_| self.new_slot(NameType::Value, Some(Size::default())))
            .collect();
        let result_slot = self.new_slot(NameType::Value, Some(Size::default()));
        self.procs.push(ProcInfo {
            name: name.to_string(),
            line,
            arg_slots,
            arg_types,
            result_slot,
            ret,
            returns_value: ret.map(|_| true),
            body_slots: 0..0,
            recursive: false,
        });
        self.procs.len() - 1
    }

    /// Give what the resolver knows of a procedure.
    ///
    /// # Arguments
    ///
    /// * `index` - Its index
    ///
    /// # Returns
    ///
    /// What it knows.
    pub fn proc_info(&self, index: usize) -> &ProcInfo {
        &self.procs[index]
    }

    /// Say whether commands are at the script's top level, where fn may
    /// declare a procedure: in the script's own block, not in a block
    /// inside it or a procedure's body.
    ///
    /// # Returns
    ///
    /// True if they are.
    pub fn at_top_level(&self) -> bool {
        self.current_proc.is_none() && self.frames.len() == 2
    }

    /// Say which procedure's body is being resolved.
    ///
    /// # Returns
    ///
    /// Its index, or None outside one.
    pub fn in_proc(&self) -> Option<usize> {
        self.current_proc
    }

    /// Start resolving a procedure's body: it sees only the variables
    /// given to the script, and the arguments, bound to hidden names in a
    /// block of their own, as no loop or clause is around it.
    ///
    /// # Arguments
    ///
    /// * `index` - The procedure
    /// * `args`  - The hidden names its arguments are bound to, each set
    ///             to its slot
    ///
    /// # Returns
    ///
    /// What is set aside, for leave_proc() to put back.
    pub fn enter_proc(
        &mut self,
        index: usize,
        args: &mut [NameRef],
    ) -> ProcScope {
        let given = self.frames.first().map(|f| {
            f.iter()
                .map(|b| Binding {
                    name: b.name.clone(),
                    slot: b.slot,
                    line: b.line,
                })
                .collect::<Vec<_>>()
        });
        let frames = std::mem::replace(
            &mut self.frames,
            vec![given.unwrap_or_default(), Vec::new()],
        );
        let crcs = std::mem::replace(&mut self.crcs, vec![Vec::new(); 2]);
        let scope = ProcScope {
            frames,
            crcs,
            loops: std::mem::take(&mut self.loops),
            clauses: std::mem::replace(&mut self.clauses, 0),
            proc: self.current_proc.replace(index),
        };
        let slots = self.procs[index].arg_slots.clone();
        for (name, slot) in args.iter_mut().zip(slots) {
            self.bind(name, slot, BindHow::Given);
        }
        self.procs[index].body_slots.start = self.slots.len();
        scope
    }

    /// Finish resolving a procedure's body, putting back what enter_proc()
    /// set aside.
    ///
    /// # Arguments
    ///
    /// * `scope` - What it set aside
    pub fn leave_proc(&mut self, scope: ProcScope) {
        if let Some(index) = self.current_proc {
            self.procs[index].body_slots.end = self.slots.len();
        }
        self.frames = scope.frames;
        self.crcs = scope.crcs;
        self.loops = scope.loops;
        self.clauses = scope.clauses;
        self.current_proc = scope.proc;
    }

    /// Find a procedure by name.
    ///
    /// # Arguments
    ///
    /// * `name` - Its name
    ///
    /// # Returns
    ///
    /// Its index, if the script declares one of that name.
    pub fn proc_named(&self, name: &str) -> Option<usize> {
        self.procs.iter().position(|p| p.name == name)
    }

    /// Record a call of a procedure, for the check that none recurses and
    /// the check that a result used is given.
    ///
    /// # Arguments
    ///
    /// * `callee`   - The procedure called
    /// * `line`     - The line of the call
    /// * `as_value` - True if its result is used
    pub fn note_proc_call(
        &mut self,
        callee: usize,
        line: usize,
        as_value: bool,
    ) {
        self.proc_calls.push((self.current_proc, callee, line));
        if as_value {
            self.proc_values.push((callee, line));
        }
    }

    /// Record a return in the procedure being resolved, checking that its
    /// returns all give a value, or none do.
    ///
    /// # Arguments
    ///
    /// * `gives` - True if it gives a value
    /// * `line`  - The line of the return
    ///
    /// # Returns
    ///
    /// The procedure, or None, with an error recorded, outside one.
    pub fn note_return(&mut self, gives: bool, line: usize) -> Option<usize> {
        let Some(index) = self.current_proc else {
            self.error(line, "return is only allowed in a procedure");
            return None;
        };
        let p = &self.procs[index];
        let message = match (p.ret, p.returns_value, gives) {
            (Some(t), _, false) => Some(format!(
                "{} returns a {}, so its return must give one",
                p.name, t
            )),
            (None, Some(true), false) => Some(format!(
                "{} returns a value elsewhere, so this return must give one",
                p.name
            )),
            (None, Some(false), true) => Some(format!(
                "{} returns nothing elsewhere, so this return can't give a \
                 value",
                p.name
            )),
            _ => None,
        };
        if let Some(message) = message {
            self.error(line, &message);
        }
        self.procs[index].returns_value.get_or_insert(gives);
        Some(index)
    }

    /// Check, once the whole script is resolved, that each result used is
    /// given, and that no procedure calls itself, directly or through
    /// others, unless the recursion setting allows it; mark those that do.
    pub fn check_procs(&mut self) {
        for (callee, line) in self.proc_values.clone() {
            if self.procs[callee].returns_value != Some(true) {
                let message = format!(
                    "{} returns nothing, so its result can't be used",
                    self.procs[callee].name
                );
                self.error(line, &message);
            }
        }
        for cycle in self.cycles() {
            for &(_, callee, _) in &cycle {
                self.procs[callee].recursive = true;
            }
            let line = cycle[0].2;
            let name = |r: &Resolver, i: usize| r.procs[i].name.clone();
            let mut message = format!("recursion: {}", name(self, cycle[0].0));
            for (i, &(caller, callee, at)) in cycle.iter().enumerate() {
                let what = match (caller == callee, i) {
                    (true, _) => "calls itself".to_string(),
                    (false, 0) => format!("calls {}", name(self, callee)),
                    (false, _) => {
                        format!(", which calls {}", name(self, callee))
                    }
                };
                let sep = if i == 0 || caller == callee { " " } else { "" };
                message += &format!("{}{} at line {}", sep, what, at);
            }
            match self.recursion {
                Recursion::Error => {
                    message += "; allow it with --recursion=allow";
                    self.error(line, &message);
                }
                Recursion::Warn => self.warn(line, &message),
                Recursion::Allow => {}
            }
        }
    }

    /// Find the cycles among the procedures' calls: one for each set of
    /// procedures that call one another, the shortest from its first
    /// procedure back to it, as the calls that make it.
    ///
    /// # Returns
    ///
    /// Each cycle, as its calls: the caller, the procedure called and the
    /// line, in order.
    fn cycles(&self) -> Vec<Vec<(usize, usize, usize)>> {
        let n = self.procs.len();
        // The first call from each procedure to each other, by line
        let mut edges: Vec<Vec<(usize, usize)>> = vec![Vec::new(); n];
        for &(caller, callee, line) in &self.proc_calls {
            if let Some(caller) = caller {
                if !edges[caller].iter().any(|&(c, _)| c == callee) {
                    edges[caller].push((callee, line));
                }
            }
        }
        let mut done = vec![false; n];
        let mut cycles = Vec::new();
        for start in 0..n {
            if done[start] {
                continue;
            }
            // The shortest way back to start, breadth first
            let mut came: Vec<Option<(usize, usize)>> = vec![None; n];
            let mut queue = std::collections::VecDeque::from([start]);
            let mut back = None;
            while let Some(at) = queue.pop_front() {
                for &(next, line) in &edges[at] {
                    if next == start {
                        back = Some((at, line));
                        break;
                    }
                    if came[next].is_none() {
                        came[next] = Some((at, line));
                        queue.push_back(next);
                    }
                }
                if back.is_some() {
                    break;
                }
            }
            let Some((last, line)) = back else {
                continue;
            };
            let mut calls = vec![(last, start, line)];
            let mut at = last;
            while at != start {
                let (from, line) = came[at].expect("internal error: no path");
                calls.push((from, at, line));
                at = from;
            }
            calls.reverse();
            for &(caller, _, _) in &calls {
                done[caller] = true;
            }
            cycles.push(calls);
        }
        cycles
    }

    /// Give what the resolver knows of every procedure.
    ///
    /// # Returns
    ///
    /// The procedures, by index.
    pub fn procs(&self) -> &[ProcInfo] {
        &self.procs
    }

    /// Declare a CRC in the current block.
    ///
    /// # Arguments
    ///
    /// * `name`   - Its name
    /// * `line`   - The line of the declaration
    /// * `params` - Its parameters
    pub fn declare_crc(&mut self, name: &str, line: usize, params: CrcParams) {
        if self.proc_named(name).is_some() {
            self.error(
                line,
                &format!(
                    "a CRC can't be called \"{}\", which is a procedure's name",
                    name
                ),
            );
        }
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
    ) -> Option<(FunctionRef, Option<Size>)> {
        // A procedure takes a value for each of its parameters
        if let Some(index) = self.proc_named(name) {
            let p = &self.procs[index];
            let message = if kinds.len() != p.arg_slots.len() {
                Some(format!(
                    "{} takes {} argument{}, not {}",
                    name,
                    p.arg_slots.len(),
                    if p.arg_slots.len() == 1 { "" } else { "s" },
                    kinds.len()
                ))
            } else if kinds.contains(&ArgKind::Word) {
                Some(format!("{} takes values, not words", name))
            } else {
                None
            };
            if let Some(message) = message {
                self.error(line, &message);
                return None;
            }
            let result = self.slots[p.result_slot].max_len;
            return Some((FunctionRef::Proc(index), result));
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
                Some(Size::bytes(params.bytes() as u64)),
            ),
            None => match self.functions.get(name) {
                Some(f) => (
                    f.args.clone(),
                    f.min_args,
                    FunctionRef::Table(name.to_string()),
                    f.max_len.map(|n| Size::bytes(n as u64)),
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
        self.error_lines.push(line);
    }

    /// Give the line of the first error found.
    ///
    /// # Returns
    ///
    /// The line, or None if there are no errors.
    pub fn first_error_line(&self) -> Option<usize> {
        self.error_lines.first().copied()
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
    pub fn note_scratch(&mut self, bytes: Size) {
        self.scratch_size = self.scratch_size.most(bytes);
    }

    /// Give the most bytes any command joins in the scratch buffer.
    ///
    /// # Returns
    ///
    /// The number.
    pub fn scratch_size(&self) -> Size {
        self.scratch_size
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
