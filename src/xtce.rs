//! What a script's XTCE comes from: a program that runs scripts naming
//! XTCE parameters and containers, written `${/SC/Tlm/Temp}`, gives
//! libexpectb an [`Xtce`], which reads the XTCE document, resolves the
//! names, holds each parameter's current value, and packs and unpacks
//! containers. [`Codec`], from an [`XtceDoc`], implements it with
//! tcs-xtce's run-time codec; a program may implement it with another.
//!
//! A script is compiled with the Xtce borrowed, to look its names up,
//! and run with it owned, to use them.

use crate::expr::{Num, NumType};

mod codec;
pub use codec::{Codec, XtceDoc};

/// A handle for a parameter, or a container, that an [`Xtce`] gives when
/// a name is looked up, and takes back to use it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct XtceId(pub usize);

/// The type of a parameter's value, as a script holds it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum XtceType {
    /// A number of a built-in type, with the size and byte order of its
    /// encoding
    Num(NumType),
    /// Bytes, of at most this many
    Bytes(usize),
    /// An array of numbers of one type, of this many elements, which are
    /// named by the array's path and an index, as `Arr[2]`
    Array(NumType, usize),
    /// An aggregate, by a handle members() takes: its members are named
    /// by the aggregate's path and theirs, as `Att.x`
    Aggregate(XtceId),
}

/// A parameter's value, as a script gives or reads it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum XtceValue<'a> {
    /// A number, of the parameter's type
    Num(Num),
    /// Bytes
    Bytes(&'a [u8]),
}

/// How much of a container some bytes are, as measure() says.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Measure {
    /// Too few bytes to tell: at least this many more are needed
    Need(usize),
    /// The packet is this many bytes long, all of them counted
    Length(usize),
    /// The bytes can't start this container
    Not,
}

/// The most bytes of text an XtceError holds
pub const XTCE_ERROR_MAX: usize = 120;

// An XtceError counts its text in a u8.
const _: () = assert!(XTCE_ERROR_MAX <= u8::MAX as usize);

/// Why XTCE refused something as a script runs: a value that isn't one of
/// a type, or bytes that aren't a container, such as a packet whose CRC
/// is wrong. Its text, which names the field when there is one, is held
/// in place, so making one allocates nothing, and a failure that is a
/// normal outcome, as a packet that is `nomatch`, runs under
/// --mem-alloc=parsing-only; text longer than XTCE_ERROR_MAX bytes is cut
/// short.
#[derive(Clone, Copy)]
pub struct XtceError {
    /// The text's bytes, of which the first `len` are used
    text: [u8; XTCE_ERROR_MAX],
    /// How many bytes of `text` are used: a u8, which XTCE_ERROR_MAX fits
    /// in, so that the error stays small enough to return by value
    len: u8,
    /// What kind of failure it is
    kind: XtceErrorKind,
}

/// What kind of failure an XtceError is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum XtceErrorKind {
    /// The bytes or value weren't what was asked for
    Refused,
    /// The bytes or value use something expectb's XTCE can't handle,
    /// such as a custom algorithm: an error, not a `nomatch`
    Unsupported,
    /// The bytes are what was asked for, but hold no value of the field,
    /// as an element of an array past the count a packet gives
    Absent,
}

impl XtceError {
    /// Make an error whose text is what something displays as.
    ///
    /// # Arguments
    ///
    /// * `what` - What it displays
    ///
    /// # Returns
    ///
    /// The error.
    pub fn new(what: impl std::fmt::Display) -> XtceError {
        use std::fmt::Write;
        let mut error = XtceError {
            text: [0; XTCE_ERROR_MAX],
            len: 0,
            kind: XtceErrorKind::Refused,
        };
        // A full buffer stops writing, which isn't an error here
        let _ = write!(error, "{}", what);
        error
    }

    /// Make an error saying that something expectb's XTCE can't handle
    /// was met, such as a custom algorithm, so that what was checked
    /// can't be said to be, or not to be, what was asked for.
    ///
    /// # Arguments
    ///
    /// * `what` - What it displays
    ///
    /// # Returns
    ///
    /// The error.
    pub fn unsupported(what: impl std::fmt::Display) -> XtceError {
        XtceError {
            kind: XtceErrorKind::Unsupported,
            ..XtceError::new(what)
        }
    }

    /// Make an error saying that bytes are what was asked for, but hold
    /// no value of a field, as an element of an array past the count a
    /// packet gives.
    ///
    /// # Arguments
    ///
    /// * `what` - What it displays
    ///
    /// # Returns
    ///
    /// The error.
    pub fn absent(what: impl std::fmt::Display) -> XtceError {
        XtceError {
            kind: XtceErrorKind::Absent,
            ..XtceError::new(what)
        }
    }

    /// Say whether the error is that the bytes hold no value of a field
    /// that they could hold, rather than that they aren't what was asked
    /// for.
    ///
    /// # Returns
    ///
    /// True if it is.
    pub fn is_absent(&self) -> bool {
        self.kind == XtceErrorKind::Absent
    }

    /// Say whether the error is that something expectb's XTCE can't
    /// handle was met, rather than that bytes or a value weren't what was
    /// asked for.
    ///
    /// # Returns
    ///
    /// True if it is.
    pub fn is_unsupported(&self) -> bool {
        self.kind == XtceErrorKind::Unsupported
    }

    /// Give the error's text.
    ///
    /// # Returns
    ///
    /// The text.
    pub fn as_str(&self) -> &str {
        // Only whole characters are ever written
        std::str::from_utf8(&self.text[..usize::from(self.len)]).unwrap_or("")
    }
}

impl std::fmt::Write for XtceError {
    /// Add text, as much of it as fits, cut at a character's start.
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        let used = usize::from(self.len);
        let room = XTCE_ERROR_MAX - used;
        let mut n = s.len().min(room);
        while !s.is_char_boundary(n) {
            n -= 1;
        }
        self.text[used..used + n].copy_from_slice(&s.as_bytes()[..n]);
        // No more than XTCE_ERROR_MAX, which fits in a u8
        self.len = (used + n) as u8;
        match n == s.len() {
            true => Ok(()),
            false => Err(std::fmt::Error),
        }
    }
}

impl std::fmt::Display for XtceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl std::fmt::Debug for XtceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "XtceError({:?})", self.as_str())
    }
}

impl PartialEq for XtceError {
    fn eq(&self, other: &XtceError) -> bool {
        self.as_str() == other.as_str()
    }
}

impl From<&str> for XtceError {
    fn from(text: &str) -> XtceError {
        XtceError::new(text)
    }
}

impl From<String> for XtceError {
    /// Take a message that was already made, as one from a function that
    /// isn't on a path a run takes, such as a lookup.
    fn from(text: String) -> XtceError {
        XtceError::new(text)
    }
}

/// What a script's XTCE comes from: names, current values, and packing
/// and unpacking. A name is an absolute XTCE path, such as
/// `/SC/Tlm/Temp`, or one relative to a SpaceSystem, the base, such as
/// `Temp`, resolved by XTCE's own rules; with no base, a relative path is
/// relative to the top. It is Send, so that a run, which holds one, can
/// be moved to another thread.
pub trait Xtce: Send {
    /// Look a SpaceSystem up, as `space_system ${...} { ... }` names one.
    ///
    /// # Arguments
    ///
    /// * `base` - The SpaceSystem a relative path is taken from, or None
    ///            for the top
    /// * `path` - Its path
    ///
    /// # Returns
    ///
    /// Its handle.
    ///
    /// # Errors
    ///
    /// Returns a message if there is no such SpaceSystem.
    fn space_system(
        &self,
        base: Option<XtceId>,
        path: &str,
    ) -> Result<XtceId, String>;

    /// Look a parameter up.
    ///
    /// # Arguments
    ///
    /// * `base` - The SpaceSystem a relative path is taken from, or None
    ///            for the top
    /// * `path` - Its path
    ///
    /// # Returns
    ///
    /// Its handle and the type of its value.
    ///
    /// # Errors
    ///
    /// Returns a message if there is no such parameter, or its type is
    /// one a script can't hold.
    fn parameter(
        &self,
        base: Option<XtceId>,
        path: &str,
    ) -> Result<(XtceId, XtceType), String>;

    /// Look a container up.
    ///
    /// # Arguments
    ///
    /// * `base` - The SpaceSystem a relative path is taken from, or None
    ///            for the top
    /// * `path` - Its path
    ///
    /// # Returns
    ///
    /// Its handle, and the most bytes it packs into, if that is known.
    ///
    /// # Errors
    ///
    /// Returns a message if there is no such container.
    fn container(
        &self,
        base: Option<XtceId>,
        path: &str,
    ) -> Result<(XtceId, Option<usize>), String>;

    /// Look up one of a container's entries, by the name its entry list,
    /// or one of the containers it restricts, gives it.
    ///
    /// # Arguments
    ///
    /// * `container` - The container's handle
    /// * `name`      - The entry's name
    ///
    /// # Returns
    ///
    /// The handle of the parameter it is, and the type of its value.
    ///
    /// # Errors
    ///
    /// Returns a message if the container has no such entry.
    fn entry(
        &self,
        container: XtceId,
        name: &str,
    ) -> Result<(XtceId, XtceType), String>;

    /// Give a parameter's current value.
    ///
    /// # Arguments
    ///
    /// * `parameter` - Its handle
    ///
    /// # Returns
    ///
    /// The value, or None if it has none yet.
    fn get(&self, parameter: XtceId) -> Option<XtceValue<'_>>;

    /// Set a parameter's current value.
    ///
    /// # Arguments
    ///
    /// * `parameter` - Its handle
    /// * `value`     - The value
    ///
    /// # Errors
    ///
    /// Returns a message if the value doesn't fit the parameter.
    fn set(
        &mut self,
        parameter: XtceId,
        value: XtceValue<'_>,
    ) -> Result<(), XtceError>;

    /// Say whether a whole array's count may vary, so that it may be given
    /// fewer elements than it may hold, as an array in a container laid
    /// out by its data may.
    ///
    /// # Arguments
    ///
    /// * `array` - The array's handle
    ///
    /// # Returns
    ///
    /// True if it may; by default, no array's may.
    fn count_varies(&self, array: XtceId) -> bool {
        let _ = array;
        false
    }

    /// Leave a parameter with no current value, as an element of an array
    /// past the end of one given it, whose count then ends there.
    ///
    /// # Arguments
    ///
    /// * `parameter` - Its handle
    ///
    /// # Errors
    ///
    /// Returns a message if it can't be left with none; by default, none
    /// can.
    fn clear(&mut self, parameter: XtceId) -> Result<(), XtceError> {
        let _ = parameter;
        Err("it can't be left with no value".into())
    }

    /// Pack a container from its parameters' current values, the codec
    /// filling in what the XTCE fixes, such as restriction criteria.
    ///
    /// # Arguments
    ///
    /// * `container` - Its handle
    /// * `out`       - Where the bytes go, cleared first
    ///
    /// # Errors
    ///
    /// Returns a message if a value is missing or doesn't fit.
    fn pack(
        &mut self,
        container: XtceId,
        out: &mut Vec<u8>,
    ) -> Result<(), XtceError>;

    /// Unpack bytes as a container, or as one of those that restrict it,
    /// setting the current value of every parameter it holds if they
    /// decode, and of none if they don't.
    ///
    /// # Arguments
    ///
    /// * `container` - Its handle
    /// * `bytes`     - The bytes, which must be exactly one container
    ///
    /// # Errors
    ///
    /// Returns a message saying why they don't decode.
    fn unpack(
        &mut self,
        container: XtceId,
        bytes: &[u8],
    ) -> Result<(), XtceError>;

    /// Give the bytes a container's packets have, for matching it in a
    /// pattern: for each byte, its value and the bits of it the XTCE
    /// fixes, such as those of the values its restriction criteria give;
    /// a byte the XTCE leaves free has a mask of 0.
    ///
    /// # Arguments
    ///
    /// * `container` - Its handle
    ///
    /// # Returns
    ///
    /// Each byte's value and mask.
    ///
    /// # Errors
    ///
    /// Returns a message for a container whose size isn't fixed.
    fn pattern(&self, container: XtceId) -> Result<Vec<(u8, u8)>, String>;

    /// Give the bytes that start a container whose size varies, as
    /// pattern() gives a fixed-size one's: its fixed prefix, the bytes
    /// before the first whose size or place depends on a value, each with
    /// the bits the XTCE fixes in it. A match of the prefix is then
    /// measured, with measure(), to find how long the packet is.
    ///
    /// # Arguments
    ///
    /// * `container` - Its handle
    ///
    /// # Returns
    ///
    /// Each byte's value and its mask; empty if not even the first byte's
    /// place is fixed.
    ///
    /// # Errors
    ///
    /// Returns a message if it can't be found, as for an XTCE that can
    /// match only containers of fixed size, which is the default.
    fn prefix(&self, container: XtceId) -> Result<Vec<(u8, u8)>, String> {
        let _ = container;
        Err("its size isn't fixed".to_string())
    }

    /// Say how much of a container some bytes are, as a packet's first
    /// bytes arrive: whether more are needed, how long the packet is, or
    /// that the bytes can't start one. It allocates nothing.
    ///
    /// # Arguments
    ///
    /// * `container` - Its handle
    /// * `bytes`     - The packet's first bytes
    ///
    /// # Returns
    ///
    /// The measure; Not, by default, for an XTCE that matches only
    /// containers of fixed size.
    fn measure(&mut self, container: XtceId, bytes: &[u8]) -> Measure {
        let _ = (container, bytes);
        Measure::Not
    }

    /// Look a parameter type up by its own path, for a script's own name
    /// declared with it, as `$t: /SC/Tlm/TempType = 21.5;` is.
    ///
    /// # Arguments
    ///
    /// * `base` - The SpaceSystem a relative path is taken from, or None
    ///            for the top
    /// * `path` - Its path
    ///
    /// # Returns
    ///
    /// Its handle, which check_value() takes, and the type a script holds
    /// a value of it as.
    ///
    /// # Errors
    ///
    /// Returns a message if there is no such type, or it is one a script
    /// can't hold, such as a calibrated one; by default, that parameter
    /// types aren't supported.
    fn parameter_type(
        &self,
        base: Option<XtceId>,
        path: &str,
    ) -> Result<(XtceId, XtceType), String> {
        let _ = base;
        Err(format!("{}: this XTCE has no parameter types", path))
    }

    /// Check that a value is one of a parameter type, as setting a
    /// parameter of the type checks it: within its valid range, one of an
    /// enumeration's values, or no longer than a string or binary value
    /// of it may be. It allocates nothing.
    ///
    /// # Arguments
    ///
    /// * `ty`    - The handle parameter_type() gave
    /// * `count` - How many values: 1, or an array type's elements
    /// * `value` - Gives each value by its place, from 0
    ///
    /// # Errors
    ///
    /// Returns a message if a value isn't one of the type; by default,
    /// every value is.
    fn check_value<'v>(
        &self,
        ty: XtceId,
        count: usize,
        value: &mut dyn FnMut(usize) -> XtceValue<'v>,
    ) -> Result<(), XtceError> {
        let _ = (ty, count, value);
        Ok(())
    }

    /// Say how many bytes a value of a parameter or type is sent as, when
    /// sent alone it is sent as the XTCE encodes it rather than as the
    /// built-in type a script holds it as: a calibrated value, whose
    /// physical value is sent through its calibrator's inverse. Called
    /// when a script is parsed, so it may make the room encoding needs.
    ///
    /// # Arguments
    ///
    /// * `id` - The handle of a parameter, a field, or a parameter type
    ///
    /// # Returns
    ///
    /// The most bytes, or None if it is sent as its built-in type; by
    /// default, everything is.
    fn encoded_size(&self, id: XtceId) -> Option<usize> {
        let _ = id;
        None
    }

    /// Encode a value of a parameter or type that encoded_size() said is
    /// sent as the XTCE encodes it.
    ///
    /// # Arguments
    ///
    /// * `id`    - The handle given to encoded_size()
    /// * `value` - The value, as a script holds it
    /// * `out`   - Where the bytes go, at least encoded_size() long
    ///
    /// # Returns
    ///
    /// How many bytes it is.
    ///
    /// # Errors
    ///
    /// Returns a message if the value can't be encoded, as when its
    /// calibrator has no inverse; by default, none can be.
    fn encode(
        &self,
        id: XtceId,
        value: XtceValue<'_>,
        out: &mut [u8],
    ) -> Result<usize, XtceError> {
        let _ = (id, value, out);
        Err("it isn't sent as encoded".into())
    }

    /// Give an aggregate's members, in order.
    ///
    /// # Arguments
    ///
    /// * `aggregate` - The handle an XtceType::Aggregate holds
    ///
    /// # Returns
    ///
    /// Each member's name and type.
    ///
    /// # Errors
    ///
    /// Returns a message if the handle isn't an aggregate's.
    fn members(
        &self,
        aggregate: XtceId,
    ) -> Result<Vec<(String, XtceType)>, String>;

    /// Give a container's name and its entries' names, in the order they
    /// are packed, including those of the containers it restricts, for
    /// printing a value of its type.
    ///
    /// # Arguments
    ///
    /// * `container` - Its handle
    ///
    /// # Returns
    ///
    /// Its name and its entries' names.
    ///
    /// # Errors
    ///
    /// Returns a message if they can't be given.
    fn entries(
        &self,
        container: XtceId,
    ) -> Result<(String, Vec<String>), String>;

    /// Check that bytes are a container, or one of those that restrict
    /// it, without setting any parameter's current value, as a script
    /// variable of the container's type is checked when it is given a
    /// value.
    ///
    /// # Arguments
    ///
    /// * `container` - Its handle
    /// * `bytes`     - The bytes, which must be exactly one container
    ///
    /// # Errors
    ///
    /// Returns a message saying why they aren't one.
    fn check(
        &mut self,
        container: XtceId,
        bytes: &[u8],
    ) -> Result<(), XtceError>;

    /// Decode one entry of bytes that are a container, without setting any
    /// parameter's current value, as `$v.Field` reads a field of a script
    /// variable of the container's type.
    ///
    /// # Arguments
    ///
    /// * `container` - The container's handle
    /// * `bytes`     - The bytes, which must be exactly one container
    /// * `entry`     - The entry's handle, as entry() gave it
    ///
    /// # Returns
    ///
    /// The entry's value.
    ///
    /// # Errors
    ///
    /// Returns a message if the bytes aren't the container, or the entry
    /// has no value in them.
    fn field(
        &mut self,
        container: XtceId,
        bytes: &[u8],
        entry: XtceId,
    ) -> Result<XtceValue<'_>, XtceError>;
}

/// A use of an XTCE name in a script, resolved to its handle when the
/// script is parsed.
#[derive(Clone, Debug, PartialEq)]
pub struct XtceRef {
    /// The path, as the script writes it, between `${` and `}`
    pub path: String,
    /// The line it is on
    pub line: usize,
    /// Its handle, once resolved
    pub id: XtceId,
    /// The type of a parameter's value, once resolved; None for a
    /// container
    pub ty: Option<XtceType>,
    /// The handles of an array's elements, once resolved, first to last;
    /// empty for anything else
    pub elements: Vec<XtceId>,
    /// True, once resolved, for a container whose size varies, whose
    /// pattern is then its prefix, the rest of a packet being measured
    pub varies: bool,
    /// The most bytes a packet of a container can have, once resolved,
    /// if the XTCE gives a most
    pub most: Option<usize>,
}

impl XtceRef {
    /// Make a use of an XTCE name, not yet resolved.
    ///
    /// # Arguments
    ///
    /// * `path` - The path
    /// * `line` - The line it is on
    ///
    /// # Returns
    ///
    /// The use.
    pub fn new(path: &str, line: usize) -> XtceRef {
        XtceRef {
            path: path.to_string(),
            line,
            id: XtceId(usize::MAX),
            ty: None,
            elements: Vec::new(),
            varies: false,
            most: None,
        }
    }
}

impl std::fmt::Display for XtceRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "${{{}}}", self.path)
    }
}
