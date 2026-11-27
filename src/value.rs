//! Values, the names that hold them, and the expressions that compute
//! them: what a script binds with `$name =`, sends, compares and prints.
//!
//! A value is bytes, or the result of an expect or match that didn't
//! match, which keeps the bytes that came: `nomatch`, `timeout` or `eof`.
//! `config` gives numbers and `none`, and `pattern` binds a pattern.

use crate::pattern::Pattern;
use crate::{Expectb, ExpectbExecutorError};
use std::fmt;
use std::rc::Rc;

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
    /// A number, from config
    Number(f64),
    /// No value, as config gives for a setting with no limit
    NoneValue,
    /// A pattern, bound with `pattern`, shared so that binding it again
    /// copies nothing
    Pattern(Rc<Pattern>),
}

impl Value {
    /// Give up the bytes of a value of a kind that holds them.
    ///
    /// # Returns
    ///
    /// The bytes, or None for a number, none or a pattern.
    pub fn into_bytes(self) -> Option<Vec<u8>> {
        match self {
            Value::Bytes(b)
            | Value::NoMatch(b)
            | Value::Timeout(b)
            | Value::Eof(b) => Some(b),
            _ => None,
        }
    }

    /// Give the bytes that go with a value of any kind but a number, none
    /// or a pattern.
    ///
    /// # Returns
    ///
    /// The bytes, or None for a value that has none.
    pub fn received(&self) -> Option<&[u8]> {
        match self {
            Value::Bytes(b)
            | Value::NoMatch(b)
            | Value::Timeout(b)
            | Value::Eof(b) => Some(b),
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
            Value::Number(_) => "a number",
            Value::NoneValue => "none",
            Value::Pattern(_) => "a pattern",
        }
    }

    /// Compare two values as `==` does: bytes with bytes exactly, numbers
    /// as numbers, and a value of kind nomatch, timeout or eof equals only
    /// the word for its kind, whatever its bytes.
    ///
    /// # Arguments
    ///
    /// * `other` - The other value
    ///
    /// # Returns
    ///
    /// True if they are equal.
    pub fn equals(&self, other: &Value) -> bool {
        match (self, other) {
            (Value::Bytes(a), Value::Bytes(b)) => a == b,
            (Value::NoMatch(_), Value::NoMatch(_))
            | (Value::Timeout(_), Value::Timeout(_))
            | (Value::Eof(_), Value::Eof(_))
            | (Value::NoneValue, Value::NoneValue) => true,
            (Value::Number(a), Value::Number(b)) => a == b,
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
            Value::NoMatch(b) | Value::Timeout(b) | Value::Eof(b) => {
                out.extend_from_slice(self.kind_word().as_bytes());
                out.push(b' ');
                out.extend_from_slice(b);
            }
            other => out.extend_from_slice(other.to_string().as_bytes()),
        }
    }
}

/// Write bytes as a hex string, as `hex [61 62]`, or `hex []` when empty,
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
    write!(f, "hex [")?;
    for (i, byte) in bytes.iter().enumerate() {
        if i > 0 {
            write!(f, " ")?;
        }
        write!(f, "{:02x}", byte)?;
    }
    write!(f, "]")
}

impl fmt::Display for Value {
    /// Write a value as print shows it: bytes in hex, a kind other than
    /// bytes as its word followed by its bytes, numbers in decimal.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Value::Bytes(b) => fmt_hex(f, b),
            Value::NoMatch(b) | Value::Timeout(b) | Value::Eof(b) => {
                write!(f, "{} ", self.kind_word())?;
                fmt_hex(f, b)
            }
            Value::Number(n) if n.fract() == 0.0 && n.abs() < 1e15 => {
                write!(f, "{}", *n as i64)
            }
            Value::Number(n) => write!(f, "{}", n),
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

/// One piece of a value written in a script.
#[derive(Clone, Debug, PartialEq)]
pub enum Piece {
    /// Bytes written in the script, from a hex or text string
    Literal(Vec<u8>),
    /// A name's value
    Name(NameRef),
    /// The word for a kind, `nomatch`, `timeout` or `eof`, for comparing
    Kind(Value),
    /// A number, for comparing with what config gives
    Number(f64),
    /// `none`, for comparing with what config gives
    NoneValue,
}

/// A value written in a script: one or more pieces, joined.
#[derive(Clone, Debug, PartialEq)]
pub struct ValueExpr {
    /// The pieces, in order
    pub pieces: Vec<Piece>,
}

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
        ValueExpr { pieces }
    }

    /// Give the names the value uses, to resolve them.
    ///
    /// # Returns
    ///
    /// The names.
    pub fn names_mut(&mut self) -> impl Iterator<Item = &mut NameRef> {
        self.pieces.iter_mut().flat_map(|piece| match piece {
            Piece::Name(name) => vec![name],
            _ => Vec::new(),
        })
    }

    /// Work out the value. A single piece gives its value, of whatever
    /// kind; several are joined, and must all be bytes.
    ///
    /// # Arguments
    ///
    /// * `expectb` - The running script
    ///
    /// # Returns
    ///
    /// The value.
    ///
    /// # Errors
    ///
    /// Returns an error naming a piece that isn't bytes, when pieces are
    /// joined.
    pub fn eval(
        &self,
        expectb: &Expectb,
    ) -> Result<Value, ExpectbExecutorError> {
        if let [piece] = self.pieces.as_slice() {
            return Ok(piece_value(piece, expectb).clone_value());
        }
        Ok(Value::Bytes(self.eval_bytes(expectb)?))
    }

    /// Compare with another value, as == does, without copying either,
    /// when each is a single piece, as most comparisons are.
    ///
    /// # Arguments
    ///
    /// * `other`   - The other value
    /// * `expectb` - The running script
    ///
    /// # Returns
    ///
    /// Whether they are equal, or None if either has several pieces.
    pub fn single_equals(
        &self,
        other: &ValueExpr,
        expectb: &Expectb,
    ) -> Option<bool> {
        match (self.pieces.as_slice(), other.pieces.as_slice()) {
            ([a], [b]) => {
                Some(piece_value(a, expectb).equals(&piece_value(b, expectb)))
            }
            _ => None,
        }
    }

    /// Compare with another value, as == does, without copying either:
    /// a value of several pieces is bytes, the pieces joined, and must be
    /// all bytes.
    ///
    /// # Arguments
    ///
    /// * `other`   - The other value
    /// * `expectb` - The running script
    ///
    /// # Returns
    ///
    /// Whether they are equal.
    ///
    /// # Errors
    ///
    /// Returns an error naming a piece that isn't bytes, in a value of
    /// several pieces.
    pub(crate) fn equals_expr(
        &self,
        other: &ValueExpr,
        expectb: &Expectb,
    ) -> Result<bool, ExpectbExecutorError> {
        if let Some(equal) = self.single_equals(other, expectb) {
            return Ok(equal);
        }
        let left = self.bytes_view(expectb)?;
        let right = other.bytes_view(expectb)?;
        Ok(left
            && right
            && concat_equal(self.slices(expectb), other.slices(expectb)))
    }

    /// Check that the value can be taken as bytes, as a value of several
    /// pieces must be.
    ///
    /// # Arguments
    ///
    /// * `expectb` - The running script
    ///
    /// # Returns
    ///
    /// True if it is bytes; false for a single piece of another kind.
    ///
    /// # Errors
    ///
    /// Returns an error naming a piece that isn't bytes, in a value of
    /// several pieces.
    fn bytes_view(
        &self,
        expectb: &Expectb,
    ) -> Result<bool, ExpectbExecutorError> {
        if let [piece] = self.pieces.as_slice() {
            return Ok(piece_bytes(piece, expectb).is_some());
        }
        self.check_bytes(expectb)?;
        Ok(true)
    }

    /// Check that every piece is bytes, as joining them needs.
    ///
    /// # Arguments
    ///
    /// * `expectb` - The running script
    ///
    /// # Errors
    ///
    /// Returns an error naming the first piece that isn't bytes.
    pub(crate) fn check_bytes(
        &self,
        expectb: &Expectb,
    ) -> Result<(), ExpectbExecutorError> {
        for piece in &self.pieces {
            if piece_bytes(piece, expectb).is_none() {
                return Err(ExpectbExecutorError::NotBytes(
                    piece_name(piece),
                    piece_value(piece, expectb)
                        .clone_value()
                        .kind_word()
                        .to_string(),
                ));
            }
        }
        Ok(())
    }

    /// Give the bytes of each piece, an empty slice for one that isn't
    /// bytes.
    ///
    /// # Arguments
    ///
    /// * `expectb` - The running script
    ///
    /// # Returns
    ///
    /// The slices, in order.
    pub(crate) fn slices<'a>(
        &'a self,
        expectb: &'a Expectb,
    ) -> impl Iterator<Item = &'a [u8]> + 'a {
        self.pieces
            .iter()
            .map(move |piece| piece_bytes(piece, expectb).unwrap_or(&[]))
    }

    /// Write the value as print shows it, without joining it: a single
    /// piece as its value, several pieces as the hex of their bytes.
    ///
    /// # Arguments
    ///
    /// * `expectb` - The running script
    /// * `out`     - Where to write
    ///
    /// # Errors
    ///
    /// Returns an error if writing fails. The pieces must have been
    /// checked first.
    fn write_shown(
        &self,
        expectb: &Expectb,
        out: &mut dyn std::io::Write,
    ) -> std::io::Result<()> {
        if let [piece] = self.pieces.as_slice() {
            return match piece_value(piece, expectb) {
                PieceValue::Literal(b) => write_hex(out, std::iter::once(b)),
                PieceValue::Borrowed(v) => write!(out, "{}", v),
                PieceValue::Owned(v) => write!(out, "{}", v),
            };
        }
        write_hex(out, self.slices(expectb))
    }

    /// Write the value's bytes as they are, as text() does, without
    /// joining it: a single piece of a kind other than bytes as its word,
    /// a space, then its bytes.
    ///
    /// # Arguments
    ///
    /// * `expectb` - The running script
    /// * `out`     - Where to write
    ///
    /// # Errors
    ///
    /// Returns an error if writing fails. The pieces must have been
    /// checked first.
    fn write_text(
        &self,
        expectb: &Expectb,
        out: &mut dyn std::io::Write,
    ) -> std::io::Result<()> {
        if let [piece] = self.pieces.as_slice() {
            let value = match piece_value(piece, expectb) {
                PieceValue::Literal(b) => return out.write_all(b),
                PieceValue::Borrowed(v) => v,
                PieceValue::Owned(v) => return write!(out, "{}", v),
            };
            return match value {
                Value::Bytes(b) => out.write_all(b),
                Value::NoMatch(b) | Value::Timeout(b) | Value::Eof(b) => {
                    write!(out, "{} ", value.kind_word())?;
                    out.write_all(b)
                }
                other => write!(out, "{}", other),
            };
        }
        for slice in self.slices(expectb) {
            out.write_all(slice)?;
        }
        Ok(())
    }

    /// Say whether the value is a single piece, which comparing doesn't
    /// copy.
    ///
    /// # Returns
    ///
    /// True if it is.
    pub fn is_single(&self) -> bool {
        self.pieces.len() == 1
    }

    /// Give the bytes of a value written wholly in the script, joined.
    ///
    /// # Returns
    ///
    /// The bytes, or None if a piece isn't written in the script.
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

    /// Give the name the value is, if it is just one.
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

    /// Work out the value and store it in a slot, reusing the slot's
    /// buffer, so that nothing is allocated when it has room.
    ///
    /// # Arguments
    ///
    /// * `expectb` - The running script
    /// * `slot`    - The slot
    ///
    /// # Errors
    ///
    /// Returns an error naming a piece that isn't bytes, when pieces are
    /// joined.
    pub(crate) fn store(
        &self,
        expectb: &mut Expectb,
        slot: usize,
    ) -> Result<(), ExpectbExecutorError> {
        let truncated = self.any_truncated(expectb);
        if let [piece] = self.pieces.as_slice() {
            // Bytes written in the script go straight in; a value with no
            // bytes is stored as it is, as copying it allocates nothing
            if let Piece::Literal(bytes) = piece {
                expectb.store_bytes(slot, crate::BytesKind::Bytes, bytes);
                return Ok(());
            }
            let value = piece_value(piece, expectb);
            if value.as_bytes_of_kind().is_none() {
                let value = value.clone_value();
                expectb.set_value(slot, value);
                return Ok(());
            }
            // A name's bytes, which may be the slot's own, go through the
            // scratch buffer, keeping their kind
            let kind = piece_value(piece, expectb)
                .as_bytes_of_kind()
                .map(|(kind, _)| kind)
                .expect("internal error: no bytes");
            expectb.store_joined(slot, |expectb, out| {
                if let Some((_, bytes)) =
                    piece_value(piece, expectb).as_bytes_of_kind()
                {
                    out.extend_from_slice(bytes);
                }
                Ok(())
            })?;
            if kind != crate::BytesKind::Bytes {
                let bytes = expectb.take_value_bytes(slot);
                expectb.set_value(slot, kind.wrap(bytes));
            }
            expectb.set_truncated(slot, truncated);
            return Ok(());
        }
        expectb
            .store_joined(slot, |expectb, out| self.join_into(expectb, out))?;
        expectb.set_truncated(slot, truncated);
        Ok(())
    }

    /// Say whether any name the value uses holds a value that lost its
    /// oldest bytes, so that a value made from it is marked too.
    ///
    /// # Arguments
    ///
    /// * `expectb` - The running script
    ///
    /// # Returns
    ///
    /// True if one does.
    fn any_truncated(&self, expectb: &Expectb) -> bool {
        self.pieces.iter().any(|piece| match piece {
            Piece::Name(name) => expectb.is_truncated(name.slot),
            _ => false,
        })
    }

    /// Join the value's pieces, which must all be bytes, onto a buffer.
    ///
    /// # Arguments
    ///
    /// * `expectb` - The running script
    /// * `out`     - The buffer
    ///
    /// # Errors
    ///
    /// Returns an error naming a piece that isn't bytes.
    pub(crate) fn join_into(
        &self,
        expectb: &Expectb,
        out: &mut Vec<u8>,
    ) -> Result<(), ExpectbExecutorError> {
        {
            for piece in &self.pieces {
                match piece_value(piece, expectb) {
                    PieceValue::Borrowed(Value::Bytes(b)) => {
                        out.extend_from_slice(b)
                    }
                    PieceValue::Owned(Value::Bytes(b)) => {
                        out.extend_from_slice(&b)
                    }
                    PieceValue::Literal(b) => out.extend_from_slice(b),
                    other => {
                        return Err(ExpectbExecutorError::NotBytes(
                            piece_name(piece),
                            other.clone_value().kind_word().to_string(),
                        ))
                    }
                }
            }
            Ok(())
        }
    }

    /// Work out the value as bytes, as send and patterns need.
    ///
    /// # Arguments
    ///
    /// * `expectb` - The running script
    ///
    /// # Returns
    ///
    /// The bytes.
    ///
    /// # Errors
    ///
    /// Returns an error naming a piece that isn't bytes.
    pub fn eval_bytes(
        &self,
        expectb: &Expectb,
    ) -> Result<Vec<u8>, ExpectbExecutorError> {
        let mut bytes = Vec::new();
        for piece in &self.pieces {
            match piece_value(piece, expectb) {
                PieceValue::Borrowed(Value::Bytes(b)) => {
                    bytes.extend_from_slice(b)
                }
                PieceValue::Owned(Value::Bytes(b)) => {
                    bytes.extend_from_slice(&b)
                }
                PieceValue::Literal(b) => bytes.extend_from_slice(b),
                other => {
                    return Err(ExpectbExecutorError::NotBytes(
                        piece_name(piece),
                        other.clone_value().kind_word().to_string(),
                    ))
                }
            }
        }
        Ok(bytes)
    }
}

/// The value of one piece, borrowed where it can be.
enum PieceValue<'a> {
    /// Bytes written in the script
    Literal(&'a [u8]),
    /// A value held by a name
    Borrowed(&'a Value),
    /// A value made for the piece
    Owned(Value),
}

impl PieceValue<'_> {
    /// Compare with another, as Value::equals does, without copying.
    ///
    /// # Arguments
    ///
    /// * `other` - The other
    ///
    /// # Returns
    ///
    /// True if they are equal.
    fn equals(&self, other: &PieceValue) -> bool {
        match (self.as_bytes(), other.as_bytes()) {
            (Some(a), Some(b)) => a == b,
            (None, None) => match (self.as_value(), other.as_value()) {
                (Some(a), Some(b)) => a.equals(b),
                _ => false,
            },
            _ => false,
        }
    }

    /// Give the kind and bytes of a value of a kind that holds bytes.
    ///
    /// # Returns
    ///
    /// The kind and the bytes, or None for a number, none or a pattern.
    fn as_bytes_of_kind(&self) -> Option<(crate::BytesKind, &[u8])> {
        match self {
            PieceValue::Literal(b) => Some((crate::BytesKind::Bytes, b)),
            PieceValue::Borrowed(v) => {
                Some((crate::BytesKind::of(v)?, v.received()?))
            }
            PieceValue::Owned(v) => {
                Some((crate::BytesKind::of(v)?, v.received()?))
            }
        }
    }

    /// Give the bytes, if the value is bytes.
    ///
    /// # Returns
    ///
    /// The bytes, or None.
    fn as_bytes(&self) -> Option<&[u8]> {
        match self {
            PieceValue::Literal(b) => Some(b),
            PieceValue::Borrowed(Value::Bytes(b)) => Some(b),
            PieceValue::Owned(Value::Bytes(b)) => Some(b),
            _ => None,
        }
    }

    /// Give the value, for one that isn't written in the script.
    ///
    /// # Returns
    ///
    /// The value, or None for one written in the script, which is bytes.
    fn as_value(&self) -> Option<&Value> {
        match self {
            PieceValue::Literal(_) => None,
            PieceValue::Borrowed(v) => Some(v),
            PieceValue::Owned(v) => Some(v),
        }
    }

    /// Give the value, copied.
    ///
    /// # Returns
    ///
    /// The value.
    fn clone_value(&self) -> Value {
        match self {
            PieceValue::Literal(b) => Value::Bytes(b.to_vec()),
            PieceValue::Borrowed(v) => (*v).clone(),
            PieceValue::Owned(v) => v.clone(),
        }
    }
}

/// Compare two sequences of slices as if each were joined.
///
/// # Arguments
///
/// * `a` - The first
/// * `b` - The second
///
/// # Returns
///
/// True if their bytes are the same.
fn concat_equal<'a>(
    mut a: impl Iterator<Item = &'a [u8]>,
    mut b: impl Iterator<Item = &'a [u8]>,
) -> bool {
    let (mut x, mut y): (&[u8], &[u8]) = (&[], &[]);
    loop {
        while x.is_empty() {
            match a.next() {
                Some(next) => x = next,
                None => break,
            }
        }
        while y.is_empty() {
            match b.next() {
                Some(next) => y = next,
                None => break,
            }
        }
        match (x.is_empty(), y.is_empty()) {
            (true, true) => return true,
            (true, false) | (false, true) => return false,
            (false, false) => {}
        }
        let n = x.len().min(y.len());
        if x[..n] != y[..n] {
            return false;
        }
        x = &x[n..];
        y = &y[n..];
    }
}

/// Write slices of bytes as one hex string, as `hex [61 62]`.
///
/// # Arguments
///
/// * `out`    - Where to write
/// * `slices` - The bytes
///
/// # Errors
///
/// Returns an error if writing fails.
fn write_hex<'a>(
    out: &mut dyn std::io::Write,
    slices: impl Iterator<Item = &'a [u8]>,
) -> std::io::Result<()> {
    out.write_all(b"hex [")?;
    let mut first = true;
    for byte in slices.flatten() {
        match first {
            true => write!(out, "{:02x}", byte)?,
            false => write!(out, " {:02x}", byte)?,
        }
        first = false;
    }
    out.write_all(b"]")
}

/// Give a piece's bytes, if it is bytes.
///
/// # Arguments
///
/// * `piece`   - The piece
/// * `expectb` - The running script
///
/// # Returns
///
/// The bytes, or None for a piece of another kind.
fn piece_bytes<'a>(piece: &'a Piece, expectb: &'a Expectb) -> Option<&'a [u8]> {
    match piece {
        Piece::Literal(b) => Some(b),
        Piece::Name(name) => match name.get(expectb) {
            Value::Bytes(b) => Some(b),
            _ => None,
        },
        _ => None,
    }
}

/// Give a piece's value.
///
/// # Arguments
///
/// * `piece`   - The piece
/// * `expectb` - The running script
///
/// # Returns
///
/// The value.
fn piece_value<'a>(piece: &'a Piece, expectb: &'a Expectb) -> PieceValue<'a> {
    match piece {
        Piece::Literal(b) => PieceValue::Literal(b),
        Piece::Name(name) => PieceValue::Borrowed(name.get(expectb)),
        Piece::Kind(kind) => PieceValue::Borrowed(kind),
        Piece::Number(n) => PieceValue::Owned(Value::Number(*n)),
        Piece::NoneValue => PieceValue::Owned(Value::NoneValue),
    }
}

/// Describe a piece for an error message.
///
/// # Arguments
///
/// * `piece` - The piece
///
/// # Returns
///
/// The description, such as "$x".
fn piece_name(piece: &Piece) -> String {
    match piece {
        other => format!("{}", PieceDisplay(other)),
    }
}

/// A piece, written as in a script.
struct PieceDisplay<'a>(&'a Piece);

impl fmt::Display for PieceDisplay<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            Piece::Literal(b) => fmt_hex(f, b),
            Piece::Name(name) => write!(f, "{}", name),
            Piece::Kind(kind) => write!(f, "{}", kind.kind_word()),
            Piece::Number(n) => write!(f, "{}", Value::Number(*n)),
            Piece::NoneValue => write!(f, "none"),
        }
    }
}

impl fmt::Display for ValueExpr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, piece) in self.pieces.iter().enumerate() {
            if i > 0 {
                write!(f, " ")?;
            }
            write!(f, "{}", PieceDisplay(piece))?;
        }
        Ok(())
    }
}

/// One piece of what a print statement, or an ask's prompt, prints.
#[derive(Clone, Debug, PartialEq)]
pub enum PrintPiece {
    /// Text written in the script
    Text(String),
    /// A value, printed in hex as print shows values
    Value(ValueExpr),
    /// `text(value)`: a value's bytes, printed as they are
    AsText(ValueExpr),
}

/// The pieces of a print statement, or of an ask's prompt.
#[derive(Clone, Debug, PartialEq)]
pub struct PrintExpr {
    /// The pieces, in order
    pub pieces: Vec<PrintPiece>,
}

impl PrintExpr {
    /// Make a print expression.
    ///
    /// # Arguments
    ///
    /// * `pieces` - The pieces
    ///
    /// # Returns
    ///
    /// The expression.
    pub fn new(pieces: Vec<PrintPiece>) -> PrintExpr {
        PrintExpr { pieces }
    }

    /// Give the names it uses, to resolve them.
    ///
    /// # Returns
    ///
    /// The names.
    pub fn names_mut(&mut self) -> Vec<&mut NameRef> {
        let mut names = Vec::new();
        for piece in &mut self.pieces {
            match piece {
                PrintPiece::Text(_) => {}
                PrintPiece::Value(v) | PrintPiece::AsText(v) => {
                    names.extend(v.names_mut())
                }
            }
        }
        names
    }

    /// Check that every value printed can be worked out, so that nothing
    /// is printed if one can't.
    ///
    /// # Arguments
    ///
    /// * `expectb` - The running script
    ///
    /// # Errors
    ///
    /// Returns an error naming a piece that isn't bytes, in a value of
    /// several pieces.
    pub(crate) fn check(
        &self,
        expectb: &Expectb,
    ) -> Result<(), ExpectbExecutorError> {
        for piece in &self.pieces {
            if let PrintPiece::Value(v) | PrintPiece::AsText(v) = piece {
                if !v.is_single() {
                    v.check_bytes(expectb)?;
                }
            }
        }
        Ok(())
    }

    /// Write what is printed, a piece at a time, so that nothing is
    /// joined or copied.
    ///
    /// # Arguments
    ///
    /// * `expectb` - The running script
    /// * `out`     - Where to write
    ///
    /// # Errors
    ///
    /// Returns an error if writing fails. check() must have been called
    /// first.
    pub(crate) fn write_to(
        &self,
        expectb: &Expectb,
        out: &mut dyn std::io::Write,
    ) -> std::io::Result<()> {
        for piece in &self.pieces {
            match piece {
                PrintPiece::Text(text) => out.write_all(text.as_bytes())?,
                PrintPiece::Value(v) => v.write_shown(expectb, out)?,
                PrintPiece::AsText(v) => v.write_text(expectb, out)?,
            }
        }
        Ok(())
    }

    /// Work out the bytes to print.
    ///
    /// # Arguments
    ///
    /// * `expectb` - The running script
    ///
    /// # Returns
    ///
    /// The bytes.
    ///
    /// # Errors
    ///
    /// Returns an error if a value's pieces can't be joined.
    pub fn eval(
        &self,
        expectb: &Expectb,
    ) -> Result<Vec<u8>, ExpectbExecutorError> {
        let mut out = Vec::new();
        for piece in &self.pieces {
            match piece {
                PrintPiece::Text(text) => {
                    out.extend_from_slice(text.as_bytes())
                }
                PrintPiece::Value(v) => out
                    .extend_from_slice(v.eval(expectb)?.to_string().as_bytes()),
                PrintPiece::AsText(v) => v.eval(expectb)?.write_text(&mut out),
            }
        }
        Ok(out)
    }
}

/// Quote text the way it is written in a print string: with escapes for
/// the characters that need them, `{` and `}` doubled and `%` as `\%`.
///
/// # Arguments
///
/// * `string` - The text
///
/// # Returns
///
/// The quoted text.
pub fn quote_text(string: &str) -> String {
    let mut quoted = String::from("\"");
    for c in string.chars() {
        match c {
            '\r' => quoted.push_str("\\r"),
            '\n' => quoted.push_str("\\n"),
            '\\' => quoted.push_str("\\\\"),
            '{' => quoted.push_str("{{"),
            '}' => quoted.push_str("}}"),
            '%' => quoted.push_str("\\%"),
            c => quoted.push(c),
        }
    }
    quoted.push('"');
    quoted
}

impl fmt::Display for PrintExpr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, piece) in self.pieces.iter().enumerate() {
            if i > 0 {
                write!(f, " ")?;
            }
            match piece {
                PrintPiece::Text(text) => write!(f, "{}", quote_text(text))?,
                PrintPiece::Value(v) => write!(f, "{}", v)?,
                PrintPiece::AsText(v) => write!(f, "text({})", v)?,
            }
        }
        Ok(())
    }
}
