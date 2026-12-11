//! The functions a script calls with `call`, in a table the program
//! running the script gives: the built-in functions, the CRC presets, and
//! any a program adds. A script's own CRC declarations are added to it
//! where they are declared.
//!
//! A function is a closure, so it can keep state of its own. A name in the
//! table can't be replaced, whether built in or added.

use crate::value::Value;
use std::collections::HashMap;
use std::fmt;

/// What a function's argument may be.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ArgKind {
    /// A value: hex and text strings and names, joined
    Value,
    /// A word, such as `be` or `le`
    Word,
}

/// The most arguments a function may take, so that a call's arguments fit
/// in room on the stack and calling allocates nothing
pub const MAX_ARGS: usize = 16;

/// An argument given to a function, borrowed from the running script, so
/// that calling copies nothing.
#[derive(Clone, Copy, Debug)]
pub enum Arg<'a> {
    /// A value
    Value(&'a Value),
    /// A word
    Word(&'a str),
}

impl<'a> Arg<'a> {
    /// Give the bytes of a value argument, of any kind but a number, none
    /// or a pattern.
    ///
    /// # Returns
    ///
    /// The bytes, or an empty slice for a word or a value without bytes.
    pub fn bytes(&self) -> &'a [u8] {
        match self {
            Arg::Value(v) => v.received().unwrap_or(&[]),
            Arg::Word(_) => &[],
        }
    }

    /// Give the value of a value argument.
    ///
    /// # Returns
    ///
    /// The value, or None for a word.
    pub fn value(&self) -> Option<&'a Value> {
        match self {
            Arg::Value(v) => Some(v),
            Arg::Word(_) => None,
        }
    }

    /// Give a word argument.
    ///
    /// # Returns
    ///
    /// The word, or None for a value.
    pub fn word(&self) -> Option<&'a str> {
        match self {
            Arg::Word(w) => Some(w),
            Arg::Value(_) => None,
        }
    }
}

/// What a function is given of the running script.
pub struct Context {
    /// The line of the call
    pub line: usize,
}

/// The type of a function's body: given the context and the arguments,
/// it writes its result into `out`, which is empty, or gives an error
/// message. It is Send, so that the table can go with a run to another
/// thread.
pub type FunctionBody =
    Box<dyn FnMut(&Context, &[Arg], &mut Vec<u8>) -> Result<(), String> + Send>;

/// The type of the body of a function that gives true or false: given the
/// context and the arguments, it gives its result, or an error message. It
/// is Send, as a [`FunctionBody`] is.
pub type BoolBody =
    Box<dyn FnMut(&Context, &[Arg]) -> Result<bool, String> + Send>;

/// What kind of value a function gives.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Gives {
    /// Bytes, which its body writes
    Bytes,
    /// True or false, as a condition can test, which its body writes as
    /// one byte, 1 or 0
    Bool,
}

/// A function in the table.
pub struct Function {
    /// The kinds of its arguments, in order
    pub args: Vec<ArgKind>,
    /// The fewest arguments it takes; those after it are optional
    pub min_args: usize,
    /// The longest result it gives, in bytes, or None if that can't be
    /// known before it runs
    pub max_len: Option<usize>,
    /// What kind of value it gives
    pub gives: Gives,
    /// The function
    pub body: FunctionBody,
}

impl fmt::Debug for Function {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Function({:?})", self.args)
    }
}

/// Why a function couldn't be added to the table.
#[derive(Debug, PartialEq)]
pub struct AddError(pub String);

impl fmt::Display for AddError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl std::error::Error for AddError {}

/// The words that are keywords, which no function may be called.
const KEYWORDS: &[&str] = &[
    "expect_tty",
    "expect_tty_secret",
    "break",
    "call",
    "config",
    "crc",
    "else",
    "env",
    "eof",
    "eprint",
    "eprintln",
    "exit",
    "continue",
    "expect",
    "expect_after",
    "expect_before",
    "failure",
    "false",
    "if",
    "loop",
    "match",
    "nomatch",
    "none",
    "otherwise",
    "pattern",
    "print",
    "println",
    "send",
    "sleep",
    "success",
    "text",
    "timeout",
    "true",
    "try",
    "unbounded",
    "within",
    "max",
    "control",
    "memory",
    "io",
    "peek",
];

/// The table of functions a script may call.
#[derive(Debug, Default)]
pub struct Functions {
    /// The functions, by name
    table: HashMap<String, Function>,
}

impl Functions {
    /// Make an empty table, with no functions at all.
    ///
    /// # Returns
    ///
    /// The table.
    pub fn new() -> Functions {
        Functions::default()
    }

    /// Make a table of the built-in functions: `received`, `timestamp`
    /// and the CRC presets.
    ///
    /// # Returns
    ///
    /// The table.
    pub fn builtin() -> Functions {
        let mut functions = Functions::new();
        functions
            .add(
                "received",
                vec![ArgKind::Value],
                1,
                None,
                Box::new(|_, args, out| {
                    if let Some(arg) = args.first() {
                        out.extend_from_slice(arg.bytes());
                    }
                    Ok(())
                }),
            )
            .expect("internal error: received");
        // truncated(name) is worked out from the name, which a function in
        // the table can't see, so the call does it; this entry gives its
        // arguments, and a number has no bytes
        functions
            .add(
                "truncated",
                vec![ArgKind::Value],
                1,
                Some(0),
                Box::new(|_, _, _| {
                    Err("truncated takes the name whose value it asks about"
                        .to_string())
                }),
            )
            .expect("internal error: truncated");
        functions
            .add(
                "timestamp",
                vec![ArgKind::Value],
                0,
                Some(256),
                Box::new(|_, args, out| {
                    timestamp(args.first().map(Arg::bytes), out)
                }),
            )
            .expect("internal error: timestamp");
        for algorithm in tcscrc::CATALOGUE {
            let params = CrcParams::of(algorithm);
            functions
                .add(
                    &preset_name(algorithm.name),
                    vec![ArgKind::Value, ArgKind::Word],
                    2,
                    Some(params.bytes()),
                    crc_body(params),
                )
                .expect("internal error: a CRC preset");
        }
        functions
    }

    /// Add a function. Its name may not be a keyword, nor be in the table
    /// already, so a function can never be replaced.
    ///
    /// # Arguments
    ///
    /// * `name`     - The name scripts call it by
    /// * `args`     - The kinds of its arguments, in order
    /// * `min_args` - The fewest arguments it takes
    /// * `max_len`  - The longest result it gives, if known
    /// * `body`     - The function
    ///
    /// # Errors
    ///
    /// Returns an error if the name is taken, isn't a valid name, if it
    /// takes more than MAX_ARGS arguments, or if `min_args` is more than
    /// the number of arguments.
    pub fn add(
        &mut self,
        name: &str,
        args: Vec<ArgKind>,
        min_args: usize,
        max_len: Option<usize>,
        body: FunctionBody,
    ) -> Result<(), AddError> {
        self.insert(name, args, min_args, max_len, Gives::Bytes, body)
    }

    /// Add a function that gives true or false, as a condition can test,
    /// as `if call ready() { ... }`. Its name may not be a keyword, nor be
    /// in the table already.
    ///
    /// # Arguments
    ///
    /// * `name`     - The name scripts call it by
    /// * `args`     - The kinds of its arguments, in order
    /// * `min_args` - The fewest arguments it takes
    /// * `body`     - The function
    ///
    /// # Errors
    ///
    /// Returns an error as [`Functions::add`] does.
    pub fn add_bool(
        &mut self,
        name: &str,
        args: Vec<ArgKind>,
        min_args: usize,
        mut body: BoolBody,
    ) -> Result<(), AddError> {
        let body: FunctionBody = Box::new(move |ctx, args, out| {
            out.push(body(ctx, args)? as u8);
            Ok(())
        });
        self.insert(name, args, min_args, Some(1), Gives::Bool, body)
    }

    /// Add a function of either kind, if its name and arguments are
    /// valid.
    ///
    /// # Arguments
    ///
    /// * `name`     - The name scripts call it by
    /// * `args`     - The kinds of its arguments, in order
    /// * `min_args` - The fewest arguments it takes
    /// * `max_len`  - The longest result it gives, if known
    /// * `gives`    - What kind of value it gives
    /// * `body`     - The function
    ///
    /// # Errors
    ///
    /// Returns an error as [`Functions::add`] does.
    fn insert(
        &mut self,
        name: &str,
        args: Vec<ArgKind>,
        min_args: usize,
        max_len: Option<usize>,
        gives: Gives,
        body: FunctionBody,
    ) -> Result<(), AddError> {
        let valid = name
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        if !valid {
            return Err(AddError(format!("\"{}\" isn't a valid name", name)));
        }
        if KEYWORDS.contains(&name) {
            return Err(AddError(format!("\"{}\" is a keyword", name)));
        }
        if self.table.contains_key(name) {
            return Err(AddError(format!(
                "\"{}\" is already a function, and can't be replaced",
                name
            )));
        }
        if args.len() > MAX_ARGS {
            return Err(AddError(format!(
                "\"{}\" takes more than {} arguments",
                name, MAX_ARGS
            )));
        }
        if min_args > args.len() {
            return Err(AddError(format!(
                "\"{}\" takes fewer arguments than its minimum",
                name
            )));
        }
        self.table.insert(
            name.to_string(),
            Function {
                args,
                min_args,
                max_len,
                gives,
                body,
            },
        );
        Ok(())
    }

    /// Look a function up.
    ///
    /// # Arguments
    ///
    /// * `name` - Its name
    ///
    /// # Returns
    ///
    /// The function, if there is one.
    pub fn get(&self, name: &str) -> Option<&Function> {
        self.table.get(name)
    }

    /// Look a function up, to call it.
    ///
    /// # Arguments
    ///
    /// * `name` - Its name
    ///
    /// # Returns
    ///
    /// The function, if there is one.
    pub fn get_mut(&mut self, name: &str) -> Option<&mut Function> {
        self.table.get_mut(name)
    }

    /// Say whether a name is a keyword, which no function or CRC may take.
    ///
    /// # Arguments
    ///
    /// * `name` - The name
    ///
    /// # Returns
    ///
    /// True if it is a keyword.
    pub fn is_keyword(name: &str) -> bool {
        KEYWORDS.contains(&name)
    }
}

/// The parameters of a CRC, in the Rocksoft model the reveng catalogue and
/// XTCE use.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CrcParams {
    /// The width, in bits, from 1 to 128
    pub width: u8,
    /// The polynomial, without its top bit
    pub poly: u128,
    /// The register's value before the first byte
    pub init: u128,
    /// True if each byte is taken least significant bit first
    pub refin: bool,
    /// True if the result is reflected before the final XOR
    pub refout: bool,
    /// What the result is XORed with
    pub xorout: u128,
    /// The CRC of "123456789", which checks the parameters
    pub check: u128,
}

impl CrcParams {
    /// Give the parameters of an algorithm of the reveng catalogue, as
    /// tcscrc has it.
    ///
    /// # Arguments
    ///
    /// * `algorithm` - The catalogue's entry
    ///
    /// # Returns
    ///
    /// Its parameters.
    pub fn of(algorithm: &tcscrc::Algorithm) -> CrcParams {
        let p = algorithm.params;
        CrcParams {
            width: p.width,
            poly: p.poly,
            init: p.init,
            refin: p.refin,
            refout: p.refout,
            xorout: p.xorout,
            check: algorithm.check,
        }
    }

    /// Give the number of bytes a CRC's result takes.
    ///
    /// # Returns
    ///
    /// The number of bytes.
    pub fn bytes(&self) -> usize {
        (self.width as usize).div_ceil(8)
    }

    /// Compute a CRC, a bit at a time, for any width, as tcscrc does.
    ///
    /// # Arguments
    ///
    /// * `data` - The bytes
    ///
    /// # Returns
    ///
    /// The CRC.
    pub fn compute(&self, data: &[u8]) -> u128 {
        tcscrc::Params {
            width: self.width,
            poly: self.poly,
            init: self.init,
            refin: self.refin,
            refout: self.refout,
            xorout: self.xorout,
        }
        .bitwise(data)
    }
}

/// Give the name a script calls a catalogue CRC by: its entry's name,
/// lowercased, with the hyphen after `CRC` dropped and every other `/` and
/// `-` made `_`, so that `CRC-16/IBM-3740` is `crc16_ibm_3740`.
///
/// # Arguments
///
/// * `entry` - The catalogue entry's name
///
/// # Returns
///
/// The function's name.
pub fn preset_name(entry: &str) -> String {
    let lower = entry.to_ascii_lowercase();
    let rest = lower.strip_prefix("crc-").unwrap_or(&lower);
    let mut name = String::from("crc");
    name.extend(rest.chars().map(|c| match c {
        '/' | '-' => '_',
        c => c,
    }));
    name
}

/// Make the body of a CRC function, which takes the value and the byte
/// order, `be` or `le`.
///
/// # Arguments
///
/// * `params` - The CRC's parameters
///
/// # Returns
///
/// The function's body.
pub fn crc_body(params: CrcParams) -> FunctionBody {
    Box::new(move |_, args, out| crc_call(params, args, out))
}

/// Compute a CRC of a call's first argument, in the byte order its second
/// names, without allocating if the result has room.
///
/// # Arguments
///
/// * `params` - The CRC's parameters
/// * `args`   - The arguments: the bytes, and be or le
/// * `out`    - Where the CRC goes
///
/// # Errors
///
/// Returns an error if the byte order isn't be or le.
pub fn crc_call(
    params: CrcParams,
    args: &[Arg],
    out: &mut Vec<u8>,
) -> Result<(), String> {
    let crc = params.compute(args[0].bytes());
    let len = params.bytes();
    let big = crc.to_be_bytes();
    let be = &big[16 - len..];
    match args[1].word() {
        Some("be") => out.extend_from_slice(be),
        Some("le") => out.extend(be.iter().rev()),
        _ => return Err("the byte order must be be or le".to_string()),
    }
    Ok(())
}

/// Give the time, as expect(1)'s timestamp does: with no format, the
/// seconds since 1970 in decimal; with a format, the local time written
/// by strftime(3).
///
/// # Arguments
///
/// * `format` - The format, if given
/// * `out`    - Where to write the time
///
/// # Errors
///
/// Returns an error if the format isn't valid or the time can't be had.
fn timestamp(format: Option<&[u8]>, out: &mut Vec<u8>) -> Result<(), String> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_secs() as libc::time_t;
    let format = match format {
        None => {
            use std::io::Write;
            // Written as it is formatted, rather than in a string
            let _ = write!(out, "{}", now);
            return Ok(());
        }
        Some(format) => format,
    };
    if format.contains(&0) {
        return Err("a timestamp format can't hold a NUL".to_string());
    }
    // The format, ended with a NUL, on the stack, or in a string for one
    // too long for room there
    let mut short = [0u8; 256];
    let long;
    let format: *const libc::c_char = match format.len() < short.len() {
        true => {
            short[..format.len()].copy_from_slice(format);
            short.as_ptr() as *const libc::c_char
        }
        false => {
            long = std::ffi::CString::new(format).map_err(|_| {
                "a timestamp format can't hold a NUL".to_string()
            })?;
            long.as_ptr()
        }
    };
    let mut tm = std::mem::MaybeUninit::<libc::tm>::uninit();
    let mut buf = [0u8; 256];
    // SAFETY: localtime_r fills tm from now, and strftime writes at most
    // buf.len() bytes into buf
    let len = unsafe {
        if libc::localtime_r(&now, tm.as_mut_ptr()).is_null() {
            return Err("the local time can't be had".to_string());
        }
        libc::strftime(
            buf.as_mut_ptr() as *mut libc::c_char,
            buf.len(),
            format,
            tm.as_ptr(),
        )
    };
    out.extend_from_slice(&buf[..len]);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{preset_name, Arg, ArgKind, Context, CrcParams, Functions};
    use crate::value::Value;

    #[test]
    fn test_every_preset_checks() {
        // Each preset's CRC of "123456789" is its catalogue check value,
        // and each has a function of its name
        assert_eq!(tcscrc::CATALOGUE.len(), 113);
        let functions = Functions::builtin();
        for algorithm in tcscrc::CATALOGUE {
            let params = CrcParams::of(algorithm);
            let name = preset_name(algorithm.name);
            assert_eq!(params.compute(b"123456789"), params.check, "{}", name);
            assert!(functions.get(&name).is_some(), "{}", name);
        }
    }

    #[test]
    fn test_preset_names() {
        // The names scripts used when the table was crc-catalog's
        assert_eq!(preset_name("CRC-16/IBM-3740"), "crc16_ibm_3740");
        assert_eq!(preset_name("CRC-3/GSM"), "crc3_gsm");
        assert_eq!(preset_name("CRC-8/I-432-1"), "crc8_i_432_1");
        assert_eq!(preset_name("CRC-32/BASE91-D"), "crc32_base91_d");
    }

    #[test]
    fn test_crc_call() {
        let mut functions = Functions::builtin();
        let ctx = Context { line: 1 };
        let digits = Value::Bytes(b"123456789".to_vec());
        let args = [Arg::Value(&digits), Arg::Word("be")];
        let mut out = Vec::new();
        let f = functions.get_mut("crc16_ibm_3740").unwrap();
        (f.body)(&ctx, &args, &mut out).unwrap();
        assert_eq!(out, vec![0x29, 0xb1]);
        let args = [args[0], Arg::Word("le")];
        let mut out = Vec::new();
        (f.body)(&ctx, &args, &mut out).unwrap();
        assert_eq!(out, vec![0xb1, 0x29]);
    }

    #[test]
    fn test_add() {
        let mut functions = Functions::builtin();
        let ok = |_: &Context, _: &[Arg], _: &mut Vec<u8>| Ok(());
        assert!(functions
            .add("mine", vec![ArgKind::Value], 1, None, Box::new(ok))
            .is_ok());
        // Nothing can be replaced, or take a keyword's name
        for name in ["mine", "received", "crc32_iso_hdlc", "send", "9x"] {
            assert!(
                functions.add(name, vec![], 0, None, Box::new(ok)).is_err(),
                "{}",
                name
            );
        }
    }

    #[test]
    fn test_timestamp() {
        let mut functions = Functions::builtin();
        let ctx = Context { line: 1 };
        let f = functions.get_mut("timestamp").unwrap();
        let mut out = Vec::new();
        (f.body)(&ctx, &[], &mut out).unwrap();
        assert!(String::from_utf8(out).unwrap().parse::<u64>().unwrap() > 0);
        let mut out = Vec::new();
        let year = Value::Bytes(b"%Y".to_vec());
        let args = [Arg::Value(&year)];
        (f.body)(&ctx, &args, &mut out).unwrap();
        assert_eq!(out.len(), 4);
    }
}
