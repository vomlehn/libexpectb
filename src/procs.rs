//! Procedures written in a script, as expect(1)'s Tcl `proc` gives:
//! `fn name($a, $b: T) -> T { ... }`, declared at the top of the script,
//! run with `call name(...)`, and left with `return`.
//!
//! A procedure's parameters, the names its body binds and its result
//! each have a slot of their own, made before the run, as a block's names
//! do; a call copies its arguments into hidden slots, which the body's
//! first commands assign to the parameters, so a parameter is typed and
//! checked as any assignment is. Nothing is allocated by a call, unless
//! the procedure is recursive, which the parser refuses unless asked:
//! then a call saves the body's slots, and puts them back at its return.

use crate::cmd::{
    check_typed, stored_type, Assign, CallArg, CallExpr, Cmd, Cmds, Source,
};
use crate::expr::{NumKind, Type};
use crate::grammar_help::Decl;
use crate::matcher::MatchSizing;
use crate::resolve::{Resolver, Size, XtceDecl};
use crate::value::{NameRef, Piece, Ty, Value, ValueExpr};
use crate::xtce::XtceType;
use crate::{Expectb, ExpectbExecutorError};
use std::fmt;
use std::ops::Range;

/// The deepest that calls of procedures may nest, Tcl's default
/// recursion limit, which also keeps a script that recurses without end
/// from overflowing the stack of the thread that runs it
pub const MAX_DEPTH: usize = 1000;

/// A procedure's declaration: `fn name(params) -> type { ... }`.
#[derive(Clone)]
pub struct FnDecl {
    /// Its name
    name: String,
    /// The line of the declaration
    line: usize,
    /// Each parameter as written, its name and its type, if any, for
    /// writing the declaration out again
    params: Vec<(String, Option<String>)>,
    /// The type it returns, after `->`, if any
    ret: Option<Type>,
    /// The hidden names its arguments are bound to in the body
    args: Vec<NameRef>,
    /// Each parameter's built-in type, if it has one, which its argument
    /// is given as it is stored, as a literal fits the type it meets; one
    /// of an XTCE parameter type has the type it is held as, once declared
    arg_types: Vec<Option<Type>>,
    /// Each parameter's XTCE type, as written, if it has one
    xtce_types: Vec<Option<crate::xtce::XtceRef>>,
    /// The body: an assignment of each argument to its parameter, then
    /// the commands written
    body: Cmds,
    /// How many of the body's commands are the parameters' assignments
    prologue: usize,
    /// Its index among the script's procedures, once declared
    index: Option<usize>,
    /// The slot each argument is given in, once resolved
    arg_slots: Vec<usize>,
    /// The slot its returns put their value in, once resolved
    result_slot: usize,
    /// True once resolved if its returns give a value
    returns_value: bool,
    /// True once resolved if it calls itself, directly or through others
    recursive: bool,
    /// The slots its body binds, which a call saves if it recurses
    body_slots: Range<usize>,
    /// The value of its result's slot, once resolved, which a call whose
    /// result is kept copies, made before the run so that copying it
    /// allocates nothing
    result: ValueExpr,
}

impl FnDecl {
    /// Make a procedure's declaration.
    ///
    /// # Arguments
    ///
    /// * `name`   - Its name
    /// * `line`   - The line of the declaration
    /// * `params` - Each parameter: its name, and its type if it has one
    /// * `ret`    - The type it returns, after `->`, if any
    /// * `cmds`   - The commands of its body
    ///
    /// # Returns
    ///
    /// The declaration.
    ///
    /// # Errors
    ///
    /// Returns what is wrong with a parameter's type.
    pub fn new(
        name: &str,
        line: usize,
        params: Vec<(NameRef, Option<Decl>)>,
        ret: Option<Type>,
        cmds: Cmds,
    ) -> Result<FnDecl, &'static str> {
        let mut body = Cmds::new();
        let mut args = Vec::new();
        let mut written = Vec::new();
        let mut arg_types = Vec::new();
        let mut xtce_types = Vec::new();
        for (i, (param, decl)) in params.into_iter().enumerate() {
            // The argument is bound to a name no script can write
            let arg = NameRef::new(&format!("{}#{}", name, i + 1), line);
            let source = Source::Value(ValueExpr::at_line(
                vec![Piece::Name(arg.clone())],
                line,
            ));
            let ty = decl.as_ref().map(|d| match d {
                Decl::Type(t) => t.to_string(),
                Decl::Container(c) => c.path.clone(),
            });
            written.push((param.name.clone(), ty));
            arg_types.push(match decl {
                Some(Decl::Type(t)) => Some(t),
                _ => None,
            });
            xtce_types.push(match &decl {
                Some(Decl::Container(c)) => Some(c.clone()),
                _ => None,
            });
            let assign = match decl {
                Some(Decl::Container(c)) => {
                    Assign::of_container(param, c, source)
                }
                Some(Decl::Type(t)) => Assign::typed(param, Some(t), source)?,
                None => Assign::typed(param, None, source)?,
            };
            body.push_at(Box::new(assign), line);
            args.push(arg);
        }
        let prologue = body.len();
        body.append(cmds);
        Ok(FnDecl {
            name: name.to_string(),
            line,
            params: written,
            ret,
            args,
            arg_types,
            xtce_types,
            body,
            prologue,
            index: None,
            arg_slots: Vec::new(),
            result_slot: 0,
            returns_value: false,
            recursive: false,
            body_slots: 0..0,
            result: ValueExpr::new(Vec::new()),
        })
    }

    /// Declare the procedure to the resolver, before anything is
    /// resolved, so that it can be called before its declaration.
    ///
    /// # Arguments
    ///
    /// * `r` - The resolver
    pub(crate) fn declare(&mut self, r: &mut Resolver) {
        // A parameter of an XTCE parameter type is held as a number of the
        // type it is encoded as, or an array of them, or bytes
        if r.has_xtce() {
            for (ty, x) in self.arg_types.iter_mut().zip(&self.xtce_types) {
                let Some(x) = x else {
                    continue;
                };
                let mut x = x.clone();
                if let Some(XtceDecl::ParameterType(t)) = r.xtce_decl(&mut x) {
                    *ty = match t {
                        XtceType::Num(t) => Some(Type::Num(t)),
                        XtceType::Array(t, n) => Some(Type::Array(t, n)),
                        XtceType::Bytes(_) => Some(Type::Bytes),
                        XtceType::Aggregate(_) => None,
                    };
                }
            }
        }
        self.index = Some(r.declare_proc(
            &self.name,
            self.line,
            self.arg_types.clone(),
            self.ret,
        ));
    }

    /// Take what the resolver worked out about the procedure, once the
    /// whole script is resolved.
    ///
    /// # Arguments
    ///
    /// * `r` - The resolver
    pub(crate) fn settle(&mut self, r: &Resolver) {
        if let Some(index) = self.index {
            let info = r.proc_info(index);
            self.arg_slots = info.arg_slots.clone();
            self.result_slot = info.result_slot;
            self.returns_value = info.returns_value == Some(true);
            self.recursive = info.recursive;
            self.body_slots = info.body_slots.clone();
            let mut result = NameRef::new(&self.name, self.line);
            result.slot = self.result_slot;
            self.result =
                ValueExpr::at_line(vec![Piece::Name(result)], self.line);
        }
    }
}

impl fmt::Display for FnDecl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "fn {}(", self.name)?;
        for (i, (name, ty)) in self.params.iter().enumerate() {
            if i > 0 {
                write!(f, ", ")?;
            }
            write!(f, "${}", name)?;
            if let Some(ty) = ty {
                write!(f, ": {}", ty)?;
            }
        }
        write!(f, ")")?;
        if let Some(ret) = self.ret {
            write!(f, " -> {}", ret)?;
        }
        write!(f, " {{")?;
        for cmd in &self.body.as_slice()[self.prologue..] {
            write!(f, " {}", cmd)?;
        }
        write!(f, " }}")
    }
}

impl Cmd for FnDecl {
    /// A procedure that doesn't recurse runs in its slots, made before
    /// the run; one that does saves them at each call
    fn runs_without_allocating(&self) -> bool {
        !self.recursive
    }

    fn execute(
        &self,
        _expectb: &mut Expectb,
    ) -> Result<bool, ExpectbExecutorError> {
        // A declaration does nothing where it is; a call runs the body
        Ok(false)
    }

    fn resolve(&mut self, r: &mut Resolver) {
        let index = match self.index {
            Some(index) if r.at_top_level() => index,
            _ => {
                r.error(
                    self.line,
                    &format!(
                        "fn {} is in a block or a procedure: a procedure is \
                         declared only at the top level of the script",
                        self.name
                    ),
                );
                return;
            }
        };
        let scope = r.enter_proc(index, &mut self.args);
        r.push();
        self.body.resolve(r);
        r.pop();
        r.leave_proc(scope);
    }

    fn match_sizing(&self) -> MatchSizing {
        self.body.match_sizing()
    }

    fn blocks(&self) -> Vec<&Cmds> {
        vec![&self.body]
    }

    fn procedure(&self) -> Option<&FnDecl> {
        Some(self)
    }

    fn procedure_mut(&mut self) -> Option<&mut FnDecl> {
        Some(self)
    }
}

/// `return;` or `return value;`, which ends the procedure it is in.
#[derive(Clone, Debug)]
pub struct Return {
    /// The value it gives, if any
    value: Option<ValueExpr>,
    /// The line it is on
    line: usize,
    /// The type the procedure returns, once resolved, if it has one
    ret: Option<Type>,
    /// The slot the value goes in, once resolved
    result_slot: Option<usize>,
    /// True once resolved if the value has a longest length
    bounded: bool,
}

impl Return {
    /// Make a return.
    ///
    /// # Arguments
    ///
    /// * `value` - The value it gives, if any
    /// * `line`  - The line it is on
    ///
    /// # Returns
    ///
    /// The command.
    pub fn new(value: Option<ValueExpr>, line: usize) -> Return {
        Return {
            value,
            line,
            ret: None,
            result_slot: None,
            bounded: false,
        }
    }
}

impl fmt::Display for Return {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.value {
            None => write!(f, "return;"),
            Some(value) => write!(f, "return {};", value),
        }
    }
}

impl Cmd for Return {
    /// No value, or one with a longest length, stored in the result's
    /// slot
    fn runs_without_allocating(&self) -> bool {
        self.value.is_none() || self.bounded
    }

    fn execute(
        &self,
        expectb: &mut Expectb,
    ) -> Result<bool, ExpectbExecutorError> {
        if let (Some(value), Some(slot)) = (&self.value, self.result_slot) {
            value.run_calls(expectb)?;
            value.store(expectb, slot, self.ret)?;
        }
        // Unwound to the call, which ends the procedure
        Err(ExpectbExecutorError::Return)
    }

    fn resolve(&mut self, r: &mut Resolver) {
        let Some(index) = r.note_return(self.value.is_some(), self.line) else {
            if let Some(value) = &mut self.value {
                value.resolve(r);
            }
            return;
        };
        let (ret, slot) = {
            let info = r.proc_info(index);
            (info.ret, info.result_slot)
        };
        self.ret = ret;
        let Some(value) = &mut self.value else {
            return;
        };
        let info = value.resolve(r);
        if let Some(want) = ret {
            check_typed(r, info.ty, want, self.line);
        }
        let vty = stored_type(info.ty, ret);
        let len = match vty {
            Ty::Num(NumKind::Typed(t)) => {
                Some(Size::bytes(t.prim.size() as u64))
            }
            Ty::Array(Some(NumKind::Typed(t)), n) => {
                Some(Size::bytes((t.prim.size() * n) as u64))
            }
            _ => info.len,
        };
        let first = r.slot(slot).max_len == Some(Size::default())
            && r.slot(slot).vty == Ty::Unknown;
        r.widen_slot(slot, len);
        r.widen_slot_type(slot, vty, first);
        self.bounded = len.is_some();
        self.result_slot = Some(slot);
    }
}

/// Call a procedure: copy each argument into its hidden slot, run the
/// body, and put what it returns in a slot, if the call's result is kept.
/// A recursive procedure's slots are saved first, and put back after.
///
/// # Arguments
///
/// * `expectb` - The running script
/// * `index`   - The procedure
/// * `call`    - The call
/// * `target`  - The slot its result goes in, if it is kept
///
/// # Errors
///
/// Returns an error if an argument can't be worked out, calls nest too
/// deep, or a command of the body fails.
pub(crate) fn call_proc(
    expectb: &mut Expectb,
    index: usize,
    call: &CallExpr,
    target: Option<usize>,
) -> Result<(), ExpectbExecutorError> {
    // The script is shared, so holding it costs a count, not a copy
    let script = expectb.script();
    let decl = script.procedure(index).ok_or_else(|| {
        ExpectbExecutorError::AtLine(
            call.line(),
            "the procedure called isn't in the script".to_string(),
        )
    })?;
    let args = call.args().iter().zip(&decl.arg_slots).zip(&decl.arg_types);
    for ((arg, &slot), &ty) in args {
        if let CallArg::Value(v) = arg {
            v.run_calls(expectb)?;
            v.store(expectb, slot, ty)?;
        }
    }
    expectb.enter_call(&decl.name, call.line())?;
    let saved = match decl.recursive {
        true => Some(expectb.save_slots(decl.body_slots.clone())),
        false => None,
    };
    if decl.returns_value {
        // What falling off the end of the body gives
        expectb.set_value(decl.result_slot, Value::NoneValue);
    }
    let ran = decl.body.execute(expectb);
    if let Some(saved) = saved {
        expectb.restore_slots(decl.body_slots.clone(), saved);
    }
    expectb.leave_call();
    match ran {
        Ok(_) | Err(ExpectbExecutorError::Return) => {}
        Err(e) => return Err(e),
    }
    if let Some(target) = target {
        decl.result.store(expectb, target, None)?;
    }
    Ok(())
}
