//! Typed numbers: the built-in types a script can give a value, the
//! numbers of those types, and Rust's operators and conversions on them.
//!
//! An integer or float written in a script has no type until it meets
//! one: `$seq + 1` gives the 1 the type of `$seq`. Alone, an integer is
//! an `i64` and a float an `f64`. A number wider than a byte has a byte
//! order only if its type says so, as `u16be` and `u16le` do, and only a
//! number with an order, or a one-byte number, can be joined to bytes.

use std::fmt;

/// A built-in number type, without its byte order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Prim {
    /// An unsigned 8-bit integer
    U8,
    /// An unsigned 16-bit integer
    U16,
    /// An unsigned 32-bit integer
    U32,
    /// An unsigned 64-bit integer
    U64,
    /// A signed 8-bit integer
    I8,
    /// A signed 16-bit integer
    I16,
    /// A signed 32-bit integer
    I32,
    /// A signed 64-bit integer
    I64,
    /// A 32-bit float
    F32,
    /// A 64-bit float
    F64,
    /// true or false, one byte when sent
    Bool,
}

impl Prim {
    /// Give the type's size in bytes.
    ///
    /// # Returns
    ///
    /// The size.
    pub fn size(self) -> usize {
        match self {
            Prim::U8 | Prim::I8 | Prim::Bool => 1,
            Prim::U16 | Prim::I16 => 2,
            Prim::U32 | Prim::I32 | Prim::F32 => 4,
            Prim::U64 | Prim::I64 | Prim::F64 => 8,
        }
    }

    /// Say whether the type is an integer.
    ///
    /// # Returns
    ///
    /// True for an integer type.
    pub fn is_int(self) -> bool {
        !matches!(self, Prim::F32 | Prim::F64 | Prim::Bool)
    }

    /// Say whether the type is a float.
    ///
    /// # Returns
    ///
    /// True for f32 and f64.
    pub fn is_float(self) -> bool {
        matches!(self, Prim::F32 | Prim::F64)
    }

    /// Say whether the type is a signed integer.
    ///
    /// # Returns
    ///
    /// True for i8 through i64.
    fn is_signed(self) -> bool {
        matches!(self, Prim::I8 | Prim::I16 | Prim::I32 | Prim::I64)
    }

    /// Give the smallest and largest values of an integer type.
    ///
    /// # Returns
    ///
    /// The range.
    fn range(self) -> (i128, i128) {
        let bits = 8 * self.size() as u32;
        match self.is_signed() {
            true => (-(1i128 << (bits - 1)), (1i128 << (bits - 1)) - 1),
            false => (0, (1i128 << bits) - 1),
        }
    }

    /// Give the type's name, as a script writes it.
    ///
    /// # Returns
    ///
    /// The name, such as "u16".
    fn name(self) -> &'static str {
        match self {
            Prim::U8 => "u8",
            Prim::U16 => "u16",
            Prim::U32 => "u32",
            Prim::U64 => "u64",
            Prim::I8 => "i8",
            Prim::I16 => "i16",
            Prim::I32 => "i32",
            Prim::I64 => "i64",
            Prim::F32 => "f32",
            Prim::F64 => "f64",
            Prim::Bool => "bool",
        }
    }
}

/// The order of a number's bytes when it is sent or joined.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Order {
    /// Big-endian: the most significant byte first
    Be,
    /// Little-endian: the least significant byte first
    Le,
}

/// A built-in number type, with its byte order if it has one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NumType {
    /// The kind of number
    pub prim: Prim,
    /// The order of its bytes, or None for a type that has none
    pub order: Option<Order>,
}

impl NumType {
    /// Make a type with no byte order.
    ///
    /// # Arguments
    ///
    /// * `prim` - The kind of number
    ///
    /// # Returns
    ///
    /// The type.
    pub const fn plain(prim: Prim) -> NumType {
        NumType { prim, order: None }
    }

    /// Find the built-in type a word names, such as `u16` or `u16be`.
    /// One-byte types have no `be` or `le` forms.
    ///
    /// # Arguments
    ///
    /// * `word` - The word
    ///
    /// # Returns
    ///
    /// The type, or None if the word names none.
    pub fn parse(word: &str) -> Option<NumType> {
        let (base, order) = match word.len() > 2 {
            true => match word.split_at(word.len() - 2) {
                (base, "be") => (base, Some(Order::Be)),
                (base, "le") => (base, Some(Order::Le)),
                _ => (word, None),
            },
            false => (word, None),
        };
        let prim = match base {
            "u8" => Prim::U8,
            "u16" => Prim::U16,
            "u32" => Prim::U32,
            "u64" => Prim::U64,
            "i8" => Prim::I8,
            "i16" => Prim::I16,
            "i32" => Prim::I32,
            "i64" => Prim::I64,
            "f32" => Prim::F32,
            "f64" => Prim::F64,
            "bool" => Prim::Bool,
            _ => return None,
        };
        if order.is_some() && prim.size() == 1 {
            return None;
        }
        Some(NumType { prim, order })
    }

    /// Say whether a number of the type can be joined to bytes or sent:
    /// it is one byte, or has a byte order.
    ///
    /// # Returns
    ///
    /// True if it has a byte encoding.
    pub fn encodable(self) -> bool {
        self.prim.size() == 1 || self.order.is_some()
    }

    /// Explain why a number of the type can't be joined or sent.
    ///
    /// # Returns
    ///
    /// The explanation.
    pub fn not_encodable(self) -> String {
        format!(
            "a {} has no byte order, so it can't be sent or joined to \
             bytes: give it the type {}be or {}le",
            self, self, self
        )
    }
}

impl fmt::Display for NumType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.prim.name())?;
        match self.order {
            Some(Order::Be) => write!(f, "be"),
            Some(Order::Le) => write!(f, "le"),
            None => Ok(()),
        }
    }
}

/// The type a script gives a value, after `:` in an assignment or after
/// `as`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Type {
    /// Bytes, as values are when no type is given
    Bytes,
    /// A number
    Num(NumType),
    /// An array of numbers of one type, with its length
    Array(NumType, usize),
    /// An XTCE container, by the handle the XTCE gave it: its bytes,
    /// whose fields can be read as `$v.Field`
    Container(crate::xtce::XtceId),
}

impl Type {
    /// Find the built-in type a word names: `bytes` or a number type.
    ///
    /// # Arguments
    ///
    /// * `word` - The word
    ///
    /// # Returns
    ///
    /// The type, or None if the word names none.
    pub fn parse(word: &str) -> Option<Type> {
        match word {
            "bytes" => Some(Type::Bytes),
            word => NumType::parse(word).map(Type::Num),
        }
    }
}

impl fmt::Display for Type {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Type::Bytes => write!(f, "bytes"),
            Type::Num(t) => write!(f, "{}", t),
            Type::Array(t, n) => write!(f, "[{}; {}]", t, n),
            Type::Container(_) => write!(f, "an XTCE container"),
        }
    }
}

/// What type a number has: one of the built-in types, or none yet, for
/// a number written in the script, which takes the type it meets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NumKind {
    /// A number of a built-in type
    Typed(NumType),
    /// An integer written in the script, not yet given a type
    Int,
    /// A float written in the script, not yet given a type
    Float,
}

impl fmt::Display for NumKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            NumKind::Typed(t) => write!(f, "{}", t),
            NumKind::Int => write!(f, "integer"),
            NumKind::Float => write!(f, "float"),
        }
    }
}

/// The value of a number, whatever its type. An integer's value is
/// always in its type's range.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Raw {
    /// An integer
    Int(i128),
    /// A float; an f32's value is always one an f32 can hold
    Float(f64),
    /// true or false
    Bool(bool),
}

/// A unary operator.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnOp {
    /// `-`, negation
    Neg,
    /// `!`, logical or bitwise not
    Not,
}

impl UnOp {
    /// Give the operator as a script writes it.
    ///
    /// # Returns
    ///
    /// The operator.
    pub fn symbol(self) -> &'static str {
        match self {
            UnOp::Neg => "-",
            UnOp::Not => "!",
        }
    }
}

/// A binary operator.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BinOp {
    /// `*`
    Mul,
    /// `/`
    Div,
    /// `%`
    Rem,
    /// `+`
    Add,
    /// `-`
    Sub,
    /// `<<`
    Shl,
    /// `>>`
    Shr,
    /// `&`
    BitAnd,
    /// `^`
    BitXor,
    /// `|`
    BitOr,
    /// `==`
    Eq,
    /// `!=`
    Ne,
    /// `<`
    Lt,
    /// `<=`
    Le,
    /// `>`
    Gt,
    /// `>=`
    Ge,
    /// `&&`, short-circuit
    And,
    /// `||`, short-circuit
    Or,
}

/// How tightly `as` binds: tighter than every binary operator
pub const AS_PRECEDENCE: u8 = 10;

/// How tightly a unary operator binds: tighter than `as`
pub const UNARY_PRECEDENCE: u8 = 11;

impl BinOp {
    /// Give the operator as a script writes it.
    ///
    /// # Returns
    ///
    /// The operator.
    pub fn symbol(self) -> &'static str {
        match self {
            BinOp::Mul => "*",
            BinOp::Div => "/",
            BinOp::Rem => "%",
            BinOp::Add => "+",
            BinOp::Sub => "-",
            BinOp::Shl => "<<",
            BinOp::Shr => ">>",
            BinOp::BitAnd => "&",
            BinOp::BitXor => "^",
            BinOp::BitOr => "|",
            BinOp::Eq => "==",
            BinOp::Ne => "!=",
            BinOp::Lt => "<",
            BinOp::Le => "<=",
            BinOp::Gt => ">",
            BinOp::Ge => ">=",
            BinOp::And => "&&",
            BinOp::Or => "||",
        }
    }

    /// Give how tightly the operator binds, as in Rust: a higher number
    /// binds tighter.
    ///
    /// # Returns
    ///
    /// The precedence, from 1 for `||` to 9 for `*`.
    pub fn precedence(self) -> u8 {
        match self {
            BinOp::Or => 1,
            BinOp::And => 2,
            BinOp::Eq
            | BinOp::Ne
            | BinOp::Lt
            | BinOp::Le
            | BinOp::Gt
            | BinOp::Ge => 3,
            BinOp::BitOr => 4,
            BinOp::BitXor => 5,
            BinOp::BitAnd => 6,
            BinOp::Shl | BinOp::Shr => 7,
            BinOp::Add | BinOp::Sub => 8,
            BinOp::Mul | BinOp::Div | BinOp::Rem => 9,
        }
    }

    /// Say whether the operator compares, giving a bool.
    ///
    /// # Returns
    ///
    /// True for `==`, `!=`, `<`, `<=`, `>` and `>=`.
    pub fn is_comparison(self) -> bool {
        self.precedence() == 3
    }

    /// Say whether the operator is a shift, whose sides may have
    /// different types.
    ///
    /// # Returns
    ///
    /// True for `<<` and `>>`.
    fn is_shift(self) -> bool {
        matches!(self, BinOp::Shl | BinOp::Shr)
    }
}

/// A number: a value of a built-in type, or one written in the script
/// that has no type yet.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Num {
    /// Its type
    pub kind: NumKind,
    /// Its value
    pub raw: Raw,
}

impl Num {
    /// Make an integer written in the script, with no type yet.
    ///
    /// # Arguments
    ///
    /// * `n` - The integer
    ///
    /// # Returns
    ///
    /// The number.
    pub fn int(n: i128) -> Num {
        Num {
            kind: NumKind::Int,
            raw: Raw::Int(n),
        }
    }

    /// Make a float written in the script, with no type yet.
    ///
    /// # Arguments
    ///
    /// * `x` - The float
    ///
    /// # Returns
    ///
    /// The number.
    pub fn float(x: f64) -> Num {
        Num {
            kind: NumKind::Float,
            raw: Raw::Float(x),
        }
    }

    /// Make a bool.
    ///
    /// # Arguments
    ///
    /// * `b` - The value
    ///
    /// # Returns
    ///
    /// The number, of type bool.
    pub fn bool(b: bool) -> Num {
        Num {
            kind: NumKind::Typed(NumType::plain(Prim::Bool)),
            raw: Raw::Bool(b),
        }
    }

    /// Make an f64, as config gives.
    ///
    /// # Arguments
    ///
    /// * `x` - The value
    ///
    /// # Returns
    ///
    /// The number, of type f64.
    pub fn f64(x: f64) -> Num {
        Num {
            kind: NumKind::Typed(NumType::plain(Prim::F64)),
            raw: Raw::Float(x),
        }
    }

    /// Give the number's type, once it has one: an integer written in
    /// the script becomes an i64, and a float an f64.
    ///
    /// # Returns
    ///
    /// The number with a type.
    ///
    /// # Errors
    ///
    /// Returns an error if an integer doesn't fit in an i64.
    pub fn settle(self) -> Result<Num, String> {
        match self.kind {
            NumKind::Typed(_) => Ok(self),
            NumKind::Int => self.fit(NumType::plain(Prim::I64)),
            NumKind::Float => self.fit(NumType::plain(Prim::F64)),
        }
    }

    /// Give the number a type it meets, as a number written in the script
    /// takes the type of the other side of an operator, or of an
    /// assignment's type. A number that has a type already keeps it, and
    /// must have that one.
    ///
    /// # Arguments
    ///
    /// * `ty` - The type
    ///
    /// # Returns
    ///
    /// The number, of that type.
    ///
    /// # Errors
    ///
    /// Returns an error if it has another type, or doesn't fit.
    pub fn fit(self, ty: NumType) -> Result<Num, String> {
        let typed = |raw| Num {
            kind: NumKind::Typed(ty),
            raw,
        };
        match (self.kind, self.raw) {
            (NumKind::Typed(t), _) if t == ty => Ok(self),
            (NumKind::Typed(t), _) => Err(format!(
                "a {} is given where a {} is wanted: convert it with as",
                t, ty
            )),
            (NumKind::Int, Raw::Int(n)) if ty.prim.is_int() => {
                let (lo, hi) = ty.prim.range();
                match (lo..=hi).contains(&n) {
                    true => Ok(typed(Raw::Int(n))),
                    false => Err(format!("{} doesn't fit in a {}", n, ty)),
                }
            }
            (NumKind::Int, Raw::Int(n)) if ty.prim.is_float() => {
                Ok(typed(Raw::Float(round_float(ty.prim, n as f64))))
            }
            (NumKind::Float, Raw::Float(x)) if ty.prim.is_float() => {
                Ok(typed(Raw::Float(round_float(ty.prim, x))))
            }
            (NumKind::Float, Raw::Float(x)) if ty.prim.is_int() => Err(
                format!("{} isn't a whole number, so it can't be a {}", x, ty),
            ),
            _ => Err(format!("{} can't be a {}", self, ty)),
        }
    }

    /// Check, without converting it, that the number is within the range
    /// of a type: for an integer type, that it is, rounded toward zero,
    /// one of the type's values, as converting it with `as` would
    /// otherwise wrap or saturate it. Any number is within a float or
    /// bool type.
    ///
    /// # Arguments
    ///
    /// * `ty` - The type
    ///
    /// # Errors
    ///
    /// Returns a message for a number outside the type's range.
    pub fn within(self, ty: NumType) -> Result<(), String> {
        if !ty.prim.is_int() {
            return Ok(());
        }
        let (lo, hi) = ty.prim.range();
        let inside = match self.raw {
            Raw::Int(n) => (lo..=hi).contains(&n),
            Raw::Float(x) => {
                let x = x.trunc();
                x >= lo as f64 && x <= hi as f64
            }
            Raw::Bool(_) => true,
        };
        match inside {
            true => Ok(()),
            false => Err(format!("{} doesn't fit in a {}", self, ty)),
        }
    }

    /// Give the number as an index, a whole number that isn't negative.
    ///
    /// # Returns
    ///
    /// The index.
    ///
    /// # Errors
    ///
    /// Returns an error for a negative number or one that isn't an
    /// integer.
    pub fn index(self) -> Result<usize, String> {
        match (self.kind, self.raw) {
            (NumKind::Int, Raw::Int(n)) | (NumKind::Typed(_), Raw::Int(n)) => {
                usize::try_from(n)
                    .map_err(|_| format!("an index of {} is out of range", n))
            }
            _ => {
                Err(format!("an index must be an integer, not a {}", self.kind))
            }
        }
    }

    /// Give the number as a bool, as `if`, `&&`, `||` and `!` take.
    ///
    /// # Returns
    ///
    /// Its value.
    ///
    /// # Errors
    ///
    /// Returns an error if it isn't a bool.
    pub fn truth(self) -> Result<bool, String> {
        match self.raw {
            Raw::Bool(b) => Ok(b),
            _ => Err(format!("a bool is wanted, not a {}", self.kind)),
        }
    }

    /// Give the number as a float, for a number of seconds.
    ///
    /// # Returns
    ///
    /// Its value.
    ///
    /// # Errors
    ///
    /// Returns an error for a bool.
    pub fn as_f64(self) -> Result<f64, String> {
        match self.raw {
            Raw::Int(n) => Ok(n as f64),
            Raw::Float(x) => Ok(x),
            Raw::Bool(_) => Err("a number is wanted, not a bool".to_string()),
        }
    }

    /// Apply a unary operator.
    ///
    /// # Arguments
    ///
    /// * `op` - The operator
    ///
    /// # Returns
    ///
    /// The result.
    ///
    /// # Errors
    ///
    /// Returns an error if the operator doesn't apply to the number's
    /// type, or the result doesn't fit.
    pub fn unary(self, op: UnOp) -> Result<Num, String> {
        match (op, self.raw) {
            (UnOp::Not, Raw::Bool(b)) => Ok(Num::bool(!b)),
            (UnOp::Neg, Raw::Bool(_)) => {
                Err("a bool can't be negated: use !".to_string())
            }
            (UnOp::Not, Raw::Float(_)) => {
                Err(format!("! doesn't apply to a {}", self.kind))
            }
            (UnOp::Neg, Raw::Float(x)) => Ok(self.with(Raw::Float(-x))),
            (UnOp::Neg, Raw::Int(n)) => match self.kind {
                NumKind::Typed(t) if !t.prim.is_signed() => {
                    Err(format!("a {} can't be negated", t))
                }
                _ => self.int_result(n.checked_neg(), || format!("-{}", n)),
            },
            (UnOp::Not, Raw::Int(n)) => match self.kind {
                NumKind::Typed(t) if !t.prim.is_signed() => {
                    Ok(self.with(Raw::Int(!n & t.prim.range().1)))
                }
                _ => Ok(self.with(Raw::Int(!n))),
            },
        }
    }

    /// Apply a binary operator other than `&&` and `||`, which the caller
    /// handles, as they don't always look at both sides.
    ///
    /// # Arguments
    ///
    /// * `op`    - The operator
    /// * `other` - The right side
    ///
    /// # Returns
    ///
    /// The result: a bool for a comparison, and otherwise a number of the
    /// sides' type.
    ///
    /// # Errors
    ///
    /// Returns an error if the sides' types differ, or the operator
    /// doesn't apply to them, on overflow, and on dividing an integer by
    /// zero.
    pub fn binary(self, op: BinOp, other: Num) -> Result<Num, String> {
        if op.is_shift() {
            return self.shift(op, other);
        }
        let (a, b) = unify(self, other, op)?;
        if op.is_comparison() {
            return compare(op, a, b).map(Num::bool);
        }
        match (a.raw, b.raw) {
            (Raw::Bool(x), Raw::Bool(y)) => match op {
                BinOp::BitAnd => Ok(Num::bool(x & y)),
                BinOp::BitOr => Ok(Num::bool(x | y)),
                BinOp::BitXor => Ok(Num::bool(x ^ y)),
                _ => Err(format!("{} doesn't apply to a bool", op.symbol())),
            },
            (Raw::Float(x), Raw::Float(y)) => {
                let z = match op {
                    BinOp::Mul => x * y,
                    BinOp::Div => x / y,
                    BinOp::Rem => x % y,
                    BinOp::Add => x + y,
                    BinOp::Sub => x - y,
                    _ => {
                        return Err(format!(
                            "{} doesn't apply to a {}",
                            op.symbol(),
                            a.kind
                        ))
                    }
                };
                let z = match a.kind {
                    NumKind::Typed(t) => round_float(t.prim, z),
                    _ => z,
                };
                Ok(a.with(Raw::Float(z)))
            }
            (Raw::Int(x), Raw::Int(y)) => {
                let shown = || format!("{} {} {}", x, op.symbol(), y);
                if matches!(op, BinOp::Div | BinOp::Rem) && y == 0 {
                    return Err(format!("{} divides by zero", shown()));
                }
                let z = match op {
                    BinOp::Mul => x.checked_mul(y),
                    BinOp::Div => x.checked_div(y),
                    BinOp::Rem => x.checked_rem(y),
                    BinOp::Add => x.checked_add(y),
                    BinOp::Sub => x.checked_sub(y),
                    BinOp::BitAnd => Some(x & y),
                    BinOp::BitOr => Some(x | y),
                    BinOp::BitXor => Some(x ^ y),
                    _ => unreachable!("internal error: {:?}", op),
                };
                a.int_result(z, shown)
            }
            _ => unreachable!("internal error: unified numbers differ"),
        }
    }

    /// Shift an integer left or right, as Rust does: the amount may be of
    /// any integer type, bits shifted out are lost, and `>>` of a signed
    /// integer keeps its sign.
    ///
    /// # Arguments
    ///
    /// * `op`     - `<<` or `>>`
    /// * `amount` - How far
    ///
    /// # Returns
    ///
    /// The result, of the left side's type.
    ///
    /// # Errors
    ///
    /// Returns an error if either side isn't an integer, or the amount is
    /// negative or as large as the type's width.
    fn shift(self, op: BinOp, amount: Num) -> Result<Num, String> {
        let (Raw::Int(x), Raw::Int(n)) = (self.raw, amount.raw) else {
            return Err(format!("{} takes integers", op.symbol()));
        };
        let bits = match self.kind {
            NumKind::Typed(t) => 8 * t.prim.size() as i128,
            _ => 127,
        };
        if !(0..bits).contains(&n) {
            return Err(format!(
                "{} {} {} shifts too far for a {}",
                x,
                op.symbol(),
                n,
                self.kind
            ));
        }
        let z = match op {
            BinOp::Shl => x << n,
            _ => x >> n,
        };
        Ok(self.with(Raw::Int(match self.kind {
            NumKind::Typed(t) => wrap(t.prim, z),
            _ => z,
        })))
    }

    /// Convert the number to a type, as `as` does, following Rust:
    /// integers wrap, floats become integers by rounding toward zero and
    /// saturating, and a bool becomes 0 or 1.
    ///
    /// # Arguments
    ///
    /// * `ty` - The type
    ///
    /// # Returns
    ///
    /// The number, of that type.
    ///
    /// # Errors
    ///
    /// Returns an error for a conversion Rust doesn't allow: to a bool
    /// from anything else, or from a bool to a float.
    pub fn cast(self, ty: NumType) -> Result<Num, String> {
        let raw = match (self.raw, ty.prim) {
            (Raw::Bool(b), Prim::Bool) => Raw::Bool(b),
            (_, Prim::Bool) => {
                return Err(format!(
                    "a {} can't be converted to a bool: compare it, as \
                     with != 0",
                    self.kind
                ))
            }
            (Raw::Bool(_), p) if p.is_float() => {
                return Err(format!("a bool can't be converted to a {}", ty))
            }
            (Raw::Bool(b), p) => Raw::Int(wrap(p, b as i128)),
            (Raw::Int(n), p) if p.is_float() => {
                Raw::Float(round_float(p, n as f64))
            }
            (Raw::Int(n), p) => Raw::Int(wrap(p, n)),
            (Raw::Float(x), p) if p.is_float() => Raw::Float(round_float(p, x)),
            (Raw::Float(x), p) => {
                let (lo, hi) = p.range();
                Raw::Int(match x.is_nan() {
                    true => 0,
                    false => (x.trunc().clamp(lo as f64, hi as f64)) as i128,
                })
            }
        };
        Ok(Num {
            kind: NumKind::Typed(ty),
            raw,
        })
    }

    /// Write the number's bytes, in its type's byte order.
    ///
    /// # Arguments
    ///
    /// * `out` - Where to write them
    ///
    /// # Returns
    ///
    /// How many bytes it has.
    ///
    /// # Errors
    ///
    /// Returns an error if it has no type, or its type has no byte order.
    pub fn encode(self, out: &mut [u8; 8]) -> Result<usize, String> {
        let ty = match self.kind {
            NumKind::Typed(t) => t,
            NumKind::Int | NumKind::Float => {
                return Err(format!(
                    "{} has no size or byte order, so it can't be sent or \
                     joined to bytes: give it a type, as {} as u8, or \
                     write the bytes, as 0d[{}]",
                    self, self, self
                ))
            }
        };
        if !ty.encodable() {
            return Err(ty.not_encodable());
        }
        let size = ty.prim.size();
        let bits: u64 = match self.raw {
            Raw::Bool(b) => b as u64,
            Raw::Int(n) => n as u64,
            Raw::Float(x) if ty.prim == Prim::F32 => {
                (x as f32).to_bits() as u64
            }
            Raw::Float(x) => x.to_bits(),
        };
        let be = bits.to_be_bytes();
        let le = bits.to_le_bytes();
        match ty.order {
            Some(Order::Le) => out[..size].copy_from_slice(&le[..size]),
            _ => out[..size].copy_from_slice(&be[8 - size..]),
        }
        Ok(size)
    }

    /// Read a number of a type from its bytes, in the type's byte order.
    ///
    /// # Arguments
    ///
    /// * `bytes` - The bytes
    /// * `ty`    - The type
    ///
    /// # Returns
    ///
    /// The number.
    ///
    /// # Errors
    ///
    /// Returns an error if the type has no byte order, the bytes are the
    /// wrong length for it, or a bool's byte is neither 0 nor 1.
    pub fn decode(bytes: &[u8], ty: NumType) -> Result<Num, String> {
        if !ty.encodable() {
            return Err(format!(
                "bytes can't be read as a {}, which has no byte order: \
                 use {}be or {}le",
                ty, ty, ty
            ));
        }
        let size = ty.prim.size();
        if bytes.len() != size {
            return Err(format!(
                "{} bytes can't be read as a {}, which is {} bytes",
                bytes.len(),
                ty,
                size
            ));
        }
        let mut word = [0u8; 8];
        let bits = match ty.order {
            Some(Order::Le) => {
                word[..size].copy_from_slice(bytes);
                u64::from_le_bytes(word)
            }
            _ => {
                word[8 - size..].copy_from_slice(bytes);
                u64::from_be_bytes(word)
            }
        };
        let raw = match ty.prim {
            Prim::Bool => match bits {
                0 => Raw::Bool(false),
                1 => Raw::Bool(true),
                b => return Err(format!("a bool is 0 or 1, not {}", b)),
            },
            Prim::F32 => Raw::Float(f32::from_bits(bits as u32) as f64),
            Prim::F64 => Raw::Float(f64::from_bits(bits)),
            p => Raw::Int(wrap(p, bits as i128)),
        };
        Ok(Num {
            kind: NumKind::Typed(ty),
            raw,
        })
    }

    /// Give a number of the same type with another value.
    ///
    /// # Arguments
    ///
    /// * `raw` - The value
    ///
    /// # Returns
    ///
    /// The number.
    fn with(self, raw: Raw) -> Num {
        Num {
            kind: self.kind,
            raw,
        }
    }

    /// Give the result of integer arithmetic, checking that it fits the
    /// number's type.
    ///
    /// # Arguments
    ///
    /// * `z`     - The result, or None if it overflowed even an i128
    /// * `shown` - Says what was worked out, for the error
    ///
    /// # Returns
    ///
    /// The number.
    ///
    /// # Errors
    ///
    /// Returns an overflow error if it doesn't fit.
    fn int_result(
        self,
        z: Option<i128>,
        shown: impl FnOnce() -> String,
    ) -> Result<Num, String> {
        let fits = match (z, self.kind) {
            (Some(z), NumKind::Typed(t)) => {
                let (lo, hi) = t.prim.range();
                (lo..=hi).contains(&z)
            }
            (Some(_), _) => true,
            (None, _) => false,
        };
        match (fits, z) {
            (true, Some(z)) => Ok(self.with(Raw::Int(z))),
            _ => Err(format!(
                "{}{} doesn't fit in a {}",
                OVERFLOW,
                shown(),
                self.kind
            )),
        }
    }
}

/// What begins the message of arithmetic that overflows its type, so
/// that such an error can be told from others, as dividing by zero.
pub const OVERFLOW: &str = "overflow: ";

/// Say whether an error from arithmetic on numbers is an overflow.
///
/// # Arguments
///
/// * `message` - The error's message
///
/// # Returns
///
/// True if the arithmetic overflowed its type.
pub fn is_overflow(message: &str) -> bool {
    message.starts_with(OVERFLOW)
}

/// Wrap an integer into a type's range, as Rust's `as` does.
///
/// # Arguments
///
/// * `prim` - The integer type
/// * `n`    - The integer
///
/// # Returns
///
/// The integer, wrapped.
fn wrap(prim: Prim, n: i128) -> i128 {
    let bits = 8 * prim.size() as u32;
    let low = n & ((1i128 << bits) - 1);
    match prim.is_signed() && low >= 1i128 << (bits - 1) {
        true => low - (1i128 << bits),
        false => low,
    }
}

/// Round a float to what a float type holds.
///
/// # Arguments
///
/// * `prim` - f32 or f64
/// * `x`    - The float
///
/// # Returns
///
/// The float, rounded.
fn round_float(prim: Prim, x: f64) -> f64 {
    match prim {
        Prim::F32 => x as f32 as f64,
        _ => x,
    }
}

/// Give both sides of an operator the same type: a number written in the
/// script takes the other side's type.
///
/// # Arguments
///
/// * `a`  - The left side
/// * `b`  - The right side
/// * `op` - The operator, for errors
///
/// # Returns
///
/// Both sides, of one type.
///
/// # Errors
///
/// Returns an error if their types differ.
fn unify(a: Num, b: Num, op: BinOp) -> Result<(Num, Num), String> {
    match (a.kind, b.kind) {
        (NumKind::Typed(x), NumKind::Typed(y)) if x == y => Ok((a, b)),
        (NumKind::Typed(x), NumKind::Typed(y)) => Err(format!(
            "both sides of {} must have the same type, not {} and {}: \
             convert one with as",
            op.symbol(),
            x,
            y
        )),
        (NumKind::Typed(x), _) => Ok((a, b.fit(x)?)),
        (_, NumKind::Typed(y)) => Ok((a.fit(y)?, b)),
        (x, y) if x == y => Ok((a, b)),
        _ => Err(format!(
            "an integer and a float can't be mixed by {}: write the \
             integer as a float, as 2.0",
            op.symbol()
        )),
    }
}

/// Compare two numbers of one type.
///
/// # Arguments
///
/// * `op` - The comparison
/// * `a`  - The left side
/// * `b`  - The right side
///
/// # Returns
///
/// Whether it holds.
///
/// # Errors
///
/// Never, but has the same form as the other operators.
fn compare(op: BinOp, a: Num, b: Num) -> Result<bool, String> {
    let order = match (a.raw, b.raw) {
        (Raw::Int(x), Raw::Int(y)) => x.partial_cmp(&y),
        (Raw::Float(x), Raw::Float(y)) => x.partial_cmp(&y),
        (Raw::Bool(x), Raw::Bool(y)) => x.partial_cmp(&y),
        _ => None,
    };
    use std::cmp::Ordering::*;
    Ok(match (op, order) {
        (BinOp::Ne, None) => true,
        (_, None) => false,
        (BinOp::Eq, Some(o)) => o == Equal,
        (BinOp::Ne, Some(o)) => o != Equal,
        (BinOp::Lt, Some(o)) => o == Less,
        (BinOp::Le, Some(o)) => o != Greater,
        (BinOp::Gt, Some(o)) => o == Greater,
        (BinOp::Ge, Some(o)) => o != Less,
        _ => unreachable!("internal error: {:?} isn't a comparison", op),
    })
}

/// Check, when a script is parsed, that two types can meet at an
/// operator, as unify() does when it runs.
///
/// # Arguments
///
/// * `a`  - The left side's type
/// * `b`  - The right side's type
/// * `op` - The operator
///
/// # Returns
///
/// The type of the result.
///
/// # Errors
///
/// Returns an error if they can't.
pub fn unify_kinds(
    a: NumKind,
    b: NumKind,
    op: BinOp,
) -> Result<NumKind, String> {
    let result = match (a, b) {
        _ if op.is_shift() => match (a, b) {
            (NumKind::Float, _) | (_, NumKind::Float) => {
                return Err(format!("{} takes integers", op.symbol()))
            }
            (NumKind::Typed(t), _) | (_, NumKind::Typed(t))
                if !t.prim.is_int() =>
            {
                return Err(format!("{} takes integers", op.symbol()))
            }
            _ => a,
        },
        (NumKind::Typed(x), NumKind::Typed(y)) if x == y => a,
        (NumKind::Typed(x), NumKind::Typed(y)) => {
            return Err(format!(
                "both sides of {} must have the same type, not {} and {}: \
                 convert one with as",
                op.symbol(),
                x,
                y
            ))
        }
        (NumKind::Typed(x), lit) | (lit, NumKind::Typed(x)) => {
            if x.prim == Prim::Bool
                || (lit == NumKind::Float && x.prim.is_int())
            {
                return Err(format!("a {} can't meet a {}", lit, x));
            }
            NumKind::Typed(x)
        }
        (x, y) if x == y => a,
        _ => {
            return Err(format!(
                "an integer and a float can't be mixed by {}: write the \
                 integer as a float, as 2.0",
                op.symbol()
            ))
        }
    };
    if op.is_comparison() {
        return Ok(NumKind::Typed(NumType::plain(Prim::Bool)));
    }
    let bad = match result {
        NumKind::Typed(t) if t.prim == Prim::Bool => {
            !matches!(op, BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor)
        }
        NumKind::Typed(t) if t.prim.is_float() => !matches!(
            op,
            BinOp::Mul | BinOp::Div | BinOp::Rem | BinOp::Add | BinOp::Sub
        ),
        NumKind::Float => !matches!(
            op,
            BinOp::Mul | BinOp::Div | BinOp::Rem | BinOp::Add | BinOp::Sub
        ),
        _ => false,
    };
    match bad {
        true => Err(format!("{} doesn't apply to a {}", op.symbol(), result)),
        false => Ok(result),
    }
}

/// Give the type two numbers share, as an array's elements must: a
/// number written in the script takes the other's type.
///
/// # Arguments
///
/// * `a` - One type
/// * `b` - The other
///
/// # Returns
///
/// The type they share, or None if they can't share one.
pub fn common_kind(a: NumKind, b: NumKind) -> Option<NumKind> {
    match (a, b) {
        (NumKind::Typed(x), NumKind::Typed(y)) => (x == y).then_some(a),
        (NumKind::Typed(x), lit) | (lit, NumKind::Typed(x)) => {
            let fits = match lit {
                NumKind::Int => x.prim != Prim::Bool,
                _ => x.prim.is_float(),
            };
            fits.then_some(NumKind::Typed(x))
        }
        (x, y) => (x == y).then_some(x),
    }
}

impl fmt::Display for Num {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (self.raw, self.kind) {
            (Raw::Int(n), _) => write!(f, "{}", n),
            (Raw::Bool(b), _) => write!(f, "{}", b),
            (Raw::Float(x), NumKind::Typed(t)) if t.prim == Prim::F32 => {
                write!(f, "{:?}", x as f32)
            }
            (Raw::Float(x), _) => write!(f, "{:?}", x),
        }
    }
}

#[cfg(test)]
mod test {
    use super::*;

    fn ty(word: &str) -> NumType {
        NumType::parse(word).unwrap()
    }

    #[test]
    fn test_parse_types() {
        assert_eq!(ty("u16be").order, Some(Order::Be));
        assert_eq!(ty("f32le").prim, Prim::F32);
        assert_eq!(ty("bool").prim, Prim::Bool);
        assert!(NumType::parse("u8be").is_none());
        assert!(NumType::parse("u128").is_none());
        assert_eq!(Type::parse("bytes"), Some(Type::Bytes));
    }

    #[test]
    fn test_literals_fit() {
        assert_eq!(Num::int(255).fit(ty("u8")).unwrap().raw, Raw::Int(255));
        assert!(Num::int(256).fit(ty("u8")).is_err());
        assert!(Num::int(-1).fit(ty("u16be")).is_err());
        assert_eq!(Num::int(2).fit(ty("f32")).unwrap().raw, Raw::Float(2.0));
        assert!(Num::float(1.5).fit(ty("i32")).is_err());
        assert!(Num::int(1).fit(ty("bool")).is_err());
        let i64 = Num::int(5).settle().unwrap();
        assert_eq!(i64.kind, NumKind::Typed(ty("i64")));
    }

    #[test]
    fn test_arithmetic() {
        let a = Num::int(250).fit(ty("u8")).unwrap();
        assert_eq!(
            a.binary(BinOp::Add, Num::int(5)).unwrap().raw,
            Raw::Int(255)
        );
        assert!(a
            .binary(BinOp::Add, Num::int(6))
            .unwrap_err()
            .contains("overflow"));
        assert!(a
            .binary(BinOp::Div, Num::int(0))
            .unwrap_err()
            .contains("zero"));
        let b = Num::int(1).fit(ty("u16")).unwrap();
        assert!(a.binary(BinOp::Add, b).unwrap_err().contains("same type"));
        assert_eq!(
            Num::int(7).binary(BinOp::Rem, Num::int(-3)).unwrap().raw,
            Raw::Int(1)
        );
        let lt = a.binary(BinOp::Lt, Num::int(251)).unwrap();
        assert_eq!(lt, Num::bool(true));
        assert!(Num::int(1).binary(BinOp::Add, Num::float(1.0)).is_err());
    }

    #[test]
    fn test_unary_and_shift() {
        let a = Num::int(5).fit(ty("u8")).unwrap();
        assert_eq!(a.unary(UnOp::Not).unwrap().raw, Raw::Int(250));
        assert!(a.unary(UnOp::Neg).is_err());
        let b = Num::int(-128).fit(ty("i8")).unwrap();
        assert!(b.unary(UnOp::Neg).unwrap_err().contains("overflow"));
        let c = Num::int(0x81).fit(ty("u8")).unwrap();
        assert_eq!(c.binary(BinOp::Shl, Num::int(1)).unwrap().raw, Raw::Int(2));
        assert!(c.binary(BinOp::Shl, Num::int(8)).is_err());
        let d = Num::int(-8).fit(ty("i16")).unwrap();
        assert_eq!(
            d.binary(BinOp::Shr, Num::int(1)).unwrap().raw,
            Raw::Int(-4)
        );
    }

    #[test]
    fn test_cast() {
        let a = Num::int(300).fit(ty("u16")).unwrap();
        assert_eq!(a.cast(ty("u8")).unwrap().raw, Raw::Int(44));
        assert_eq!(a.cast(ty("i8")).unwrap().raw, Raw::Int(44));
        let b = Num::float(-1.9).fit(ty("f64")).unwrap();
        assert_eq!(b.cast(ty("u8")).unwrap().raw, Raw::Int(0));
        assert_eq!(b.cast(ty("i8")).unwrap().raw, Raw::Int(-1));
        assert_eq!(Num::bool(true).cast(ty("u8")).unwrap().raw, Raw::Int(1));
        assert!(a.cast(ty("bool")).is_err());
        assert_eq!(Num::int(255).cast(ty("i8")).unwrap().raw, Raw::Int(-1));
    }

    #[test]
    fn test_encode_decode() {
        let mut out = [0u8; 8];
        let a = Num::int(0x1234).fit(ty("u16be")).unwrap();
        assert_eq!(a.encode(&mut out).unwrap(), 2);
        assert_eq!(&out[..2], &[0x12, 0x34]);
        let b = Num::int(0x1234).fit(ty("u16le")).unwrap();
        b.encode(&mut out).unwrap();
        assert_eq!(&out[..2], &[0x34, 0x12]);
        let c = Num::int(-2).fit(ty("i32be")).unwrap();
        c.encode(&mut out).unwrap();
        assert_eq!(&out[..4], &[0xff, 0xff, 0xff, 0xfe]);
        assert!(Num::int(1)
            .fit(ty("u16"))
            .unwrap()
            .encode(&mut out)
            .is_err());
        assert!(Num::int(1).encode(&mut out).is_err());
        assert_eq!(
            Num::decode(&[0x12, 0x34], ty("u16be")).unwrap().raw,
            Raw::Int(0x1234)
        );
        assert_eq!(Num::decode(&[0xfe], ty("i8")).unwrap().raw, Raw::Int(-2));
        assert!(Num::decode(&[1, 2, 3], ty("u16be")).is_err());
        assert!(Num::decode(&[2], ty("bool")).is_err());
        let f = Num::float(1.5).fit(ty("f32be")).unwrap();
        f.encode(&mut out).unwrap();
        assert_eq!(Num::decode(&out[..4], ty("f32be")).unwrap(), f);
    }

    #[test]
    fn test_unify_kinds() {
        let u8 = NumKind::Typed(ty("u8"));
        assert_eq!(unify_kinds(u8, NumKind::Int, BinOp::Add), Ok(u8));
        let u16 = NumKind::Typed(ty("u16"));
        assert!(unify_kinds(u8, u16, BinOp::Add).is_err());
        assert!(unify_kinds(u8, NumKind::Float, BinOp::Add).is_err());
        let b = NumKind::Typed(ty("bool"));
        assert!(unify_kinds(b, b, BinOp::Add).is_err());
        assert_eq!(unify_kinds(u8, u8, BinOp::Lt), Ok(b));
        let f = NumKind::Typed(ty("f64"));
        assert!(unify_kinds(f, f, BinOp::BitAnd).is_err());
    }
}
