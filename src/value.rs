//! Values, the names that hold them, and the expressions that compute
//! them: what a script binds with `$name =`, sends, compares and prints.
//!
//! A value is bytes, or the result of an expect or match that didn't
//! match, which keeps the bytes that came: `nomatch`, `timeout` or `eof`.
//! It may also be a number of a built-in type, or an array of them, as
//! expressions give; `config` gives numbers and `none`, and `pattern`
//! binds a pattern.
//!
//! An expression is worked out over views of what it uses, borrowed from
//! the names and the script, so that joining, slicing and comparing
//! copy nothing: only storing a value in a name, or sending it, copies
//! its bytes, into room made before the script runs.

use crate::cmd::CallExpr;
use crate::expr::{
    common_kind, unify_kinds, BinOp, Num, NumKind, NumType, Prim, Type, UnOp,
    AS_PRECEDENCE, UNARY_PRECEDENCE,
};
use crate::pattern::Pattern;
use crate::resolve::{self, Resolver, Size};
use crate::{BytesKind, Expectb, ExpectbExecutorError};
use std::fmt;
use std::sync::Arc;

/// A value a name can hold.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    /// Bytes, as matched, sent or written in the script
    Bytes(Vec<u8>),
    /// Nothing matched: every pattern failed on these bytes
    NoMatch(Vec<u8>),
    /// The time, or the reads, ran out first, after these bytes
    Timeout(Vec<u8>),
    /// The input ended first, after these bytes
    Eof(Vec<u8>),
    /// More came than the command keeps, its max, with nothing matched:
    /// these bytes, all that it keeps
    Overrun(Vec<u8>),
    /// A number, from config
    Number(f64),
    /// A number of a built-in type, as an expression gives
    Num(Num),
    /// An array of numbers of one type, as an expression gives
    Array(ArrayValue),
    /// No value, as config gives for a setting with no limit
    NoneValue,
    /// A pattern, bound with `pattern`, shared so that binding it again
    /// copies nothing
    Pattern(Arc<Pattern>),
}

/// An array of numbers of one type.
#[derive(Clone, Debug, PartialEq)]
pub struct ArrayValue {
    /// The type of every element
    pub elem: NumType,
    /// The elements, each of that type
    pub data: Vec<Num>,
}

impl Value {
    /// Give up the bytes of a value of a kind that holds them.
    ///
    /// # Returns
    ///
    /// The bytes, or None for a value that has none.
    pub fn into_bytes(self) -> Option<Vec<u8>> {
        match self {
            Value::Bytes(b)
            | Value::NoMatch(b)
            | Value::Timeout(b)
            | Value::Eof(b)
            | Value::Overrun(b) => Some(b),
            _ => None,
        }
    }

    /// Give the bytes that go with a value of a kind that holds them.
    ///
    /// # Returns
    ///
    /// The bytes, or None for a value that has none.
    pub fn received(&self) -> Option<&[u8]> {
        match self {
            Value::Bytes(b)
            | Value::NoMatch(b)
            | Value::Timeout(b)
            | Value::Eof(b)
            | Value::Overrun(b) => Some(b),
            _ => None,
        }
    }

    /// Give the word for a value's kind, as it is written in a script.
    ///
    /// # Returns
    ///
    /// The word, such as "timeout", or "bytes".
    pub fn kind_word(&self) -> &'static str {
        match self {
            Value::Bytes(_) => "bytes",
            Value::NoMatch(_) => "nomatch",
            Value::Timeout(_) => "timeout",
            Value::Eof(_) => "eof",
            Value::Overrun(_) => "overrun",
            Value::Number(_) | Value::Num(_) => "a number",
            Value::Array(_) => "an array",
            Value::NoneValue => "none",
            Value::Pattern(_) => "a pattern",
        }
    }

    /// Compare two values as `==` does: bytes with bytes exactly, numbers
    /// as numbers, and a value of kind nomatch, timeout, eof or overrun
    /// equals only the word for its kind, whatever its bytes.
    ///
    /// # Arguments
    ///
    /// * `other` - The other value
    ///
    /// # Returns
    ///
    /// True if they are equal.
    pub fn equals(&self, other: &Value) -> bool {
        let num = |v: &Value| match v {
            Value::Number(x) => Some(Num::f64(*x)),
            Value::Num(n) => Some(*n),
            _ => None,
        };
        if let (Some(a), Some(b)) = (num(self), num(other)) {
            return a.binary(BinOp::Eq, b).is_ok_and(|r| r == Num::bool(true));
        }
        match (self, other) {
            (Value::Bytes(a), Value::Bytes(b)) => a == b,
            (Value::NoMatch(_), Value::NoMatch(_))
            | (Value::Timeout(_), Value::Timeout(_))
            | (Value::Eof(_), Value::Eof(_))
            | (Value::Overrun(_), Value::Overrun(_))
            | (Value::NoneValue, Value::NoneValue) => true,
            (Value::Array(a), Value::Array(b)) => a == b,
            _ => false,
        }
    }

    /// Write a value's bytes as they are, for `text()`: a kind other than
    /// bytes is written as its word, a space, then its bytes.
    ///
    /// # Arguments
    ///
    /// * `out` - Where to write
    pub fn write_text(&self, out: &mut Vec<u8>) {
        match self {
            Value::Bytes(b) => out.extend_from_slice(b),
            Value::NoMatch(b)
            | Value::Timeout(b)
            | Value::Eof(b)
            | Value::Overrun(b) => {
                out.extend_from_slice(self.kind_word().as_bytes());
                out.push(b' ');
                out.extend_from_slice(b);
            }
            other => out.extend_from_slice(other.to_string().as_bytes()),
        }
    }
}

/// Write bytes as a hex string, as `0x[61 62]`, or `0x[]` when empty,
/// as a script writes them.
///
/// # Arguments
///
/// * `f`     - Where to write
/// * `bytes` - The bytes
///
/// # Errors
///
/// Returns an error if the writing fails.
pub(crate) fn fmt_hex(f: &mut fmt::Formatter<'_>, bytes: &[u8]) -> fmt::Result {
    write!(f, "0x[")?;
    for (i, byte) in bytes.iter().enumerate() {
        if i > 0 {
            write!(f, " ")?;
        }
        write!(f, "{:02x}", byte)?;
    }
    write!(f, "]")
}

/// Write the elements of an array, as `[1, 2, 3]`.
///
/// # Arguments
///
/// * `f`    - Where to write
/// * `nums` - The elements
///
/// # Errors
///
/// Returns an error if the writing fails.
fn fmt_nums(f: &mut dyn fmt::Write, nums: &[Num]) -> fmt::Result {
    write!(f, "[")?;
    for (i, n) in nums.iter().enumerate() {
        if i > 0 {
            write!(f, ", ")?;
        }
        write!(f, "{}", n)?;
    }
    write!(f, "]")
}

impl fmt::Display for Value {
    /// Write a value as print shows it: bytes in hex, a kind other than
    /// bytes as its word followed by its bytes, numbers in decimal.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Value::Bytes(b) => fmt_hex(f, b),
            Value::NoMatch(b)
            | Value::Timeout(b)
            | Value::Eof(b)
            | Value::Overrun(b) => {
                write!(f, "{} ", self.kind_word())?;
                fmt_hex(f, b)
            }
            Value::Number(n) if n.fract() == 0.0 && n.abs() < 1e15 => {
                write!(f, "{}", *n as i64)
            }
            Value::Number(n) => write!(f, "{}", n),
            Value::Num(n) => write!(f, "{}", n),
            Value::Array(a) => fmt_nums(f, &a.data),
            Value::NoneValue => write!(f, "none"),
            Value::Pattern(p) => write!(f, "{}", p),
        }
    }
}

/// What a name holds, as far as the parser can tell.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum NameType {
    /// A value: bytes, or nomatch, timeout or eof, or a number
    Value,
    /// A pattern, bound with `pattern`
    Pattern,
}

/// The type of a value, as far as the parser can tell, for the errors
/// it can find before the script runs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Ty {
    /// Not known until the script runs, as a call's result isn't
    Unknown,
    /// Bytes, or nomatch, timeout or eof with their bytes
    Bytes,
    /// The word for a kind, or none
    Other,
    /// A number
    Num(NumKind),
    /// An array of numbers, with its element type if that is known, and
    /// its longest length
    Array(Option<NumKind>, usize),
    /// The bytes of an XTCE container, by its handle, whose fields can be
    /// read as `$v.Field`
    Container(crate::xtce::XtceId),
}

/// A use of a name in the script, resolved to the slot that holds its
/// value when the script is parsed.
#[derive(Clone, Debug, PartialEq)]
pub struct NameRef {
    /// The name, without its `$`
    pub name: String,
    /// The line it is on
    pub line: usize,
    /// The slot that holds its value, set when names are resolved
    pub slot: usize,
}

impl NameRef {
    /// Make a use of a name, not yet resolved.
    ///
    /// # Arguments
    ///
    /// * `name` - The name, without its `$`
    /// * `line` - The line it is on
    ///
    /// # Returns
    ///
    /// The use.
    pub fn new(name: &str, line: usize) -> NameRef {
        NameRef {
            name: name.to_string(),
            line,
            slot: usize::MAX,
        }
    }

    /// Give the value the name holds now.
    ///
    /// # Arguments
    ///
    /// * `expectb` - The running script
    ///
    /// # Returns
    ///
    /// The value.
    pub fn get<'a>(&self, expectb: &'a Expectb) -> &'a Value {
        expectb.value(self.slot)
    }
}

impl fmt::Display for NameRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "${}", self.name)
    }
}

/// An expression: one piece of a value written in a script. Pieces
/// written next to each other are joined.
#[derive(Clone, Debug)]
pub enum Piece {
    /// Bytes written in the script, from a hex or text string
    Literal(Vec<u8>),
    /// A name's value
    Name(NameRef),
    /// The word for a kind, `nomatch`, `timeout` or `eof`, or `none`,
    /// for comparing
    Kind(Value),
    /// A number written in the script, or `true` or `false`
    Number(Num),
    /// A unary operator, with the line it is on
    Unary(UnOp, Box<Piece>, usize),
    /// A binary operator, with the line it is on
    Binary(BinOp, Box<Piece>, Box<Piece>, usize),
    /// A conversion with `as`, with the line it is on
    As(Box<Piece>, Type, usize),
    /// A conversion with `as` to an XTCE parameter type, by its path: the
    /// built-in type the XTCE type is held as, once resolved, and the line
    /// it is on; the result is checked to be a value of the XTCE type
    AsXtce(Box<Piece>, Box<crate::xtce::XtceRef>, Type, usize),
    /// Indexing, `a[i]`, with the line it is on
    Index(Box<Piece>, Box<Piece>, usize),
    /// A slice, `a[i..j]`: the bounds, each optional, whether the end is
    /// inclusive, and the line it is on
    Slice(
        Box<Piece>,
        Option<Box<Piece>>,
        Option<Box<Piece>>,
        bool,
        usize,
    ),
    /// An array, `[a, b, c]`, with the line it is on
    Array(Vec<Piece>, usize),
    /// Pieces joined inside parentheses
    Group(ValueExpr),
    /// A call, with the slot its result is stored in when the expression
    /// is worked out
    Call(Box<CallExpr>, usize),
    /// An XTCE parameter's current value
    Xtce(crate::xtce::XtceRef),
    /// A field of a value of an XTCE container's type, `$v.Field`: the
    /// value, the field, the container, and the slot its value is
    /// decoded into before the expression is worked out
    Member(Box<Piece>, crate::xtce::XtceRef, crate::xtce::XtceId, usize),
    /// An XTCE aggregate, read whole, as print shows it: each member's
    /// name and value, and the line it is on. It is made when a script is
    /// resolved, from an aggregate parameter or field, and is no value
    /// but for print
    Record(Vec<(String, ValueExpr)>, usize),
}

/// How tightly a piece that is no operator binds
const ATOM_PRECEDENCE: u8 = 13;

/// How tightly indexing binds
const INDEX_PRECEDENCE: u8 = 12;

impl Piece {
    /// Give how tightly the piece binds, to know where Display needs
    /// parentheses.
    ///
    /// # Returns
    ///
    /// The precedence.
    fn precedence(&self) -> u8 {
        match self {
            Piece::Binary(op, ..) => op.precedence(),
            Piece::As(..) | Piece::AsXtce(..) => AS_PRECEDENCE,
            Piece::Unary(..) => UNARY_PRECEDENCE,
            Piece::Index(..) | Piece::Slice(..) | Piece::Member(..) => {
                INDEX_PRECEDENCE
            }
            _ => ATOM_PRECEDENCE,
        }
    }

    /// Say whether the piece, written as Display writes it, starts with
    /// `-` or `[`, which after another piece would continue that one
    /// rather than start a new piece.
    ///
    /// # Returns
    ///
    /// True if it does.
    fn starts_ambiguously(&self) -> bool {
        match self {
            Piece::Unary(UnOp::Neg, ..) | Piece::Array(..) => true,
            Piece::Binary(op, a, ..) => {
                a.precedence() >= op.precedence() && a.starts_ambiguously()
            }
            Piece::As(x, ..) | Piece::AsXtce(x, ..) => {
                x.precedence() >= AS_PRECEDENCE && x.starts_ambiguously()
            }
            Piece::Index(b, ..)
            | Piece::Slice(b, ..)
            | Piece::Member(b, ..) => b.starts_ambiguously(),
            _ => false,
        }
    }

    /// Write the piece, in parentheses if it binds less tightly than its
    /// place needs.
    ///
    /// # Arguments
    ///
    /// * `f`   - Where to write
    /// * `min` - How tightly its place needs it to bind
    ///
    /// # Errors
    ///
    /// Returns an error if the writing fails.
    fn fmt_at(&self, f: &mut fmt::Formatter<'_>, min: u8) -> fmt::Result {
        match self.precedence() < min {
            true => write!(f, "({})", self),
            false => write!(f, "{}", self),
        }
    }

    /// Say whether the piece has a call in it.
    ///
    /// # Returns
    ///
    /// True if it does.
    fn has_call(&self) -> bool {
        match self {
            Piece::Call(..) | Piece::Member(..) => true,
            Piece::Unary(_, x, _)
            | Piece::As(x, _, _)
            | Piece::AsXtce(x, ..) => x.has_call(),
            Piece::Binary(_, a, b, _) | Piece::Index(a, b, _) => {
                a.has_call() || b.has_call()
            }
            Piece::Slice(b, s, t, _, _) => {
                b.has_call()
                    || s.as_ref().is_some_and(|s| s.has_call())
                    || t.as_ref().is_some_and(|t| t.has_call())
            }
            Piece::Array(ps, _) => ps.iter().any(Piece::has_call),
            Piece::Group(v) => v.pieces.iter().any(Piece::has_call),
            Piece::Record(members, _) => members
                .iter()
                .any(|(_, m)| m.pieces.iter().any(Piece::has_call)),
            _ => false,
        }
    }

    /// Visit each name the piece uses, and each call's result.
    ///
    /// # Arguments
    ///
    /// * `f` - Called with the slot of each
    fn for_each_slot(&self, f: &mut dyn FnMut(usize)) {
        match self {
            Piece::Name(n) => f(n.slot),
            Piece::Call(_, slot) => f(*slot),
            Piece::Member(b, ..) => b.for_each_slot(f),
            Piece::Unary(_, x, _)
            | Piece::As(x, _, _)
            | Piece::AsXtce(x, ..) => x.for_each_slot(f),
            Piece::Binary(_, a, b, _) | Piece::Index(a, b, _) => {
                a.for_each_slot(f);
                b.for_each_slot(f);
            }
            Piece::Slice(b, s, t, _, _) => {
                b.for_each_slot(f);
                if let Some(s) = s {
                    s.for_each_slot(f);
                }
                if let Some(t) = t {
                    t.for_each_slot(f);
                }
            }
            Piece::Array(ps, _) => ps.iter().for_each(|p| p.for_each_slot(f)),
            Piece::Group(v) => v.pieces.iter().for_each(|p| p.for_each_slot(f)),
            Piece::Record(members, _) => {
                for (_, m) in members {
                    m.pieces.iter().for_each(|p| p.for_each_slot(f));
                }
            }
            _ => {}
        }
    }

    /// Work out the piece when the script is parsed, if it is made only
    /// of numbers written in the script, as `within`, `max` and `sleep`
    /// take.
    ///
    /// # Returns
    ///
    /// The number.
    ///
    /// # Errors
    ///
    /// Returns an error if it isn't a constant number, or working it out
    /// fails.
    pub fn constant(&self) -> Result<Num, String> {
        self.constant_with(&|_| None)
    }

    /// Work out the piece when the script is parsed, as constant() does,
    /// with the values of the variables given to the script, which are
    /// known then.
    ///
    /// # Arguments
    ///
    /// * `given` - Gives a variable's value as a number, or None if it
    ///             isn't one given to the script, or isn't a number
    ///
    /// # Returns
    ///
    /// The number.
    ///
    /// # Errors
    ///
    /// Returns an error if it isn't a constant number, or working it out
    /// fails.
    pub fn constant_with(
        &self,
        given: &dyn Fn(&str) -> Option<Num>,
    ) -> Result<Num, String> {
        self.constant_or_why(given).map_err(|e| match e {
            ConstError::NotConstant(m)
            | ConstError::Overflow(m)
            | ConstError::Failed(m) => m,
        })
    }

    /// Work out the piece when the script is parsed, as constant_with()
    /// does, saying whether it isn't a constant or is one that can't be
    /// worked out, as one that overflows.
    ///
    /// # Arguments
    ///
    /// * `given` - Gives a variable's value as a number, or None if it
    ///             isn't one given to the script, or isn't a number
    ///
    /// # Returns
    ///
    /// The number.
    ///
    /// # Errors
    ///
    /// Returns why there is no number.
    pub fn constant_or_why(
        &self,
        given: &dyn Fn(&str) -> Option<Num>,
    ) -> Result<Num, ConstError> {
        let constant = |p: &Piece| p.constant_or_why(given);
        let not = |m: &str| Err(ConstError::NotConstant(m.to_string()));
        match self {
            Piece::Number(n) => Ok(*n),
            Piece::Name(name) => given(&name.name).ok_or_else(|| {
                ConstError::NotConstant(format!(
                    "{} isn't known when the script is parsed: only a \
                     variable given to the script, with a number, is",
                    name
                ))
            }),
            Piece::Unary(op, x, _) => {
                constant(x)?.unary(*op).map_err(ConstError::arithmetic)
            }
            Piece::Binary(BinOp::And | BinOp::Or, ..) => {
                not("a constant number is wanted, not a bool")
            }
            Piece::Binary(op, a, b, _) => constant(a)?
                .binary(*op, constant(b)?)
                .map_err(ConstError::arithmetic),
            Piece::As(x, Type::Num(t), _) => {
                constant(x)?.cast(*t).map_err(ConstError::arithmetic)
            }
            Piece::Group(v) => match v.pieces.as_slice() {
                [p] => constant(p),
                _ => not("a constant number is wanted, not bytes"),
            },
            _ => not("a number, or numbers, operators and variables given \
                      to the script, is wanted here; bytes aren't known \
                      until the script runs"),
        }
    }
}

/// Why a value has no number when the script is parsed.
#[derive(Clone, Debug, PartialEq)]
pub enum ConstError {
    /// It isn't known until the script runs, as a name's value isn't
    NotConstant(String),
    /// It is made of constants, but its arithmetic overflows; it would
    /// fail when the script ran, too
    Overflow(String),
    /// It is made of constants, but working it out fails otherwise, as
    /// when it divides by zero or mixes kinds of number
    Failed(String),
}

impl ConstError {
    /// Classify an error from arithmetic on constants.
    ///
    /// # Arguments
    ///
    /// * `message` - The error's message
    ///
    /// # Returns
    ///
    /// An overflow, if it is one, or else a failure.
    fn arithmetic(message: String) -> ConstError {
        match crate::expr::is_overflow(&message) {
            true => ConstError::Overflow(message),
            false => ConstError::Failed(message),
        }
    }
}

impl fmt::Display for Piece {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Piece::Literal(b) => fmt_hex(f, b),
            Piece::Name(name) => write!(f, "{}", name),
            Piece::Kind(kind) => write!(f, "{}", kind.kind_word()),
            Piece::Number(n) => match n.kind {
                NumKind::Float if n.to_string().contains(['.', 'e']) => {
                    write!(f, "{}", n)
                }
                NumKind::Float => write!(f, "{}.0", n),
                _ => write!(f, "{}", n),
            },
            Piece::Unary(op, x, _) => {
                write!(f, "{}", op.symbol())?;
                x.fmt_at(f, UNARY_PRECEDENCE)
            }
            Piece::Binary(op, a, b, _) => {
                let p = op.precedence();
                let left = match op.is_comparison() {
                    true => p + 1,
                    false => p,
                };
                a.fmt_at(f, left)?;
                write!(f, " {} ", op.symbol())?;
                b.fmt_at(f, p + 1)
            }
            Piece::As(x, ty, _) => {
                x.fmt_at(f, AS_PRECEDENCE)?;
                write!(f, " as {}", ty)
            }
            Piece::AsXtce(x, path, ..) => {
                x.fmt_at(f, AS_PRECEDENCE)?;
                write!(f, " as {}", path.path)
            }
            Piece::Index(b, i, _) => {
                b.fmt_at(f, INDEX_PRECEDENCE)?;
                write!(f, "[{}]", i)
            }
            Piece::Slice(b, s, t, inclusive, _) => {
                b.fmt_at(f, INDEX_PRECEDENCE)?;
                write!(f, "[")?;
                if let Some(s) = s {
                    write!(f, "{}", s)?;
                }
                write!(f, "{}", if *inclusive { "..=" } else { ".." })?;
                if let Some(t) = t {
                    write!(f, "{}", t)?;
                }
                write!(f, "]")
            }
            Piece::Array(ps, _) => {
                write!(f, "[")?;
                for (i, p) in ps.iter().enumerate() {
                    if i > 0 {
                        write!(f, ", ")?;
                    }
                    write!(f, "{}", p)?;
                }
                write!(f, "]")
            }
            Piece::Record(members, _) => {
                write!(f, "{{ ")?;
                for (i, (name, m)) in members.iter().enumerate() {
                    if i > 0 {
                        write!(f, ", ")?;
                    }
                    write!(f, "{}: {}", name, m)?;
                }
                write!(f, " }}")
            }
            Piece::Group(v) => write!(f, "({})", v),
            Piece::Call(c, _) => write!(f, "{}", c),
            Piece::Xtce(x) => write!(f, "{}", x),
            Piece::Member(b, field, ..) => {
                b.fmt_at(f, INDEX_PRECEDENCE)?;
                write!(f, ".{}", field.path)
            }
        }
    }
}

/// A value written in a script: one or more pieces, joined.
#[derive(Clone, Debug)]
pub struct ValueExpr {
    /// The pieces, in order
    pub pieces: Vec<Piece>,
    /// The line it is on, for errors
    pub line: usize,
}

/// What the parser can tell about a value.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Info {
    /// Its type
    pub ty: Ty,
    /// The longest it can be as bytes, or None if that isn't known
    pub len: Option<Size>,
}

impl Info {
    /// Make what is known of a value.
    ///
    /// # Arguments
    ///
    /// * `ty`  - Its type
    /// * `len` - The longest it can be as bytes
    ///
    /// # Returns
    ///
    /// The information.
    fn new(ty: Ty, len: Option<Size>) -> Info {
        Info { ty, len }
    }
}

/// The type of a bool
const BOOL: NumKind = NumKind::Typed(NumType::plain(Prim::Bool));

/// The type of a byte
const U8: NumType = NumType::plain(Prim::U8);

impl ValueExpr {
    /// Make a value from its pieces.
    ///
    /// # Arguments
    ///
    /// * `pieces` - The pieces
    ///
    /// # Returns
    ///
    /// The value expression.
    pub fn new(pieces: Vec<Piece>) -> ValueExpr {
        ValueExpr { pieces, line: 0 }
    }

    /// Make a value from its pieces, on a line.
    ///
    /// # Arguments
    ///
    /// * `pieces` - The pieces
    /// * `line`   - The line it is on
    ///
    /// # Returns
    ///
    /// The value expression.
    pub fn at_line(pieces: Vec<Piece>, line: usize) -> ValueExpr {
        ValueExpr { pieces, line }
    }

    /// Say whether the value is a single piece.
    ///
    /// # Returns
    ///
    /// True if it is.
    pub fn is_single(&self) -> bool {
        self.pieces.len() == 1
    }

    /// Give the bytes of a value written wholly in the script, as hex and
    /// text strings.
    ///
    /// # Returns
    ///
    /// The bytes, or None if any piece is something else.
    pub fn literal_bytes(&self) -> Option<Vec<u8>> {
        let mut bytes = Vec::new();
        for piece in &self.pieces {
            match piece {
                Piece::Literal(b) => bytes.extend_from_slice(b),
                _ => return None,
            }
        }
        Some(bytes)
    }

    /// Give the name, if the value is just one name.
    ///
    /// # Returns
    ///
    /// The name, or None.
    pub fn single_name(&self) -> Option<&NameRef> {
        match self.pieces.as_slice() {
            [Piece::Name(name)] => Some(name),
            _ => None,
        }
    }

    /// Resolve the names and calls the value uses, and find what the
    /// parser can tell of it, reporting the errors of type it finds.
    ///
    /// # Arguments
    ///
    /// * `r` - The resolver
    ///
    /// # Returns
    ///
    /// What is known of the value.
    pub(crate) fn resolve(&mut self, r: &mut Resolver) -> Info {
        let line = self.line;
        if let [piece] = self.pieces.as_mut_slice() {
            return resolve_piece(piece, r);
        }
        let mut len = Some(Size::default());
        for piece in &mut self.pieces {
            let info = resolve_piece(piece, r);
            check_joinable(r, info, line);
            len = resolve::plus(len, info.len);
        }
        Info::new(Ty::Bytes, len)
    }

    /// Resolve the value as bytes to send or join: as resolve(), and a
    /// single piece must be bytes too.
    ///
    /// # Arguments
    ///
    /// * `r` - The resolver
    ///
    /// # Returns
    ///
    /// The longest it can be, or None if that isn't known.
    pub(crate) fn resolve_bytes(&mut self, r: &mut Resolver) -> Option<Size> {
        let info = self.resolve(r);
        if self.is_single() {
            check_joinable(r, info, self.line);
        }
        info.len
    }

    /// Run the calls in the value, in order, storing each result for the
    /// value to use: a call on the right of `&&` or `||` runs only if the
    /// left side doesn't decide it.
    ///
    /// # Arguments
    ///
    /// * `expectb` - The running script
    ///
    /// # Errors
    ///
    /// Returns an error if a call fails.
    pub(crate) fn run_calls(
        &self,
        expectb: &mut Expectb,
    ) -> Result<(), ExpectbExecutorError> {
        for piece in &self.pieces {
            run_calls(piece, expectb)?;
        }
        Ok(())
    }

    /// Say whether any name the value uses holds bytes cut short because
    /// they were more than max keeps.
    ///
    /// # Arguments
    ///
    /// * `expectb` - The running script
    ///
    /// # Returns
    ///
    /// True if one does.
    fn any_truncated(&self, expectb: &Expectb) -> bool {
        let mut truncated = false;
        for piece in &self.pieces {
            piece.for_each_slot(&mut |slot| {
                truncated |= expectb.is_truncated(slot)
            });
        }
        truncated
    }

    /// Work out a value that must be a bool, as `if` takes.
    ///
    /// # Arguments
    ///
    /// * `expectb` - The running script
    ///
    /// # Returns
    ///
    /// The bool.
    ///
    /// # Errors
    ///
    /// Returns an error if it isn't a bool, or working it out fails.
    pub(crate) fn truth(
        &self,
        expectb: &Expectb,
    ) -> Result<bool, ExpectbExecutorError> {
        match self.pieces.as_slice() {
            [piece] => truth(piece, expectb, self.line),
            _ => Err(at(self.line, "a bool is wanted, not bytes".to_string())),
        }
    }

    /// Work out a value that must be a number.
    ///
    /// # Arguments
    ///
    /// * `expectb` - The running script
    ///
    /// # Returns
    ///
    /// The number.
    ///
    /// # Errors
    ///
    /// Returns an error if it isn't a number, or working it out fails.
    pub(crate) fn number(
        &self,
        expectb: &Expectb,
    ) -> Result<Num, ExpectbExecutorError> {
        match self.pieces.as_slice() {
            [piece] => num(piece, expectb, self.line),
            _ => Err(at(self.line, "a number is wanted, not bytes".into())),
        }
    }

    /// Give each element of the value, which must be an array of a given
    /// length, or at most that if `fewer`, in turn, as a whole XTCE array
    /// is set, and then each place past its end, up to that length, with
    /// no value.
    ///
    /// # Arguments
    ///
    /// * `expectb` - The running script
    /// * `len`     - The length it must have, or the most if `fewer`
    /// * `fewer`   - Whether it may have fewer elements
    /// * `f`       - Given each place's index, and its element, if any
    ///
    /// # Errors
    ///
    /// Returns an error if the value isn't such an array, working it out
    /// fails, or f gives a message.
    pub(crate) fn each_element(
        &self,
        expectb: &Expectb,
        len: usize,
        fewer: bool,
        mut f: impl FnMut(usize, Option<Num>) -> Result<(), String>,
    ) -> Result<(), ExpectbExecutorError> {
        let not_array = || {
            at(
                self.line,
                format!("it is set from an array of {} numbers", len),
            )
        };
        let [piece] = self.pieces.as_slice() else {
            return Err(not_array());
        };
        match eval(piece, expectb, self.line)? {
            Ev::Array(a) if a.len == len || (fewer && a.len < len) => {
                for i in 0..len {
                    let n = match i < a.len {
                        true => Some(a.get(i, expectb)?),
                        false => None,
                    };
                    f(i, n).map_err(|m| at(self.line, m))?;
                }
                Ok(())
            }
            Ev::Array(a) => Err(at(
                self.line,
                format!(
                    "it has {}{} elements, so can't be given an array of {}",
                    if fewer { "at most " } else { "" },
                    len,
                    a.len
                ),
            )),
            _ => Err(not_array()),
        }
    }

    /// Join the value's pieces as bytes, each number in its byte order.
    ///
    /// # Arguments
    ///
    /// * `expectb` - The running script
    /// * `out`     - Where the bytes go
    ///
    /// # Errors
    ///
    /// Returns an error naming a piece that isn't bytes and has no bytes
    /// to give, or if working out a piece fails.
    pub(crate) fn join_into(
        &self,
        expectb: &Expectb,
        out: &mut Vec<u8>,
    ) -> Result<(), ExpectbExecutorError> {
        self.join_encoded_into(expectb, out, &[])
    }

    /// Join the value's pieces into bytes, as join_into() does, but for
    /// those that are sent as the XTCE encodes them, as a calibrated value
    /// is, through its calibrator's inverse.
    ///
    /// # Arguments
    ///
    /// * `expectb` - The running script
    /// * `out`     - Where the bytes go, after any already there
    /// * `encoded` - Each piece sent as encoded, by its place, with the
    ///               handle of its XTCE parameter, field or type
    ///
    /// # Errors
    ///
    /// Returns an error if working out a piece fails, or a value can't be
    /// encoded.
    pub(crate) fn join_encoded_into(
        &self,
        expectb: &Expectb,
        out: &mut Vec<u8>,
        encoded: &[(usize, crate::xtce::XtceId)],
    ) -> Result<(), ExpectbExecutorError> {
        for (i, piece) in self.pieces.iter().enumerate() {
            if let Some((_, id)) = encoded.iter().find(|(at, _)| *at == i) {
                let Ev::Num(n) = eval(piece, expectb, self.line)? else {
                    return Err(at(
                        self.line,
                        format!("{} isn't a number to encode", piece),
                    ));
                };
                // A number is encoded in at most as many bytes as the
                // widest built-in type
                let mut word = [0u8; 8];
                let len = expectb
                    .xtce_ref()
                    .ok_or_else(|| {
                        at(self.line, "no XTCE to encode with".into())
                    })?
                    .encode(*id, crate::xtce::XtceValue::Num(n), &mut word)
                    .map_err(|e| {
                        at(self.line, format!("{} can't be sent: {}", piece, e))
                    })?;
                out.extend_from_slice(&word[..len]);
                continue;
            }
            piece_bytes(piece, expectb, self.line)?.visit(
                expectb,
                &mut |chunk| {
                    out.extend_from_slice(chunk);
                    Ok(())
                },
            )?;
        }
        Ok(())
    }

    /// Store the value in a name's slot, in the room made for it, giving
    /// it a type if the assignment has one.
    ///
    /// A single piece keeps its kind: a number stays a number, and a
    /// name's nomatch stays a nomatch. Pieces joined are bytes.
    ///
    /// # Arguments
    ///
    /// * `expectb` - The running script
    /// * `slot`    - The name's slot
    /// * `ty`      - The type the assignment gives it, if any
    ///
    /// # Errors
    ///
    /// Returns an error if the value doesn't have, or can't be given, the
    /// type, or working it out fails.
    pub(crate) fn store(
        &self,
        expectb: &mut Expectb,
        slot: usize,
        ty: Option<Type>,
    ) -> Result<(), ExpectbExecutorError> {
        let line = self.line;
        let truncated = self.any_truncated(expectb);
        let bytes_ok =
            matches!(ty, None | Some(Type::Bytes) | Some(Type::Container(_)));
        let [piece] = self.pieces.as_slice() else {
            if !bytes_ok {
                return Err(at(
                    line,
                    format!(
                        "pieces joined are bytes, so they can't be a {}",
                        ty.expect("internal error: no type")
                    ),
                ));
            }
            expectb.store_joined(slot, |expectb, out| {
                self.join_into(expectb, out)
            })?;
            expectb.set_truncated(slot, truncated);
            return Ok(());
        };
        // Bytes written in the script go straight in
        if let (Piece::Literal(bytes), true) = (piece, bytes_ok) {
            expectb.store_bytes(slot, BytesKind::Bytes, bytes);
            return Ok(());
        }
        let not_bytes = |what: &str| {
            Err(at(
                line,
                format!(
                    "{} can't be given the type {}",
                    what,
                    ty.expect("internal error: no type")
                ),
            ))
        };
        // A number from config, copied from a name, stays as it is
        if let (None, Some(&Value::Number(x))) = (ty, copied(piece, expectb)) {
            expectb.set_value(slot, Value::Number(x));
            return Ok(());
        }
        let kind = match eval(piece, expectb, line)? {
            Ev::Num(n) => {
                let n = match ty {
                    None => n.settle(),
                    Some(Type::Num(t)) => n.fit(t),
                    Some(_) => return not_bytes("a number"),
                }
                .map_err(|m| at(line, m))?;
                expectb.set_value(slot, Value::Num(n));
                return Ok(());
            }
            Ev::Array(a) => {
                let (elem, len) = (array_type(a, ty, expectb, line)?, a.len);
                return expectb.store_nums(slot, elem, |expectb, out| {
                    let Ev::Array(a) = eval(piece, expectb, line)? else {
                        unreachable!("internal error: no longer an array")
                    };
                    for i in 0..len {
                        out.push(
                            a.get(i, expectb)?
                                .fit(elem)
                                .map_err(|m| at(line, m))?,
                        );
                    }
                    Ok(())
                });
            }
            Ev::Other(_) | Ev::Bytes(_) if !bytes_ok => {
                return not_bytes("bytes")
            }
            Ev::Other(v) => match BytesKind::of(v) {
                Some(kind) => kind,
                None => {
                    // none, or a pattern: copying it allocates nothing
                    let v = v.clone();
                    expectb.set_value(slot, v);
                    return Ok(());
                }
            },
            Ev::Bytes(_) => BytesKind::Bytes,
        };
        // Bytes, which may be the slot's own, go through the scratch
        // buffer, keeping their kind
        expectb.store_joined(slot, |expectb, out| {
            match eval(piece, expectb, line)? {
                Ev::Other(v) => {
                    out.extend_from_slice(v.received().unwrap_or(&[]))
                }
                ev => to_bytes(ev, piece, expectb, line)?.visit(
                    expectb,
                    &mut |c| {
                        out.extend_from_slice(c);
                        Ok(())
                    },
                )?,
            }
            Ok(())
        })?;
        if kind != BytesKind::Bytes {
            let bytes = expectb.take_value_bytes(slot);
            expectb.set_value(slot, kind.wrap(bytes));
        }
        expectb.set_truncated(slot, truncated);
        Ok(())
    }

    /// Say whether the value is an XTCE field, or an aggregate of them,
    /// that the packet it was read from doesn't hold, as an element past
    /// the count the packet gives: each field of it is none.
    ///
    /// # Arguments
    ///
    /// * `expectb` - The running script
    ///
    /// # Returns
    ///
    /// True if it is.
    fn is_absent(&self, expectb: &Expectb) -> bool {
        match self.pieces.as_slice() {
            [Piece::Member(.., slot)] => {
                matches!(expectb.value(*slot), Value::NoneValue)
            }
            [Piece::Record(members, _)] => {
                !members.is_empty()
                    && members.iter().all(|(_, m)| m.is_absent(expectb))
            }
            _ => false,
        }
    }

    /// Write the value as print shows it: bytes in hex, numbers in
    /// decimal, and pieces joined as bytes.
    ///
    /// # Arguments
    ///
    /// * `expectb` - The running script
    /// * `out`     - Where to write
    ///
    /// # Errors
    ///
    /// Returns an error if working out the value, or the writing, fails.
    fn write_shown(
        &self,
        expectb: &Expectb,
        out: &mut dyn std::io::Write,
    ) -> Result<(), ExpectbExecutorError> {
        if let [Piece::Record(members, _)] = self.pieces.as_slice() {
            // An array of aggregates is shown as a list of them, as long
            // as the packet made it
            let list = members.iter().all(|(n, _)| n.starts_with('['));
            out.write_all(if list { b"[" } else { b"{ " })?;
            for (i, (name, m)) in members.iter().enumerate() {
                if list && m.is_absent(expectb) {
                    break;
                }
                if i > 0 {
                    out.write_all(b", ")?;
                }
                if !list {
                    write!(out, "{}: ", name)?;
                }
                m.write_shown(expectb, out)?;
            }
            out.write_all(if list { b"]" } else { b" }" })?;
            return Ok(());
        }
        if let [piece] = self.pieces.as_slice() {
            match eval(piece, expectb, self.line)? {
                Ev::Bytes(b) => return write_hex(out, b, expectb),
                Ev::Other(v) => write!(out, "{}", v)?,
                Ev::Num(n) => write!(out, "{}", n)?,
                Ev::Array(a) => write_array(out, a, expectb)?,
            }
            return Ok(());
        }
        let mut first = true;
        out.write_all(b"0x[")?;
        for piece in &self.pieces {
            piece_bytes(piece, expectb, self.line)?.visit(
                expectb,
                &mut |chunk| {
                    for byte in chunk {
                        match first {
                            true => write!(out, "{:02x}", byte)?,
                            false => write!(out, " {:02x}", byte)?,
                        }
                        first = false;
                    }
                    Ok(())
                },
            )?;
        }
        out.write_all(b"]")?;
        Ok(())
    }

    /// Write the value as `text()` shows it: bytes as they are, a kind
    /// other than bytes as its word, a space, then its bytes, and numbers
    /// in decimal.
    ///
    /// # Arguments
    ///
    /// * `expectb` - The running script
    /// * `out`     - Where to write
    ///
    /// # Errors
    ///
    /// Returns an error if working out the value, or the writing, fails.
    fn write_text(
        &self,
        expectb: &Expectb,
        out: &mut dyn std::io::Write,
    ) -> Result<(), ExpectbExecutorError> {
        if let [piece] = self.pieces.as_slice() {
            match eval(piece, expectb, self.line)? {
                Ev::Other(v) => match v.received() {
                    Some(b) => {
                        write!(out, "{} ", v.kind_word())?;
                        out.write_all(b)?;
                    }
                    None => write!(out, "{}", v)?,
                },
                Ev::Num(n) => write!(out, "{}", n)?,
                Ev::Array(a) => write_array(out, a, expectb)?,
                Ev::Bytes(b) => b.visit(expectb, &mut |chunk| {
                    out.write_all(chunk)?;
                    Ok(())
                })?,
            }
            return Ok(());
        }
        for piece in &self.pieces {
            piece_bytes(piece, expectb, self.line)?.visit(
                expectb,
                &mut |chunk| {
                    out.write_all(chunk)?;
                    Ok(())
                },
            )?;
        }
        Ok(())
    }
}

impl fmt::Display for ValueExpr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, piece) in self.pieces.iter().enumerate() {
            match (i, piece.starts_ambiguously()) {
                (0, _) => write!(f, "{}", piece)?,
                (_, true) => write!(f, " ({})", piece)?,
                (_, false) => write!(f, " {}", piece)?,
            }
        }
        Ok(())
    }
}

/// Give the value a piece copies as it is: a name's, or a call's.
///
/// # Arguments
///
/// * `piece`   - The piece
/// * `expectb` - The running script
///
/// # Returns
///
/// A copy of the value, or None for another piece.
fn copied<'a>(piece: &Piece, expectb: &'a Expectb) -> Option<&'a Value> {
    match piece {
        Piece::Name(n) => Some(n.get(expectb)),
        Piece::Call(_, slot) => Some(expectb.value(*slot)),
        _ => None,
    }
}

/// Make an error at a line.
///
/// # Arguments
///
/// * `line`    - The line
/// * `message` - What is wrong
///
/// # Returns
///
/// The error.
fn at(line: usize, message: String) -> ExpectbExecutorError {
    ExpectbExecutorError::AtLine(line, message)
}

/// A value as an expression works it out, borrowed from what it uses
/// wherever it can be, so that nothing is copied.
#[derive(Clone, Copy)]
pub(crate) enum Ev<'a> {
    /// A number
    Num(Num),
    /// Bytes
    Bytes(BytesEv<'a>),
    /// An array of numbers
    Array(ArrayEv<'a>),
    /// Any other value: nomatch, timeout or eof with their bytes, the
    /// word for a kind, none or a pattern
    Other(&'a Value),
}

/// Bytes, as a range of where they come from.
#[derive(Clone, Copy)]
pub(crate) struct BytesEv<'a> {
    /// Where they come from
    src: Src<'a>,
    /// The first byte of the range
    start: usize,
    /// Just past its last byte
    end: usize,
}

/// Where bytes come from.
#[derive(Clone, Copy)]
enum Src<'a> {
    /// Bytes held by a name or written in the script
    Flat(&'a [u8]),
    /// Pieces joined, worked out as they are needed, with the line they
    /// are on
    Joined(&'a [Piece], usize),
    /// A number's bytes, in its byte order
    Num(Num),
    /// An array's bytes, each element in the order of the element type
    Array(ArrayEv<'a>, NumType),
}

/// The type of a callback that takes bytes a chunk at a time
type Chunks<'f> = dyn FnMut(&[u8]) -> Result<(), ExpectbExecutorError> + 'f;

impl<'a> BytesEv<'a> {
    /// Make bytes from a slice.
    ///
    /// # Arguments
    ///
    /// * `bytes` - The slice
    ///
    /// # Returns
    ///
    /// The bytes.
    fn flat(bytes: &'a [u8]) -> BytesEv<'a> {
        BytesEv {
            src: Src::Flat(bytes),
            start: 0,
            end: bytes.len(),
        }
    }

    /// Give the number of bytes.
    ///
    /// # Returns
    ///
    /// The length.
    fn len(&self) -> usize {
        self.end - self.start
    }

    /// Give a range of the bytes.
    ///
    /// # Arguments
    ///
    /// * `from` - Its first byte
    /// * `to`   - Just past its last
    ///
    /// # Returns
    ///
    /// The bytes in the range.
    fn sub(&self, from: usize, to: usize) -> BytesEv<'a> {
        BytesEv {
            src: self.src,
            start: self.start + from,
            end: self.start + to,
        }
    }

    /// Give the bytes as one slice, if they are one.
    ///
    /// # Returns
    ///
    /// The slice, or None if they come from pieces, numbers or arrays.
    fn as_flat(&self) -> Option<&'a [u8]> {
        match self.src {
            Src::Flat(b) => Some(&b[self.start..self.end]),
            _ => None,
        }
    }

    /// Give each chunk of the bytes, in order.
    ///
    /// # Arguments
    ///
    /// * `expectb` - The running script
    /// * `f`       - Called with each chunk
    ///
    /// # Errors
    ///
    /// Returns an error if working out a piece fails, or f fails.
    fn visit(
        &self,
        expectb: &'a Expectb,
        f: &mut Chunks<'_>,
    ) -> Result<(), ExpectbExecutorError> {
        let (start, end) = (self.start, self.end);
        if start >= end {
            return Ok(());
        }
        match self.src {
            Src::Flat(b) => f(&b[start..end]),
            Src::Num(n) => {
                let mut word = [0u8; 8];
                n.encode(&mut word).map_err(|m| at(0, m))?;
                f(&word[start..end])
            }
            Src::Array(a, t) => {
                let size = t.prim.size();
                let mut word = [0u8; 8];
                for i in start / size..end.div_ceil(size) {
                    let n =
                        a.get(i, expectb)?.fit(t).map_err(|m| at(a.line, m))?;
                    n.encode(&mut word).map_err(|m| at(a.line, m))?;
                    let from = start.max(i * size) - i * size;
                    let to = end.min((i + 1) * size) - i * size;
                    f(&word[from..to])?;
                }
                Ok(())
            }
            Src::Joined(pieces, line) => {
                let mut offset = 0;
                for piece in pieces {
                    if offset >= end {
                        break;
                    }
                    let bytes = piece_bytes(piece, expectb, line)?;
                    let len = bytes.len();
                    let (from, to) = (start.max(offset), end.min(offset + len));
                    if from < to {
                        bytes
                            .sub(from - offset, to - offset)
                            .visit(expectb, f)?;
                    }
                    offset += len;
                }
                Ok(())
            }
        }
    }

    /// Give one of the bytes.
    ///
    /// # Arguments
    ///
    /// * `i`       - Which, from 0
    /// * `expectb` - The running script
    ///
    /// # Returns
    ///
    /// The byte.
    ///
    /// # Errors
    ///
    /// Returns an error if working out a piece fails.
    fn byte(
        &self,
        i: usize,
        expectb: &'a Expectb,
    ) -> Result<u8, ExpectbExecutorError> {
        let mut byte = 0;
        self.sub(i, i + 1).visit(expectb, &mut |chunk| {
            byte = chunk[0];
            Ok(())
        })?;
        Ok(byte)
    }
}

/// Compare two runs of bytes.
///
/// # Arguments
///
/// * `a`       - One
/// * `b`       - The other
/// * `expectb` - The running script
///
/// # Returns
///
/// True if they are the same bytes.
///
/// # Errors
///
/// Returns an error if working out a piece fails.
fn bytes_equal<'a>(
    a: BytesEv<'a>,
    b: BytesEv<'a>,
    expectb: &'a Expectb,
) -> Result<bool, ExpectbExecutorError> {
    if a.len() != b.len() {
        return Ok(false);
    }
    if let (Some(x), Some(y)) = (a.as_flat(), b.as_flat()) {
        return Ok(x == y);
    }
    let mut equal = true;
    let mut offset = 0;
    a.visit(expectb, &mut |chunk| {
        if equal {
            let mut k = 0;
            b.sub(offset, offset + chunk.len()).visit(
                expectb,
                &mut |part| {
                    equal &= part == &chunk[k..k + part.len()];
                    k += part.len();
                    Ok(())
                },
            )?;
        }
        offset += chunk.len();
        Ok(())
    })?;
    Ok(equal)
}

/// An array of numbers, as a range of where they come from.
#[derive(Clone, Copy)]
pub(crate) struct ArrayEv<'a> {
    /// Where they come from
    src: ArraySrc<'a>,
    /// The first element of the range
    start: usize,
    /// The number of elements in it
    len: usize,
    /// The line the array is written on, for errors
    line: usize,
}

/// Where an array's elements come from.
#[derive(Clone, Copy)]
enum ArraySrc<'a> {
    /// Elements held by a name
    Stored(&'a [Num]),
    /// Elements written in the script, worked out as they are needed
    Written(&'a [Piece]),
}

impl<'a> ArrayEv<'a> {
    /// Give one element.
    ///
    /// # Arguments
    ///
    /// * `i`       - Which, from 0
    /// * `expectb` - The running script
    ///
    /// # Returns
    ///
    /// The element.
    ///
    /// # Errors
    ///
    /// Returns an error if it isn't a number, or working it out fails.
    fn get(
        &self,
        i: usize,
        expectb: &'a Expectb,
    ) -> Result<Num, ExpectbExecutorError> {
        match self.src {
            ArraySrc::Stored(d) => Ok(d[self.start + i]),
            ArraySrc::Written(ps) => {
                num(&ps[self.start + i], expectb, self.line)
            }
        }
    }

    /// Give a range of the elements.
    ///
    /// # Arguments
    ///
    /// * `from` - Its first element
    /// * `to`   - Just past its last
    ///
    /// # Returns
    ///
    /// The elements in the range.
    fn sub(&self, from: usize, to: usize) -> ArrayEv<'a> {
        ArrayEv {
            start: self.start + from,
            len: to - from,
            ..*self
        }
    }

    /// Give the type the elements share: a number written in the script
    /// takes the type of the others.
    ///
    /// # Arguments
    ///
    /// * `expectb` - The running script
    ///
    /// # Returns
    ///
    /// The type, or None for an array with no elements.
    ///
    /// # Errors
    ///
    /// Returns an error if the elements' types differ.
    fn elem_kind(
        &self,
        expectb: &'a Expectb,
    ) -> Result<Option<NumKind>, ExpectbExecutorError> {
        let mut kind: Option<NumKind> = None;
        for i in 0..self.len {
            let k = self.get(i, expectb)?.kind;
            kind = Some(match kind {
                None => k,
                Some(have) => common_kind(have, k)
                    .ok_or_else(|| at(self.line, elements_differ(have, k)))?,
            });
        }
        Ok(kind)
    }
}

/// Explain that an array's elements have different types.
///
/// # Arguments
///
/// * `a` - One type
/// * `b` - Another
///
/// # Returns
///
/// The explanation.
fn elements_differ(a: NumKind, b: NumKind) -> String {
    format!(
        "an array's elements must have one type, not {} and {}",
        a, b
    )
}

/// Give the element type an array is stored with: the assignment's, or
/// the one its elements share.
///
/// # Arguments
///
/// * `a`       - The array
/// * `ty`      - The type the assignment gives it, if any
/// * `expectb` - The running script
/// * `line`    - The line, for errors
///
/// # Returns
///
/// The element type.
///
/// # Errors
///
/// Returns an error if the array doesn't fit the assignment's type.
fn array_type(
    a: ArrayEv,
    ty: Option<Type>,
    expectb: &Expectb,
    line: usize,
) -> Result<NumType, ExpectbExecutorError> {
    match ty {
        Some(Type::Array(t, n)) if n == a.len => Ok(t),
        Some(Type::Array(t, n)) => Err(at(
            line,
            format!("an array of {} elements can't be a [{}; {}]", a.len, t, n),
        )),
        Some(other) => Err(at(
            line,
            format!("an array can't be given the type {}", other),
        )),
        None => match a.elem_kind(expectb)? {
            Some(NumKind::Typed(t)) => Ok(t),
            Some(NumKind::Float) => Ok(NumType::plain(Prim::F64)),
            Some(NumKind::Int) | None => Ok(NumType::plain(Prim::I64)),
        },
    }
}

/// Give the view of a value a name holds.
///
/// # Arguments
///
/// * `value` - The value
///
/// # Returns
///
/// The view.
fn value_ev(value: &Value) -> Ev<'_> {
    match value {
        Value::Bytes(b) => Ev::Bytes(BytesEv::flat(b)),
        Value::Num(n) => Ev::Num(*n),
        Value::Number(x) => Ev::Num(Num::f64(*x)),
        Value::Array(a) => Ev::Array(ArrayEv {
            src: ArraySrc::Stored(&a.data),
            start: 0,
            len: a.data.len(),
            line: 0,
        }),
        other => Ev::Other(other),
    }
}

/// Work out a piece.
///
/// # Arguments
///
/// * `piece`   - The piece
/// * `expectb` - The running script
/// * `line`    - The line, for errors in pieces that have none
///
/// # Returns
///
/// Its value.
///
/// # Errors
///
/// Returns an error if an operator doesn't apply, on overflow, or on an
/// index out of range.
pub(crate) fn eval<'a>(
    piece: &'a Piece,
    expectb: &'a Expectb,
    line: usize,
) -> Result<Ev<'a>, ExpectbExecutorError> {
    Ok(match piece {
        Piece::Literal(b) => Ev::Bytes(BytesEv::flat(b)),
        Piece::Name(name) => value_ev(name.get(expectb)),
        Piece::Call(_, slot) | Piece::Member(.., slot) => {
            value_ev(expectb.value(*slot))
        }
        Piece::Xtce(x) => match expectb.xtce_get(x.id) {
            Some(crate::xtce::XtceValue::Num(n)) => Ev::Num(n),
            Some(crate::xtce::XtceValue::Bytes(b)) => {
                Ev::Bytes(BytesEv::flat(b))
            }
            None => return Err(at(x.line, format!("{} has no value yet", x))),
        },
        Piece::Kind(kind) => Ev::Other(kind),
        Piece::Number(n) => Ev::Num(*n),
        Piece::Unary(op, x, l) => {
            Ev::Num(num(x, expectb, *l)?.unary(*op).map_err(|m| at(*l, m))?)
        }
        Piece::Binary(op, a, b, l) => binary(*op, a, b, expectb, *l)?,
        Piece::As(x, ty, l) => convert(x, *ty, expectb, *l)?,
        Piece::AsXtce(x, path, ty, l) => {
            // A number outside the range of the type it is held as is an
            // error, not wrapped as as to a built-in type would wrap it
            let value = eval(x, expectb, *l)?;
            if let (Type::Num(t), Ev::Num(n)) = (*ty, &value) {
                n.within(t)
                    .map_err(|m| at(*l, format!("as {}: {}", path.path, m)))?;
            }
            let value = convert_value(value, x, *ty, expectb, *l)?;
            check_xtce(&value, path, expectb, *l)?;
            value
        }
        Piece::Index(b, i, l) => {
            let i = num(i, expectb, *l)?.index().map_err(|m| at(*l, m))?;
            match eval(b, expectb, *l)? {
                Ev::Bytes(bytes) if i < bytes.len() => {
                    let byte = bytes.byte(i, expectb)?;
                    Ev::Num(
                        Num::int(byte as i128)
                            .fit(U8)
                            .map_err(|m| at(*l, m))?,
                    )
                }
                Ev::Array(a) if i < a.len => Ev::Num(a.get(i, expectb)?),
                Ev::Bytes(bytes) => {
                    return Err(out_of_range(i, bytes.len(), *l))
                }
                Ev::Array(a) => return Err(out_of_range(i, a.len, *l)),
                _ => {
                    return Err(at(
                        *l,
                        "only bytes and arrays can be indexed".into(),
                    ))
                }
            }
        }
        Piece::Slice(b, s, t, inclusive, l) => {
            let base = eval(b, expectb, *l)?;
            let len = match base {
                Ev::Bytes(bytes) => bytes.len(),
                Ev::Array(a) => a.len,
                _ => {
                    return Err(at(
                        *l,
                        "only bytes and arrays can be sliced".into(),
                    ))
                }
            };
            let bound = |p: &Option<Box<Piece>>, default| match p {
                Some(p) => num(p, expectb, *l)?.index().map_err(|m| at(*l, m)),
                None => Ok(default),
            };
            let from = bound(s, 0)?;
            let to = match (bound(t, len)?, inclusive) {
                (to, true) => to + 1,
                (to, false) => to,
            };
            if from > to || to > len {
                return Err(at(
                    *l,
                    format!(
                        "the range {}..{} is out of range for {} elements",
                        from, to, len
                    ),
                ));
            }
            match base {
                Ev::Bytes(bytes) => Ev::Bytes(bytes.sub(from, to)),
                Ev::Array(a) => Ev::Array(a.sub(from, to)),
                _ => unreachable!("internal error: neither bytes nor array"),
            }
        }
        Piece::Record(_, l) => {
            return Err(at(*l, "an aggregate isn't a value".to_string()))
        }
        Piece::Array(ps, l) => Ev::Array(ArrayEv {
            src: ArraySrc::Written(ps),
            start: 0,
            // An XTCE array field's elements past the count its packet
            // gives are none, and it ends before them
            len: ps
                .iter()
                .take_while(|p| match p {
                    Piece::Member(.., slot) => {
                        !matches!(expectb.value(*slot), Value::NoneValue)
                    }
                    _ => true,
                })
                .count(),
            line: *l,
        }),
        Piece::Group(v) => match v.pieces.as_slice() {
            [p] => eval(p, expectb, line)?,
            ps => {
                let mut len = 0;
                for p in ps {
                    len += piece_bytes(p, expectb, line)?.len();
                }
                Ev::Bytes(BytesEv {
                    src: Src::Joined(ps, line),
                    start: 0,
                    end: len,
                })
            }
        },
    })
}

/// Make the error for an index out of range.
///
/// # Arguments
///
/// * `i`    - The index
/// * `len`  - The length
/// * `line` - The line
///
/// # Returns
///
/// The error.
fn out_of_range(i: usize, len: usize, line: usize) -> ExpectbExecutorError {
    at(
        line,
        format!("the index {} is out of range for {} elements", i, len),
    )
}

/// Work out a piece that must be a number.
///
/// # Arguments
///
/// * `piece`   - The piece
/// * `expectb` - The running script
/// * `line`    - The line, for errors
///
/// # Returns
///
/// The number.
///
/// # Errors
///
/// Returns an error if it isn't a number, or working it out fails.
fn num(
    piece: &Piece,
    expectb: &Expectb,
    line: usize,
) -> Result<Num, ExpectbExecutorError> {
    match eval(piece, expectb, line)? {
        Ev::Num(n) => Ok(n),
        Ev::Bytes(_) => Err(at(
            line,
            format!(
                "{} is bytes, where a number is wanted: read bytes as a \
                 number with as, as in {} as u16be",
                piece, piece
            ),
        )),
        Ev::Array(_) => {
            Err(at(line, format!("{} is an array, not a number", piece)))
        }
        Ev::Other(v) => Err(at(
            line,
            format!("{} is {}, not a number", piece, v.kind_word()),
        )),
    }
}

/// Work out a piece that must be a bool.
///
/// # Arguments
///
/// * `piece`   - The piece
/// * `expectb` - The running script
/// * `line`    - The line, for errors
///
/// # Returns
///
/// The bool.
///
/// # Errors
///
/// Returns an error if it isn't a bool, or working it out fails.
fn truth(
    piece: &Piece,
    expectb: &Expectb,
    line: usize,
) -> Result<bool, ExpectbExecutorError> {
    num(piece, expectb, line)?.truth().map_err(|m| at(line, m))
}

/// Work out a binary operator.
///
/// # Arguments
///
/// * `op`      - The operator
/// * `a`       - The left side
/// * `b`       - The right side
/// * `expectb` - The running script
/// * `line`    - The line, for errors
///
/// # Returns
///
/// The result.
///
/// # Errors
///
/// Returns an error if the operator doesn't apply to the sides, on
/// overflow and on dividing an integer by zero.
fn binary<'a>(
    op: BinOp,
    a: &'a Piece,
    b: &'a Piece,
    expectb: &'a Expectb,
    line: usize,
) -> Result<Ev<'a>, ExpectbExecutorError> {
    let result = match op {
        BinOp::And => truth(a, expectb, line)? && truth(b, expectb, line)?,
        BinOp::Or => truth(a, expectb, line)? || truth(b, expectb, line)?,
        BinOp::Eq | BinOp::Ne => {
            let x = eval(a, expectb, line)?;
            let y = eval(b, expectb, line)?;
            equal(x, y, expectb, line)? == (op == BinOp::Eq)
        }
        op => {
            let x = num(a, expectb, line)?;
            let y = num(b, expectb, line)?;
            return Ok(Ev::Num(x.binary(op, y).map_err(|m| at(line, m))?));
        }
    };
    Ok(Ev::Num(Num::bool(result)))
}

/// Compare two values, as `==` does: numbers of one type, bytes byte by
/// byte, arrays element by element, and a kind with the word for it.
/// Values of different sorts are not equal.
///
/// # Arguments
///
/// * `x`       - One value
/// * `y`       - The other
/// * `expectb` - The running script
/// * `line`    - The line, for errors
///
/// # Returns
///
/// True if they are equal.
///
/// # Errors
///
/// Returns an error if two numbers, or two arrays' elements, have
/// different types.
fn equal<'a>(
    x: Ev<'a>,
    y: Ev<'a>,
    expectb: &'a Expectb,
    line: usize,
) -> Result<bool, ExpectbExecutorError> {
    let same = |a: Num, b: Num| {
        a.binary(BinOp::Eq, b)
            .map(|r| r == Num::bool(true))
            .map_err(|m| at(line, m))
    };
    match (x, y) {
        (Ev::Num(a), Ev::Num(b)) => same(a, b),
        (Ev::Bytes(a), Ev::Bytes(b)) => bytes_equal(a, b, expectb),
        (Ev::Array(a), Ev::Array(b)) => {
            if a.len != b.len {
                return Ok(false);
            }
            for i in 0..a.len {
                if !same(a.get(i, expectb)?, b.get(i, expectb)?)? {
                    return Ok(false);
                }
            }
            Ok(true)
        }
        (Ev::Other(a), Ev::Other(b)) => Ok(a.equals(b)),
        _ => Ok(false),
    }
}

/// Work out a conversion with `as`.
///
/// # Arguments
///
/// * `x`       - What is converted
/// * `ty`      - The type it becomes
/// * `expectb` - The running script
/// * `line`    - The line, for errors
///
/// # Returns
///
/// The converted value.
///
/// # Errors
///
/// Returns an error if the conversion doesn't apply.
fn convert<'a>(
    x: &'a Piece,
    ty: Type,
    expectb: &'a Expectb,
    line: usize,
) -> Result<Ev<'a>, ExpectbExecutorError> {
    let value = eval(x, expectb, line)?;
    convert_value(value, x, ty, expectb, line)
}

/// Convert a value worked out already with `as` to a built-in type, as
/// convert() does once it has worked it out.
///
/// # Arguments
///
/// * `value`   - The value
/// * `x`       - What it was worked out from, for messages and bytes
/// * `ty`      - The type
/// * `expectb` - The running script
/// * `line`    - The line it is on
///
/// # Returns
///
/// The value converted.
///
/// # Errors
///
/// Returns an error for a value that can't be converted to the type.
fn convert_value<'a>(
    value: Ev<'a>,
    x: &'a Piece,
    ty: Type,
    expectb: &'a Expectb,
    line: usize,
) -> Result<Ev<'a>, ExpectbExecutorError> {
    match (ty, value) {
        (Type::Num(t), Ev::Num(n)) => {
            Ok(Ev::Num(n.cast(t).map_err(|m| at(line, m))?))
        }
        (Type::Num(t), Ev::Bytes(b)) => {
            if b.len() > 8 {
                return Err(at(
                    line,
                    format!(
                        "{} bytes can't be read as a {}, which is {} bytes",
                        b.len(),
                        t,
                        t.prim.size()
                    ),
                ));
            }
            let mut word = [0u8; 8];
            let mut k = 0;
            b.visit(expectb, &mut |chunk| {
                word[k..k + chunk.len()].copy_from_slice(chunk);
                k += chunk.len();
                Ok(())
            })?;
            Ok(Ev::Num(
                Num::decode(&word[..k], t).map_err(|m| at(line, m))?,
            ))
        }
        (Type::Bytes, value) => {
            Ok(Ev::Bytes(to_bytes(value, x, expectb, line)?))
        }
        (ty, _) => {
            Err(at(line, format!("{} can't be converted to a {}", x, ty)))
        }
    }
}

/// Give a value as bytes, to join or send: bytes as they are, a number
/// or an array in its type's byte order.
///
/// # Arguments
///
/// * `value`   - The value
/// * `piece`   - The piece it came from, for errors
/// * `expectb` - The running script
/// * `line`    - The line, for errors
///
/// # Returns
///
/// The bytes.
///
/// # Errors
///
/// Returns `NotBytes` for a value that has no bytes to give, or an error
/// for a number with no byte order.
fn to_bytes<'a>(
    value: Ev<'a>,
    piece: &Piece,
    expectb: &'a Expectb,
    line: usize,
) -> Result<BytesEv<'a>, ExpectbExecutorError> {
    match value {
        Ev::Bytes(b) => Ok(b),
        Ev::Num(n) => {
            let mut word = [0u8; 8];
            let size = n.encode(&mut word).map_err(|m| at(line, m))?;
            Ok(BytesEv {
                src: Src::Num(n),
                start: 0,
                end: size,
            })
        }
        Ev::Array(a) => {
            let t = match a.elem_kind(expectb)? {
                Some(NumKind::Typed(t)) if t.encodable() => t,
                Some(NumKind::Typed(t)) => {
                    return Err(at(line, t.not_encodable()))
                }
                Some(_) => {
                    return Err(at(
                        line,
                        format!(
                            "{} has no element type, so it can't be sent or \
                             joined to bytes: give it one, as [u8; {}]",
                            piece, a.len
                        ),
                    ))
                }
                None => U8,
            };
            Ok(BytesEv {
                src: Src::Array(a, t),
                start: 0,
                end: a.len * t.prim.size(),
            })
        }
        Ev::Other(v) => Err(ExpectbExecutorError::NotBytes(
            piece.to_string(),
            v.kind_word().to_string(),
        )),
    }
}

/// Work out a piece as bytes, to join or send.
///
/// # Arguments
///
/// * `piece`   - The piece
/// * `expectb` - The running script
/// * `line`    - The line, for errors
///
/// # Returns
///
/// The bytes.
///
/// # Errors
///
/// Returns an error if it has no bytes to give, or working it out fails.
fn piece_bytes<'a>(
    piece: &'a Piece,
    expectb: &'a Expectb,
    line: usize,
) -> Result<BytesEv<'a>, ExpectbExecutorError> {
    to_bytes(eval(piece, expectb, line)?, piece, expectb, line)
}

/// Write bytes in hex, as `0x[61 62]`.
///
/// # Arguments
///
/// * `out`     - Where to write
/// * `bytes`   - The bytes
/// * `expectb` - The running script
///
/// # Errors
///
/// Returns an error if working them out, or the writing, fails.
fn write_hex(
    out: &mut dyn std::io::Write,
    bytes: BytesEv,
    expectb: &Expectb,
) -> Result<(), ExpectbExecutorError> {
    out.write_all(b"0x[")?;
    let mut first = true;
    bytes.visit(expectb, &mut |chunk| {
        for byte in chunk {
            match first {
                true => write!(out, "{:02x}", byte)?,
                false => write!(out, " {:02x}", byte)?,
            }
            first = false;
        }
        Ok(())
    })?;
    out.write_all(b"]")?;
    Ok(())
}

/// Write an array's elements, as `[1, 2, 3]`.
///
/// # Arguments
///
/// * `out`     - Where to write
/// * `a`       - The array
/// * `expectb` - The running script
///
/// # Errors
///
/// Returns an error if working them out, or the writing, fails.
fn write_array(
    out: &mut dyn std::io::Write,
    a: ArrayEv,
    expectb: &Expectb,
) -> Result<(), ExpectbExecutorError> {
    out.write_all(b"[")?;
    for i in 0..a.len {
        if i > 0 {
            out.write_all(b", ")?;
        }
        write!(out, "{}", a.get(i, expectb)?)?;
    }
    out.write_all(b"]")?;
    Ok(())
}

/// Run the calls in a piece, in order, storing each result.
///
/// # Arguments
///
/// * `piece`   - The piece
/// * `expectb` - The running script
///
/// # Errors
///
/// Returns an error if a call fails, or working out the left side of
/// `&&` or `||` does.
fn run_calls(
    piece: &Piece,
    expectb: &mut Expectb,
) -> Result<(), ExpectbExecutorError> {
    if !piece.has_call() {
        return Ok(());
    }
    match piece {
        Piece::Call(call, slot) => call.store_result(expectb, *slot),
        Piece::Member(base, field, container, slot) => {
            run_calls(base, expectb)?;
            decode_member(base, field, *container, *slot, expectb)
        }
        Piece::Binary(op @ (BinOp::And | BinOp::Or), a, b, l) => {
            run_calls(a, expectb)?;
            if b.has_call() && truth(a, expectb, *l)? == (*op == BinOp::And) {
                run_calls(b, expectb)?;
            }
            Ok(())
        }
        Piece::Unary(_, x, _) | Piece::As(x, _, _) | Piece::AsXtce(x, ..) => {
            run_calls(x, expectb)
        }
        Piece::Binary(_, a, b, _) | Piece::Index(a, b, _) => {
            run_calls(a, expectb)?;
            run_calls(b, expectb)
        }
        Piece::Slice(b, s, t, _, _) => {
            run_calls(b, expectb)?;
            for bound in [s, t].into_iter().flatten() {
                run_calls(bound, expectb)?;
            }
            Ok(())
        }
        Piece::Array(ps, _) => {
            for p in ps {
                run_calls(p, expectb)?;
            }
            Ok(())
        }
        Piece::Group(v) => v.run_calls(expectb),
        Piece::Record(members, _) => {
            for (_, m) in members {
                m.run_calls(expectb)?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

/// Report a piece that can't be joined to bytes or sent, when that is
/// known as the script is parsed: a number with no type, or with no byte
/// order.
///
/// # Arguments
///
/// * `r`    - The resolver
/// * `info` - What is known of the piece
/// * `line` - Its line
fn check_joinable(r: &mut Resolver, info: Info, line: usize) {
    let kind = match info.ty {
        Ty::Num(k) | Ty::Array(Some(k), _) => k,
        _ => return,
    };
    match kind {
        NumKind::Typed(t) if !t.encodable() => {
            r.error(line, &t.not_encodable())
        }
        NumKind::Typed(_) => {}
        _ => r.error(
            line,
            "a number written alone has no size or byte order, so it can't \
             be sent or joined to bytes: give it a type, as 5 as u8, or \
             write the bytes, as 0d[5]",
        ),
    }
}

/// Give the longest a number of a type can be as bytes.
///
/// # Arguments
///
/// * `kind` - Its type
///
/// # Returns
///
/// The length.
fn num_len(kind: NumKind) -> Option<Size> {
    Some(Size::bytes(match kind {
        NumKind::Typed(t) => t.prim.size() as u64,
        _ => 0,
    }))
}

/// Report that a piece must be a number, if what is known of it says it
/// isn't.
///
/// # Arguments
///
/// * `r`    - The resolver
/// * `info` - What is known of the piece
/// * `what` - The operator that wants a number
/// * `line` - The line
///
/// # Returns
///
/// The number's type, if it is known to be a number.
fn want_num(
    r: &mut Resolver,
    info: Info,
    what: &str,
    line: usize,
) -> Option<NumKind> {
    let found = match info.ty {
        Ty::Num(k) => return Some(k),
        Ty::Unknown => return None,
        Ty::Bytes | Ty::Container(_) => "bytes",
        Ty::Other => "a kind",
        Ty::Array(..) => "an array",
    };
    r.error(line, &format!("{} takes numbers, not {}", what, found));
    None
}

/// Check that what a conversion with `as` to an XTCE parameter type gave
/// is a value of the type: within its range, one of an enumeration's
/// values, or no longer than it may be. It allocates nothing.
///
/// # Arguments
///
/// * `value`   - What the conversion gave
/// * `path`    - The type, resolved
/// * `expectb` - The running script
/// * `line`    - The line it is on
///
/// # Errors
///
/// Returns an error if it isn't a value of the type, or there is no XTCE.
fn check_xtce(
    value: &Ev<'_>,
    path: &crate::xtce::XtceRef,
    expectb: &Expectb,
    line: usize,
) -> Result<(), ExpectbExecutorError> {
    use crate::xtce::XtceValue;
    let Some(xtce) = expectb.xtce_ref() else {
        return Err(at(
            line,
            "the script uses XTCE, but no XTCE was given to run it with"
                .to_string(),
        ));
    };
    let checked = match value {
        Ev::Num(n) => {
            let n = *n;
            xtce.check_value(path.id, 1, &mut |_| XtceValue::Num(n))
        }
        Ev::Bytes(b) => {
            // Bytes joined are gathered on the stack to be checked
            let mut room = [0u8; 256];
            let bytes: &[u8] = match b.src {
                Src::Flat(flat) => &flat[b.start..b.end],
                _ if b.len() > room.len() => {
                    return Err(at(
                        line,
                        format!(
                            "{} bytes are too many to check as {}",
                            b.len(),
                            path.path
                        ),
                    ))
                }
                _ => {
                    let mut k = 0;
                    b.visit(expectb, &mut |chunk| {
                        room[k..k + chunk.len()].copy_from_slice(chunk);
                        k += chunk.len();
                        Ok(())
                    })?;
                    &room[..k]
                }
            };
            xtce.check_value(path.id, 1, &mut |_| XtceValue::Bytes(bytes))
        }
        _ => Ok(()),
    };
    checked.map_err(|m| {
        at(
            line,
            format!(
                "as {} gave a value that isn't one of it: {}",
                path.path, m
            ),
        )
    })
}

/// Give the number a piece is, if it is a number written as a constant,
/// with or without a minus sign.
///
/// # Arguments
///
/// * `x` - The piece
///
/// # Returns
///
/// The number, or None if the piece isn't a constant number.
fn constant_number(x: &Piece) -> Option<Num> {
    match x {
        Piece::Number(n) => Some(*n),
        Piece::Unary(UnOp::Neg, inner, _) => match &**inner {
            Piece::Number(n) => n.unary(UnOp::Neg).ok(),
            _ => None,
        },
        _ => None,
    }
}

/// Resolve a conversion with `as` to a built-in type, reporting one that
/// can't be made.
///
/// # Arguments
///
/// * `x`  - What is converted
/// * `ty` - The type
/// * `l`  - The line it is on
/// * `r`  - The resolver
///
/// # Returns
///
/// What the conversion gives.
fn resolve_as(x: &mut Piece, ty: Type, l: usize, r: &mut Resolver) -> Info {
    let info = resolve_piece(x, r);
    match ty {
        Type::Num(t) => {
            match info.ty {
                Ty::Num(NumKind::Typed(k)) => {
                    let from = crate::expr::Num {
                        kind: NumKind::Typed(k),
                        raw: match k.prim {
                            Prim::Bool => crate::expr::Raw::Bool(false),
                            p if p.is_float() => crate::expr::Raw::Float(0.0),
                            _ => crate::expr::Raw::Int(0),
                        },
                    };
                    if let Err(m) = from.cast(t) {
                        r.error(l, &m);
                    }
                }
                Ty::Num(_) | Ty::Unknown => {}
                Ty::Bytes => {
                    if !t.encodable() {
                        r.error(
                            l,
                            &format!(
                                "bytes can't be read as a {}, which \
                                 has no byte order: use {}be or {}le",
                                t, t, t
                            ),
                        );
                    } else if let Piece::Literal(b) = &*x {
                        if b.len() != t.prim.size() {
                            r.error(
                                l,
                                &format!(
                                    "{} bytes can't be read as a {}, \
                                     which is {} bytes",
                                    b.len(),
                                    t,
                                    t.prim.size()
                                ),
                            );
                        }
                    }
                }
                Ty::Other | Ty::Array(..) | Ty::Container(_) => r.error(
                    l,
                    &format!("only numbers and bytes convert to a {}", t),
                ),
            }
            let kind = NumKind::Typed(t);
            Info::new(Ty::Num(kind), num_len(kind))
        }
        Type::Bytes => {
            check_joinable(r, info, l);
            Info::new(Ty::Bytes, info.len)
        }
        Type::Array(..) | Type::Container(_) => {
            r.error(l, "as gives a number or bytes");
            Info::new(Ty::Unknown, None)
        }
    }
}

/// Resolve a piece's names and calls, and find what the parser can tell
/// of it, reporting the errors of type it finds.
///
/// # Arguments
///
/// * `piece` - The piece
/// * `r`     - The resolver
///
/// # Returns
///
/// What is known of it.
fn resolve_piece(piece: &mut Piece, r: &mut Resolver) -> Info {
    let whole = std::mem::take(&mut r.print_whole);
    let mut rewrite = None;
    let info = match piece {
        Piece::Literal(b) => {
            Info::new(Ty::Bytes, Some(Size::bytes(b.len() as u64)))
        }
        Piece::Name(name) => match r.lookup_value(name) {
            Some(slot) => Info::new(slot.vty, slot.max_len),
            None => Info::new(Ty::Unknown, Some(Size::default())),
        },
        Piece::Kind(_) => Info::new(Ty::Other, Some(Size::default())),
        Piece::Number(n) => Info::new(Ty::Num(n.kind), num_len(n.kind)),
        Piece::Record(members, _) => {
            for (_, m) in members {
                r.print_whole = true;
                m.resolve(r);
            }
            Info::new(Ty::Other, Some(Size::default()))
        }
        Piece::Xtce(x) => match r.xtce_parameter(x) {
            Some(
                ty @ (crate::xtce::XtceType::Array(..)
                | crate::xtce::XtceType::Aggregate(_)),
            ) => {
                // An array is its elements, and an aggregate its members
                let line = x.line;
                let parts = |path: String| {
                    Piece::Xtce(crate::xtce::XtceRef::new(&path, line))
                };
                rewrite = whole_xtce(x, ty, whole, r, parts);
                Info::new(Ty::Unknown, Some(Size::default()))
            }
            Some(crate::xtce::XtceType::Num(t)) => {
                let kind = NumKind::Typed(t);
                Info::new(Ty::Num(kind), num_len(kind))
            }
            Some(crate::xtce::XtceType::Bytes(n)) => {
                Info::new(Ty::Bytes, Some(Size::bytes(n as u64)))
            }
            None => Info::new(Ty::Unknown, Some(Size::default())),
        },
        Piece::Call(call, slot) => {
            let max_len = call.resolve(r);
            *slot = r.new_slot(crate::value::NameType::Value, max_len);
            Info::new(Ty::Unknown, max_len)
        }
        Piece::Unary(op, x, l) => {
            let op = *op;
            let info = resolve_piece(x, r);
            let Some(kind) = want_num(r, info, op.symbol(), *l) else {
                return Info::new(Ty::Unknown, None);
            };
            let bad = match (op, kind) {
                (UnOp::Neg, NumKind::Typed(t)) => {
                    t.prim == Prim::Bool || !(t.prim.is_float() || is_signed(t))
                }
                (UnOp::Not, NumKind::Typed(t)) => t.prim.is_float(),
                (UnOp::Not, NumKind::Float) => true,
                _ => false,
            };
            if bad {
                r.error(
                    *l,
                    &format!("{} doesn't apply to a {}", op.symbol(), kind),
                );
            }
            Info::new(Ty::Num(kind), num_len(kind))
        }
        Piece::Binary(op, a, b, l) => {
            let (op, l) = (*op, *l);
            let x = resolve_piece(a, r);
            let y = resolve_piece(b, r);
            let bool_info = Info::new(Ty::Num(BOOL), num_len(BOOL));
            match op {
                BinOp::And | BinOp::Or => {
                    for side in [x, y] {
                        if let Some(k) = want_num(r, side, op.symbol(), l) {
                            if k != BOOL {
                                r.error(
                                    l,
                                    &format!(
                                        "{} takes bools, not a {}",
                                        op.symbol(),
                                        k
                                    ),
                                );
                            }
                        }
                    }
                    bool_info
                }
                BinOp::Eq | BinOp::Ne => {
                    if let (Ty::Num(p), Ty::Num(q)) = (x.ty, y.ty) {
                        if let Err(m) = unify_kinds(p, q, op) {
                            r.error(l, &m);
                        }
                    }
                    bool_info
                }
                op => {
                    let p = want_num(r, x, op.symbol(), l);
                    let q = want_num(r, y, op.symbol(), l);
                    let (Some(p), Some(q)) = (p, q) else {
                        return Info::new(Ty::Unknown, None);
                    };
                    match unify_kinds(p, q, op) {
                        Ok(k) => Info::new(Ty::Num(k), num_len(k)),
                        Err(m) => {
                            r.error(l, &m);
                            Info::new(Ty::Unknown, None)
                        }
                    }
                }
            }
        }
        Piece::As(x, ty, l) => resolve_as(x, *ty, *l, r),
        Piece::AsXtce(x, path, ty, l) => {
            // A word with no XTCE was meant as a built-in type
            if !r.has_xtce() && !path.path.starts_with('/') {
                r.error(
                    *l,
                    &format!(
                        "{} isn't a built-in type: u8 to u64, i8 to i64, f32, \
                         f64, bool, each wider than a byte with be or le, or \
                         bytes; an XTCE type needs an XTCE document",
                        path.path
                    ),
                );
                Info::new(Ty::Unknown, None)
            } else {
                match r.xtce_parameter_type(path) {
                    Some(crate::xtce::XtceType::Num(t)) => *ty = Type::Num(t),
                    Some(crate::xtce::XtceType::Bytes(_)) => *ty = Type::Bytes,
                    Some(_) => r.error(
                        *l,
                        &format!(
                            "as gives a number or bytes, which {} isn't",
                            path.path
                        ),
                    ),
                    None => {}
                }
                // A constant outside the range of the type it is held as is
                // an error now, as it would be when the script ran
                // One that fits is checked to be one of the type, as a
                // constant given a name declared with it is
                if let (Type::Num(t), Some(n)) = (*ty, constant_number(x)) {
                    match n.within(t).and_then(|()| n.cast(t)) {
                        Ok(n) => r.check_xtce_constant(path, n, *l),
                        Err(m) => {
                            r.error(*l, &format!("as {}: {}", path.path, m))
                        }
                    }
                }
                resolve_as(x, *ty, *l, r)
            }
        }
        Piece::Index(b, i, l) => {
            let base = resolve_piece(b, r);
            let index = resolve_piece(i, r);
            want_index(r, index, *l);
            match base.ty {
                Ty::Bytes | Ty::Container(_) => Info::new(
                    Ty::Num(NumKind::Typed(U8)),
                    num_len(NumKind::Typed(U8)),
                ),
                Ty::Array(Some(k), _) => Info::new(Ty::Num(k), num_len(k)),
                Ty::Array(None, _) | Ty::Unknown => {
                    Info::new(Ty::Unknown, None)
                }
                Ty::Num(_) | Ty::Other => {
                    r.error(*l, "only bytes and arrays can be indexed");
                    Info::new(Ty::Unknown, None)
                }
            }
        }
        Piece::Slice(b, s, t, _, l) => {
            let base = resolve_piece(b, r);
            for bound in [s, t].into_iter().flatten() {
                let info = resolve_piece(bound, r);
                want_index(r, info, *l);
            }
            match base.ty {
                Ty::Num(_) | Ty::Other => {
                    r.error(*l, "only bytes and arrays can be sliced");
                    Info::new(Ty::Unknown, None)
                }
                _ => base,
            }
        }
        Piece::Array(ps, l) => {
            let mut kind: Option<NumKind> = None;
            let mut known = true;
            for p in ps.iter_mut() {
                let info = resolve_piece(p, r);
                match info.ty {
                    Ty::Num(k) => {
                        kind = match kind {
                            None => Some(k),
                            Some(have) => match common_kind(have, k) {
                                Some(common) => Some(common),
                                None => {
                                    r.error(*l, &elements_differ(have, k));
                                    Some(have)
                                }
                            },
                        }
                    }
                    Ty::Unknown => known = false,
                    Ty::Array(..) => {
                        r.error(*l, "arrays of arrays aren't supported yet")
                    }
                    Ty::Bytes | Ty::Other | Ty::Container(_) => r.error(
                        *l,
                        "an array's elements are numbers; bytes are already \
                         an array of bytes",
                    ),
                }
            }
            let kind = if known { kind } else { None };
            let len = kind
                .and_then(num_len)
                .map(|size| size.times(ps.len() as u64));
            Info::new(
                Ty::Array(kind, ps.len()),
                len.or(Some(Size::bytes(8 * ps.len() as u64))),
            )
        }
        Piece::Group(v) => v.resolve(r),
        Piece::Member(base, field, container, slot) => {
            let line = field.line;
            let info = resolve_piece(base, r);
            let id = match info.ty {
                Ty::Container(id) => id,
                _ => {
                    r.error(
                        line,
                        &format!(
                            "{} has no field {}: only a value of an XTCE \
                             container's type has fields",
                            base, field.path
                        ),
                    );
                    return Info::new(Ty::Unknown, None);
                }
            };
            *container = id;
            let (ty, len) = match r.xtce_entry_in(id, field) {
                Some(
                    ty @ (crate::xtce::XtceType::Array(..)
                    | crate::xtce::XtceType::Aggregate(_)),
                ) => {
                    // A field that is an array is its elements, and one
                    // that is an aggregate its members, each decoded
                    let base = base.clone();
                    let parts = |path: String| {
                        Piece::Member(
                            base.clone(),
                            crate::xtce::XtceRef::new(&path, line),
                            crate::xtce::XtceId(usize::MAX),
                            usize::MAX,
                        )
                    };
                    rewrite = whole_xtce(field, ty, whole, r, parts);
                    (Ty::Unknown, Some(Size::default()))
                }
                Some(crate::xtce::XtceType::Num(t)) => {
                    let kind = NumKind::Typed(t);
                    (Ty::Num(kind), num_len(kind))
                }
                Some(crate::xtce::XtceType::Bytes(n)) => {
                    (Ty::Bytes, Some(Size::bytes(n as u64)))
                }
                None => (Ty::Unknown, Some(Size::default())),
            };
            *slot = r.new_slot(crate::value::NameType::Value, len);
            // The container's bytes are copied to be decoded
            if let Some(len) = info.len {
                r.note_scratch(len);
            }
            Info::new(ty, len)
        }
    };
    // A whole array or aggregate is resolved as what it was rewritten to
    if let Some(new) = rewrite {
        *piece = new;
        r.print_whole = whole;
        return resolve_piece(piece, r);
    }
    info
}

/// Rewrite a read of a whole XTCE array as an array of its elements, or
/// of a whole aggregate, which only print shows, as a record of its
/// members.
///
/// # Arguments
///
/// * `x`     - The name, resolved
/// * `ty`    - Its type
/// * `whole` - Whether print shows the value whole
/// * `r`     - The resolver
/// * `parts` - Makes the read of an element or member, given its path
///
/// # Returns
///
/// The rewritten read, or None, with an error reported, if it can't be
/// rewritten.
fn whole_xtce(
    x: &crate::xtce::XtceRef,
    ty: crate::xtce::XtceType,
    whole: bool,
    r: &mut Resolver,
    parts: impl Fn(String) -> Piece,
) -> Option<Piece> {
    match ty {
        crate::xtce::XtceType::Array(_, n) => Some(Piece::Array(
            (0..n)
                .map(|i| parts(format!("{}[{}]", x.path, i)))
                .collect(),
            x.line,
        )),
        crate::xtce::XtceType::Aggregate(id) => {
            let members = r.xtce_members(id, x.line)?;
            if !whole {
                let example = members.first().map_or("x", |(n, _)| n.as_str());
                r.error(
                    x.line,
                    &format!(
                        "{} is an aggregate, which isn't a value: use its \
                         members, as {}.{}, or print it",
                        x.path, x.path, example
                    ),
                );
                return None;
            }
            let members = members
                .into_iter()
                .map(|(name, _)| {
                    // An element of an array of aggregates, [0], follows
                    // the array's path with no dot
                    let path = match name.starts_with('[') {
                        true => format!("{}{}", x.path, name),
                        false => format!("{}.{}", x.path, name),
                    };
                    let read = parts(path);
                    (name, ValueExpr::at_line(vec![read], x.line))
                })
                .collect();
            Some(Piece::Record(members, x.line))
        }
        _ => None,
    }
}

/// Decode a field of a value of an XTCE container's type into the slot
/// its expression reads it from.
///
/// # Arguments
///
/// * `base`      - The value
/// * `field`     - The field, resolved
/// * `container` - The container
/// * `slot`      - The slot
/// * `expectb`   - The running script
///
/// # Errors
///
/// Returns an error if the value isn't bytes, as when an expect gave
/// timeout, or the field can't be decoded from them.
fn decode_member(
    base: &Piece,
    field: &crate::xtce::XtceRef,
    container: crate::xtce::XtceId,
    slot: usize,
    expectb: &mut Expectb,
) -> Result<(), ExpectbExecutorError> {
    let line = field.line;
    let mut scratch = expectb.take_scratch();
    let copied = match eval(base, expectb, line) {
        Ok(Ev::Bytes(b)) => b.visit(expectb, &mut |c| {
            scratch.extend_from_slice(c);
            Ok(())
        }),
        Ok(Ev::Other(v)) => Err(at(
            line,
            format!(
                "{} is {}, so it has no {}",
                base,
                v.kind_word(),
                field.path
            ),
        )),
        Ok(_) => Err(at(line, format!("{} isn't bytes", base))),
        Err(e) => Err(e),
    };
    let result = copied.and_then(|_| {
        let mut xtce = expectb.take_xtce(line)?;
        let decoded = match xtce.field(container, &scratch, field.id) {
            Ok(crate::xtce::XtceValue::Num(n)) => {
                expectb.set_value(slot, Value::Num(n));
                Ok(())
            }
            Ok(crate::xtce::XtceValue::Bytes(b)) => {
                expectb.store_bytes(slot, BytesKind::Bytes, b);
                Ok(())
            }
            // An element past the count the packet gives is none, which
            // ends the array it is read in
            Err(m) if m.is_absent() => {
                expectb.set_value(slot, Value::NoneValue);
                Ok(())
            }
            Err(m) => Err(at(line, format!("{}.{}: {}", base, field.path, m))),
        };
        expectb.put_xtce(xtce);
        decoded
    });
    expectb.put_scratch(scratch);
    result
}

/// Say whether a type is a signed integer.
///
/// # Arguments
///
/// * `t` - The type
///
/// # Returns
///
/// True for i8 through i64.
fn is_signed(t: NumType) -> bool {
    matches!(t.prim, Prim::I8 | Prim::I16 | Prim::I32 | Prim::I64)
}

/// Report an index or a slice bound that is known not to be an integer.
///
/// # Arguments
///
/// * `r`    - The resolver
/// * `info` - What is known of it
/// * `line` - The line
fn want_index(r: &mut Resolver, info: Info, line: usize) {
    if let Some(k) = want_num(r, info, "an index", line) {
        let int = match k {
            NumKind::Int => true,
            NumKind::Float => false,
            NumKind::Typed(t) => t.prim.is_int(),
        };
        if !int {
            r.error(line, &format!("an index is an integer, not a {}", k));
        }
    }
}

/// One piece of what print and its kin write.
#[derive(Clone, Debug)]
pub enum PrintPiece {
    /// Text, written as it is
    Text(String),
    /// A value, shown as print shows values: bytes in hex
    Value(ValueExpr),
    /// A value, written as `text()` writes it: bytes as they are
    AsText(ValueExpr),
    /// A value of an XTCE container's type, shown with its fields, as
    /// `Name { Field: value, ... }`, when it is the container's bytes:
    /// the value, the container's name, and each field's name and value
    Struct(ValueExpr, String, Vec<(String, ValueExpr)>),
}

/// What print and its kin write: pieces, joined.
#[derive(Clone, Debug)]
pub struct PrintExpr {
    /// The pieces, in order
    pub pieces: Vec<PrintPiece>,
}

impl PrintExpr {
    /// Make what a print writes from its pieces.
    ///
    /// # Arguments
    ///
    /// * `pieces` - The pieces
    ///
    /// # Returns
    ///
    /// The print expression.
    pub fn new(pieces: Vec<PrintPiece>) -> PrintExpr {
        PrintExpr { pieces }
    }

    /// Resolve the names and calls the pieces use.
    ///
    /// # Arguments
    ///
    /// * `r` - The resolver
    pub(crate) fn resolve(&mut self, r: &mut Resolver) {
        for piece in &mut self.pieces {
            match piece {
                PrintPiece::Text(_) => {}
                // Resolved again on each pass, as its fields' slots are
                PrintPiece::Struct(v, _, fields) => {
                    v.resolve(r);
                    for (_, field) in fields {
                        r.print_whole = true;
                        field.resolve(r);
                    }
                }
                PrintPiece::AsText(v) => {
                    v.resolve(r);
                }
                PrintPiece::Value(v) => {
                    // A value on its own may be an aggregate, shown whole
                    r.print_whole = v.pieces.len() == 1;
                    let info = v.resolve(r);
                    r.print_whole = false;
                    // A value of a container's type is shown with its
                    // fields
                    if let Ty::Container(id) = info.ty {
                        if let Some(shown) = struct_print(v, id, r) {
                            *piece = shown;
                        }
                    }
                }
            }
        }
    }

    /// Run the calls the pieces use, and check that every piece can be
    /// written, so that nothing is written if one can't.
    ///
    /// # Arguments
    ///
    /// * `expectb` - The running script
    ///
    /// # Errors
    ///
    /// Returns an error naming what can't be written.
    pub(crate) fn check(
        &self,
        expectb: &mut Expectb,
    ) -> Result<(), ExpectbExecutorError> {
        for piece in &self.pieces {
            match piece {
                PrintPiece::Value(v) | PrintPiece::AsText(v) => {
                    v.run_calls(expectb)?;
                }
                PrintPiece::Struct(v, _, fields) => {
                    v.run_calls(expectb)?;
                    // Its fields are decoded only if it is the container
                    if is_bytes(v, expectb) {
                        for (_, field) in fields {
                            field.run_calls(expectb)?;
                        }
                    }
                }
                PrintPiece::Text(_) => {}
            }
        }
        self.write_checked(expectb, &mut std::io::sink())
    }

    /// Write the pieces, as check() has found they can be.
    ///
    /// # Arguments
    ///
    /// * `expectb` - The running script
    /// * `out`     - Where to write
    ///
    /// # Errors
    ///
    /// Returns an error if the writing fails.
    pub(crate) fn write_to(
        &self,
        expectb: &Expectb,
        out: &mut dyn std::io::Write,
    ) -> std::io::Result<()> {
        self.write_checked(expectb, out).map_err(|e| match e {
            ExpectbExecutorError::IoError(e) => e,
            other => std::io::Error::other(other.to_string()),
        })
    }

    /// Write the pieces.
    ///
    /// # Arguments
    ///
    /// * `expectb` - The running script
    /// * `out`     - Where to write
    ///
    /// # Errors
    ///
    /// Returns an error if working out a piece, or the writing, fails.
    fn write_checked(
        &self,
        expectb: &Expectb,
        out: &mut dyn std::io::Write,
    ) -> Result<(), ExpectbExecutorError> {
        for piece in &self.pieces {
            match piece {
                PrintPiece::Text(text) => out.write_all(text.as_bytes())?,
                PrintPiece::Value(v) => v.write_shown(expectb, out)?,
                PrintPiece::AsText(v) => v.write_text(expectb, out)?,
                PrintPiece::Struct(v, _, _) if !is_bytes(v, expectb) => {
                    v.write_shown(expectb, out)?
                }
                PrintPiece::Struct(_, name, fields) => {
                    write!(out, "{} {{ ", name)?;
                    for (i, (label, field)) in fields.iter().enumerate() {
                        if i > 0 {
                            out.write_all(b", ")?;
                        }
                        write!(out, "{}: ", label)?;
                        field.write_shown(expectb, out)?;
                    }
                    out.write_all(b" }")?;
                }
            }
        }
        Ok(())
    }
}

/// Make the print of a value of an XTCE container's type that shows its
/// fields.
///
/// # Arguments
///
/// * `v`         - The value, resolved
/// * `container` - The container
/// * `r`         - The resolver
///
/// # Returns
///
/// The print, or None if the value is several pieces, or the container's
/// entries can't be had.
fn struct_print(
    v: &ValueExpr,
    container: crate::xtce::XtceId,
    r: &mut Resolver,
) -> Option<PrintPiece> {
    let [piece] = v.pieces.as_slice() else {
        return None;
    };
    let (name, entries) = r.xtce_entries(container)?;
    let mut fields = Vec::new();
    for entry in entries {
        let mut field = ValueExpr::at_line(
            vec![Piece::Member(
                Box::new(piece.clone()),
                crate::xtce::XtceRef::new(&entry, v.line),
                crate::xtce::XtceId(usize::MAX),
                usize::MAX,
            )],
            v.line,
        );
        r.print_whole = true;
        field.resolve(r);
        fields.push((entry, field));
    }
    Some(PrintPiece::Struct(v.clone(), name, fields))
}

/// Say whether a value is bytes, as a container's value is when it is
/// the container, and not, say, timeout.
///
/// # Arguments
///
/// * `v`       - The value
/// * `expectb` - The running script
///
/// # Returns
///
/// True if it is bytes.
fn is_bytes(v: &ValueExpr, expectb: &Expectb) -> bool {
    match v.pieces.as_slice() {
        [piece] => matches!(eval(piece, expectb, v.line), Ok(Ev::Bytes(_))),
        _ => false,
    }
}

/// A string shown as a text string, quoted, as print takes it. Showing
/// it writes straight to where it goes, allocating nothing, so that -v's
/// trace of a command that prints text runs under
/// --mem-alloc=parsing-only.
pub struct Quoted<'a>(
    /// The string
    pub &'a str,
);

impl fmt::Display for Quoted<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        use fmt::Write;
        f.write_char('"')?;
        for c in self.0.chars() {
            match c {
                '\r' => f.write_str("\\r")?,
                '\n' => f.write_str("\\n")?,
                '\\' => f.write_str("\\\\")?,
                '{' => f.write_str("{{")?,
                '}' => f.write_str("}}")?,
                '%' => f.write_str("\\%")?,
                c => f.write_char(c)?,
            }
        }
        f.write_char('"')
    }
}

impl fmt::Display for PrintExpr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, piece) in self.pieces.iter().enumerate() {
            if i > 0 {
                write!(f, " ")?;
            }
            match piece {
                PrintPiece::Text(text) => write!(f, "{}", Quoted(text))?,
                PrintPiece::Value(v) => match v.pieces.first() {
                    Some(p) if i > 0 && p.starts_ambiguously() => {
                        write!(f, "({})", v)?
                    }
                    _ => write!(f, "{}", v)?,
                },
                PrintPiece::AsText(v) => write!(f, "text({})", v)?,
                PrintPiece::Struct(v, _, _) => write!(f, "{}", v)?,
            }
        }
        Ok(())
    }
}
