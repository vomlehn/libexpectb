//! The C interface to libexpectb, declared for C and C++ in
//! `include/expectb.h`.
//!
//! A program parses a script once, with eb_script_parse(), and runs it as
//! often as it likes, each time on an I/O object written as on expectb's
//! command line, with eb_run(). Each call that can fail returns an
//! eb_status: a code, and where the error is, as far as that is known;
//! what it makes is given through an out-parameter. eb_status_text() makes
//! text from a status, into the caller's buffer. Nothing about a call is
//! kept for a later one to fetch.
//!
//! No Rust panic unwinds into C: every function catches one and reports
//! it as EB_ERR_INTERNAL.

#![allow(non_camel_case_types)]

use libexpectb::alloc::MemAlloc;
use libexpectb::functions::{Arg, ArgKind, Context, Functions};
use libexpectb::parse::{
    CompileError, CompileOptions, Recursion, DEFAULT_MAX_MATCH_MEMORY,
};
use libexpectb::script::Script;
use libexpectb::settings::timeout_from_secs;
use libexpectb::value::Value;
use libexpectb::xtce::{XtceDoc, XtceReadKind, XtceReadOptions};
use libexpectb::{
    ExpectbExecutorError, RunOptions, DEFAULT_EXPECT_TTY_MAX, DEFAULT_MATCH_MAX,
};
use std::ffi::{CStr, CString};
use std::fmt::Write as _;
use std::os::raw::c_void;
use std::os::raw::{c_char, c_double, c_int};
use std::panic::{catch_unwind, AssertUnwindSafe};

// What a status says, the eb_code of the header: success, the script's
// failure, or the kind of error. They are in the order a program meets
// them: its arguments, then parsing, then XTCE, then the I/O object, then
// running. They are numbers, not a Rust enum, as C may give any int.

/// It succeeded; for eb_run(), the script succeeded
pub const EB_OK: c_int = 0;
/// The script ran `exit failure`, which is how it ended, not an error
pub const EB_FAILURE: c_int = 1;
/// An argument is NULL, or isn't one the call takes; argument says
/// which, and index which element of an array argument
pub const EB_ERR_ARGUMENT: c_int = 2;
/// A string argument isn't UTF-8
pub const EB_ERR_NOT_UTF8: c_int = 3;
/// A field of an options struct isn't one of its values; field names it
pub const EB_ERR_OPTION: c_int = 4;
/// A function the program gives is wrong: no name, no body, an argument
/// kind that isn't one, or a name that can't be used; index says which
pub const EB_ERR_FUNCTION_DEF: c_int = 5;
/// A variable's name isn't one a script could use; index says which
pub const EB_ERR_VARIABLE: c_int = 6;
/// The script has a syntax error, at line and column
pub const EB_ERR_SYNTAX: c_int = 7;
/// The script uses a name that isn't bound, calls something wrongly, or
/// has a capture with no limit, at line, the first of them
pub const EB_ERR_SCRIPT: c_int = 8;
/// The script's matching needs more memory than its limit; line is the
/// command that needs the most
pub const EB_ERR_MATCH_MEMORY: c_int = 9;
/// An XTCE document isn't XTCE, isn't well-formed XML, or can't be read
pub const EB_ERR_XTCE_READ: c_int = 10;
/// An XTCE document has something expectb or tcs-xtce doesn't support,
/// such as an active part
pub const EB_ERR_XTCE_UNSUPPORTED: c_int = 11;
/// An XTCE document has a mistake in it
pub const EB_ERR_XTCE_INVALID: c_int = 12;
/// An XTCE document defines something in terms of itself
pub const EB_ERR_XTCE_CYCLE: c_int = 13;
/// An XTCE document can't be read, for a reason this version of
/// libexpectb doesn't know
pub const EB_ERR_XTCE: c_int = 14;
/// The I/O type, its attributes or its arguments aren't ones expectb
/// takes
pub const EB_ERR_IO_SPEC: c_int = 15;
/// The I/O object couldn't be opened: a file, a connection, an address
pub const EB_ERR_IO_OPEN: c_int = 16;
/// Reading, writing or controlling the I/O object failed
pub const EB_ERR_IO: c_int = 17;
/// An expect met what its pattern can't match
pub const EB_ERR_EXPECT_MISMATCH: c_int = 18;
/// An expect's time ran out, or its reads did
pub const EB_ERR_EXPECT_TIMEOUT: c_int = 19;
/// More came than an expect keeps
pub const EB_ERR_EXPECT_OVERRUN: c_int = 20;
/// A function the script called failed
pub const EB_ERR_FUNCTION: c_int = 21;
/// Under EB_MEM_ALLOC_PARSING_ONLY, something would allocate while the
/// script runs
pub const EB_ERR_ALLOCATION: c_int = 22;
/// Another error running the script, at line
pub const EB_ERR_RUN: c_int = 23;
/// A bug in libexpectb
pub const EB_ERR_INTERNAL: c_int = 24;

/// What a call gives back: whether it succeeded, and if not, what kind
/// of error it met and where, as far as that is known. It holds no
/// message: eb_status_text() makes one from it.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct eb_status {
    /// EB_OK, EB_FAILURE, or the EB_ERR_ kind of error
    pub code: c_int,
    /// The argument of the call the error is in, from 1, or 0
    pub argument: u32,
    /// The element of that argument, an array, the error is in, from 1,
    /// or 0
    pub index: u32,
    /// The field of a struct the error is in, as "timeout", or NULL; a
    /// static string
    pub field: *const c_char,
    /// The name of the XTCE document the error is in, the string the
    /// program gave, or NULL
    pub document: *const c_char,
    /// The line of the script or document the error is at, from 1, or 0
    pub line: u32,
    /// The column, in characters, from 1, or 0
    pub column: u32,
}

impl eb_status {
    /// Make a status with a code and no place.
    ///
    /// # Arguments
    ///
    /// * `code` - The code
    ///
    /// # Returns
    ///
    /// The status.
    const fn new(code: c_int) -> eb_status {
        eb_status {
            code,
            argument: 0,
            index: 0,
            field: std::ptr::null(),
            document: std::ptr::null(),
            line: 0,
            column: 0,
        }
    }

    /// Give the status, at an argument of the call.
    ///
    /// # Arguments
    ///
    /// * `argument` - The argument, from 1
    ///
    /// # Returns
    ///
    /// The status.
    fn argument(self, argument: u32) -> eb_status {
        eb_status { argument, ..self }
    }

    /// Give the status, at an element of the argument.
    ///
    /// # Arguments
    ///
    /// * `index` - The element, from 0, as Rust counts
    ///
    /// # Returns
    ///
    /// The status, with the element counted from 1.
    fn index(self, index: usize) -> eb_status {
        eb_status {
            index: count(index + 1),
            ..self
        }
    }

    /// Give the status, at a field of a struct.
    ///
    /// # Arguments
    ///
    /// * `field` - The field's name
    ///
    /// # Returns
    ///
    /// The status.
    fn field(self, field: &'static CStr) -> eb_status {
        eb_status {
            field: field.as_ptr(),
            ..self
        }
    }

    /// Give the status, at a line and column.
    ///
    /// # Arguments
    ///
    /// * `line`   - The line, from 1, or 0
    /// * `column` - The column, from 1, or 0
    ///
    /// # Returns
    ///
    /// The status.
    fn at(self, line: usize, column: usize) -> eb_status {
        eb_status {
            line: count(line),
            column: count(column),
            ..self
        }
    }
}

/// Give a count as C holds it, the largest it can hold if it is larger.
///
/// # Arguments
///
/// * `n` - The count
///
/// # Returns
///
/// The count.
fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// A status saying a call succeeded
const OK: eb_status = eb_status::new(EB_OK);

/// Run a function, turning a panic into EB_ERR_INTERNAL, so that no
/// panic unwinds into C.
///
/// # Arguments
///
/// * `f` - The function
///
/// # Returns
///
/// The function's status, or EB_ERR_INTERNAL.
fn guard(f: impl FnOnce() -> eb_status) -> eb_status {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or(eb_status::new(EB_ERR_INTERNAL))
}

/// Give a status from a function that gives one, or a value.
///
/// # Arguments
///
/// * `result` - What the function gave
///
/// # Returns
///
/// EB_OK, or the error's status.
fn status_of(result: Result<(), eb_status>) -> eb_status {
    result.err().unwrap_or(OK)
}

/// Turn a C string into a Rust one.
///
/// # Arguments
///
/// * `s`        - The C string
/// * `argument` - The argument of the call it is, from 1, for the status
///
/// # Returns
///
/// The string.
///
/// # Errors
///
/// Returns EB_ERR_ARGUMENT if it is NULL, or EB_ERR_NOT_UTF8 if it isn't
/// UTF-8, at the argument.
///
/// # Safety
///
/// `s` must be NULL or point to a NUL-terminated string.
unsafe fn string<'a>(
    s: *const c_char,
    argument: u32,
) -> Result<&'a str, eb_status> {
    if s.is_null() {
        return Err(eb_status::new(EB_ERR_ARGUMENT).argument(argument));
    }
    CStr::from_ptr(s)
        .to_str()
        .map_err(|_| eb_status::new(EB_ERR_NOT_UTF8).argument(argument))
}

/// The settings for running a script, which a program sets as expectb's
/// command line options do.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct eb_options {
    /// The size of a read, or 0 for the I/O object's default, as -m
    pub read_size: usize,
    /// The seconds one expect or match waits, or a negative number to wait
    /// forever, as -t
    pub timeout: c_double,
    /// The most reads one expect or match may issue, or a negative number
    /// for no limit, as -r
    pub max_retries: i64,
    /// True to copy what is read to standard output, as log_user true
    pub log_user: bool,
    /// True to print each command on standard error as it runs, as -v
    pub verbose: bool,
    /// True to connect the terminal to the I/O object once a script
    /// has run to its end, as --interact
    pub interact: bool,
    /// When memory may be allocated: EB_MEM_ALLOC_PARSING_ONLY, the
    /// default, as --mem-alloc=parsing-only, under which a script whose
    /// commands or I/O object would allocate while it runs is refused, or
    /// EB_MEM_ALLOC_ANY; the run itself isn't checked
    pub mem_alloc: c_int,
    /// The most an expect or match keeps of what came, unless it gives
    /// its own max, or a negative number for no limit, as --match-max
    pub match_max: i64,
    /// The longest line expect_tty and expect_tty_secret take, unless
    /// they give their own max, 2000 by default, or a negative number for
    /// no limit, as --expect-tty-max
    pub expect_tty_max: i64,
    /// True, the default, to check at each call of a procedure that the
    /// stack of the thread running the script has room for it, so that
    /// calls nested too deep fail rather than overflow the stack; false to
    /// leave the check out, as --stack-check=false
    pub stack_check: bool,
}

/// Memory may be allocated at any time
pub const EB_MEM_ALLOC_ANY: c_int = 0;
/// Memory may only be allocated until the script starts running
pub const EB_MEM_ALLOC_PARSING_ONLY: c_int = 1;

// What an eb_value holds, the eb_value_kind of the header: one of the
// kinds of value a variable a script sets itself can hold, but a pattern.
// They are numbers, not a Rust enum, as C may give any int.

/// Bytes, in bytes and len
pub const EB_VALUE_BYTES: c_int = 0;
/// A number, in number
pub const EB_VALUE_NUMBER: c_int = 1;
/// No value, as `none`
pub const EB_VALUE_NONE: c_int = 2;
/// Nothing matched, after the bytes in bytes and len, as `nomatch`
pub const EB_VALUE_NOMATCH: c_int = 3;
/// The time ran out, after the bytes in bytes and len, as `timeout`
pub const EB_VALUE_TIMEOUT: c_int = 4;
/// The input ended, after the bytes in bytes and len, as `eof`
pub const EB_VALUE_EOF: c_int = 5;
/// A word given to a function, such as be or le, as its bytes
pub const EB_VALUE_WORD: c_int = 6;
/// More came than the command keeps, the bytes in bytes and len, as
/// `overrun`
pub const EB_VALUE_OVERRUN: c_int = 7;

/// A function's argument that is a value
pub const EB_ARG_VALUE: c_int = 0;
/// A function's argument that is a word, such as be or le
pub const EB_ARG_WORD: c_int = 1;

/// An XTCE document, read and resolved by eb_xtce_parse(), which any
/// number of scripts can be parsed with, each keeping the current values
/// of its parameters apart.
pub struct eb_xtce {
    /// The document
    doc: XtceDoc,
}

/// Where a function puts its result, given to its body.
pub struct eb_result {
    /// The bytes the function gives
    out: *mut Vec<u8>,
    /// True if the function gives true or false, with eb_result_bool(),
    /// rather than bytes
    boolean: bool,
    /// The true or false it gave, if it is such a function and gave one
    truth: Option<bool>,
}

/// The body of a function a program gives scripts: given its data, its
/// arguments and where its result goes, it writes the result with
/// eb_result_write(), or eb_result_bool(), and returns 0; non-zero makes
/// the script's call of it fail, with EB_ERR_FUNCTION.
pub type eb_function_body = Option<
    unsafe extern "C" fn(
        data: *mut c_void,
        args: *const eb_value,
        nargs: usize,
        result: *mut eb_result,
    ) -> c_int,
>;

/// A function a program gives scripts to call, as `call name(...)`.
#[repr(C)]
pub struct eb_function {
    /// Its name, NUL-terminated
    pub name: *const c_char,
    /// The kind of each argument, EB_ARG_VALUE or EB_ARG_WORD
    pub args: *const c_int,
    /// The number of arguments
    pub nargs: usize,
    /// The fewest arguments it takes; those after them are optional
    pub min_args: usize,
    /// The longest result it gives, in bytes, or a negative number if
    /// that can't be known before it runs
    pub max_len: i64,
    /// Its body
    pub body: eb_function_body,
    /// What the body is given as its data
    pub data: *mut c_void,
    /// True if it gives true or false, with eb_result_bool(), as a
    /// condition can test, rather than bytes
    pub boolean: bool,
}

/// A function a script was parsed with, kept with the script to be
/// given to each run.
#[derive(Clone)]
struct HostFunction {
    /// Its name
    name: String,
    /// The kind of each argument
    args: Vec<ArgKind>,
    /// The fewest arguments it takes
    min_args: usize,
    /// The longest result it gives, if known
    max_len: Option<usize>,
    /// Its body
    body: unsafe extern "C" fn(
        *mut c_void,
        *const eb_value,
        usize,
        *mut eb_result,
    ) -> c_int,
    /// Its data
    data: FunctionData,
    /// True if it gives true or false
    boolean: bool,
}

/// A function's data, as the program gave it.
#[derive(Clone, Copy)]
struct FunctionData(
    /// The pointer
    *mut c_void,
);

// SAFETY: eb_function's documentation makes the program promise that a
// function and its data may be called from whichever thread runs a script
// parsed with it, one run at a time, as Rust's Send asks; the table of
// functions goes with a run to its thread.
unsafe impl Send for FunctionData {}

impl FunctionData {
    /// Give the pointer.
    ///
    /// # Returns
    ///
    /// The data, as the program gave it.
    fn pointer(self) -> *mut c_void {
        self.0
    }
}

/// Give a value as C sees it, for a function's argument.
///
/// # Arguments
///
/// * `arg` - The argument
///
/// # Returns
///
/// The value, borrowing the argument's bytes.
fn c_value(arg: &Arg) -> eb_value {
    let bytes = |kind, b: &[u8]| eb_value {
        kind,
        bytes: b.as_ptr(),
        len: b.len(),
        number: 0.0,
    };
    let number = |n: f64| eb_value {
        kind: EB_VALUE_NUMBER,
        bytes: std::ptr::null(),
        len: 0,
        number: n,
    };
    match arg {
        Arg::Word(w) => bytes(EB_VALUE_WORD, w.as_bytes()),
        Arg::Value(Value::Bytes(b)) => bytes(EB_VALUE_BYTES, b),
        Arg::Value(Value::NoMatch(b)) => bytes(EB_VALUE_NOMATCH, b),
        Arg::Value(Value::Timeout(b)) => bytes(EB_VALUE_TIMEOUT, b),
        Arg::Value(Value::Eof(b)) => bytes(EB_VALUE_EOF, b),
        Arg::Value(Value::Overrun(b)) => bytes(EB_VALUE_OVERRUN, b),
        Arg::Value(Value::Number(n)) => number(*n),
        Arg::Value(Value::Num(n)) => number(n.as_f64().unwrap_or(f64::NAN)),
        Arg::Value(_) => eb_value {
            kind: EB_VALUE_NONE,
            bytes: std::ptr::null(),
            len: 0,
            number: 0.0,
        },
    }
}

/// Make the table of functions a script is parsed and run with: the
/// built-in ones and those the program gave.
///
/// # Arguments
///
/// * `host` - The functions the program gave
///
/// # Returns
///
/// The table.
///
/// # Errors
///
/// Returns EB_ERR_FUNCTION_DEF, at the function, if one can't be added,
/// as one whose name isn't one a script can use can't.
fn functions(host: &[HostFunction]) -> Result<Functions, eb_status> {
    let mut table = Functions::builtin();
    for (i, f) in host.iter().enumerate() {
        let (body, data, boolean) = (f.body, f.data, f.boolean);
        // Call the body, with where its bytes go, giving the true or false
        // it gave, if any
        let run = move |args: &[Arg],
                        out: &mut Vec<u8>|
              -> Result<Option<bool>, String> {
            // A method call moves the whole wrapper in, where using its
            // field would move only the pointer, so the closure is Send
            let data = data.pointer();
            let values: Vec<eb_value> = args.iter().map(c_value).collect();
            let mut result = eb_result {
                out,
                boolean,
                truth: None,
            };
            // SAFETY: the program gave the body and its data, and
            // promised they are valid while the script is
            let status = unsafe {
                body(data, values.as_ptr(), values.len(), &mut result)
            };
            match status {
                0 => Ok(result.truth),
                status => Err(format!("it returned {}", status)),
            }
        };
        let added = match boolean {
            false => table.add(
                &f.name,
                f.args.clone(),
                f.min_args,
                f.max_len,
                Box::new(move |_: &Context, args: &[Arg], out| {
                    run(args, out).map(|_| ())
                }),
            ),
            true => table.add_bool(
                &f.name,
                f.args.clone(),
                f.min_args,
                Box::new(move |_: &Context, args: &[Arg]| {
                    // Writing nothing, it needs no room for bytes
                    let mut none = Vec::new();
                    run(args, &mut none)?.ok_or_else(|| {
                        "it gave no true or false: its body calls \
                         eb_result_bool()"
                            .to_string()
                    })
                }),
            ),
        };
        added.map_err(|_| {
            eb_status::new(EB_ERR_FUNCTION_DEF)
                .field(c"functions")
                .index(i)
        })?;
    }
    Ok(table)
}

/// Read and resolve an XTCE document, for scripts to be parsed with, as
/// eb_parse_options.xtce.
///
/// # Arguments
///
/// * `name` - The document's name, which a status's document points to
/// * `text` - The document's text
/// * `len`  - Its length, in bytes
/// * `xtce` - Where the document goes, to be freed with eb_xtce_free()
///
/// # Returns
///
/// EB_OK, or the error, with document pointing to name, and the line and
/// column where they are known.
///
/// # Safety
///
/// `name` must be a NUL-terminated string, which the program keeps while
/// it uses the status, `text` must point to `len` bytes, and `xtce` to
/// where a pointer goes.
#[no_mangle]
pub unsafe extern "C" fn eb_xtce_parse(
    name: *const c_char,
    text: *const c_char,
    len: usize,
    xtce: *mut *mut eb_xtce,
) -> eb_status {
    guard(|| {
        status_of(read_xtce(
            name,
            text,
            len,
            &XtceReadOptions::default(),
            xtce,
            4,
        ))
    })
}

/// Read and resolve an XTCE document as eb_xtce_parse() does, reading
/// what XTCE leaves open as tcs-xtce's --resolve-open and
/// --match-implementation options say.
///
/// # Arguments
///
/// * `name`                 - The document's name, which a status's
///                            document points to
/// * `text`                 - The document's text
/// * `len`                  - Its length, in bytes
/// * `resolve_open`         - A --resolve-open value, or NULL for none
/// * `match_implementation` - A --match-implementation value, or NULL for
///                            none
/// * `xtce`                 - Where the document goes, to be freed with
///                            eb_xtce_free()
///
/// # Returns
///
/// EB_OK; EB_ERR_OPTION at argument 4 or 5 for a value tcs-xtce doesn't
/// take; or, as eb_xtce_parse() returns, the document's error.
///
/// # Safety
///
/// As for eb_xtce_parse(); `resolve_open` and `match_implementation` must
/// each be NULL or point to a NUL-terminated string.
#[no_mangle]
pub unsafe extern "C" fn eb_xtce_parse_with(
    name: *const c_char,
    text: *const c_char,
    len: usize,
    resolve_open: *const c_char,
    match_implementation: *const c_char,
    xtce: *mut *mut eb_xtce,
) -> eb_status {
    guard(|| {
        status_of((|| {
            // NULL gives none of an option
            let values = |s: *const c_char, argument| match s.is_null() {
                true => Ok(Vec::new()),
                false => string(s, argument).map(|s| vec![s]),
            };
            let resolve_open = values(resolve_open, 4)?;
            let matched = values(match_implementation, 5)?;
            // Each is checked alone, so that the status names which is
            // wrong
            XtceReadOptions::new(&resolve_open, &[])
                .map_err(|_| eb_status::new(EB_ERR_OPTION).argument(4))?;
            let options = XtceReadOptions::new(&resolve_open, &matched)
                .map_err(|_| eb_status::new(EB_ERR_OPTION).argument(5))?;
            read_xtce(name, text, len, &options, xtce, 6)
        })())
    })
}

/// Read and resolve an XTCE document, for eb_xtce_parse() and
/// eb_xtce_parse_with().
///
/// # Arguments
///
/// * `name`     - The document's name, the call's first argument
/// * `text`     - The document's text, its second
/// * `len`      - Its length, in bytes
/// * `options`  - How to read what XTCE leaves open
/// * `xtce`     - Where the document goes
/// * `argument` - Which argument of the call xtce is
///
/// # Returns
///
/// Nothing.
///
/// # Errors
///
/// Returns the status of a NULL argument, or of the document's error,
/// with document pointing to name, and the line and column where they
/// are known.
///
/// # Safety
///
/// As for eb_xtce_parse().
unsafe fn read_xtce(
    name: *const c_char,
    text: *const c_char,
    len: usize,
    options: &XtceReadOptions,
    xtce: *mut *mut eb_xtce,
    argument: u32,
) -> Result<(), eb_status> {
    let doc_name = string(name, 1)?;
    if text.is_null() {
        return Err(eb_status::new(EB_ERR_ARGUMENT).argument(2));
    }
    let out = xtce
        .as_mut()
        .ok_or(eb_status::new(EB_ERR_ARGUMENT).argument(argument))?;
    let bytes = std::slice::from_raw_parts(text as *const u8, len);
    let doc =
        XtceDoc::read_all_with(&[(doc_name, bytes)], options).map_err(|e| {
            let code = match e.kind {
                XtceReadKind::Read => EB_ERR_XTCE_READ,
                XtceReadKind::Unsupported => EB_ERR_XTCE_UNSUPPORTED,
                XtceReadKind::Invalid => EB_ERR_XTCE_INVALID,
                XtceReadKind::Cycle => EB_ERR_XTCE_CYCLE,
                XtceReadKind::Other => EB_ERR_XTCE,
            };
            eb_status {
                document: name,
                ..eb_status::new(code).at(e.line, e.column)
            }
        })?;
    *out = Box::into_raw(Box::new(eb_xtce { doc }));
    Ok(())
}

/// Free an XTCE document. Scripts parsed with it keep what they need of
/// it, so it may be freed before them.
///
/// # Safety
///
/// `xtce` must be NULL or have come from eb_xtce_parse(), and not have
/// been freed.
#[no_mangle]
pub unsafe extern "C" fn eb_xtce_free(xtce: *mut eb_xtce) {
    if !xtce.is_null() {
        drop(Box::from_raw(xtce));
    }
}

/// Give bytes as a function's result, after any it has given already.
///
/// # Arguments
///
/// * `result` - The result its body was given
/// * `bytes`  - The bytes
/// * `len`    - The number of bytes
///
/// # Returns
///
/// EB_OK, or EB_ERR_ARGUMENT at result if it is NULL or the function
/// gives true or false, or at bytes if they are NULL but len isn't 0.
///
/// # Safety
///
/// `result` must be the one the body was given, and `bytes` point to
/// `len` bytes.
#[no_mangle]
pub unsafe extern "C" fn eb_result_write(
    result: *mut eb_result,
    bytes: *const c_void,
    len: usize,
) -> eb_status {
    let result = match result.as_mut() {
        // A function that gives true or false gives no bytes
        Some(result) if !result.boolean => result,
        _ => return eb_status::new(EB_ERR_ARGUMENT).argument(1),
    };
    if len == 0 {
        return OK;
    }
    if bytes.is_null() {
        return eb_status::new(EB_ERR_ARGUMENT).argument(2);
    }
    let bytes = std::slice::from_raw_parts(bytes as *const u8, len);
    (*result.out).extend_from_slice(bytes);
    OK
}

/// Give true or false as the result of a function whose eb_function has
/// boolean set.
///
/// # Arguments
///
/// * `result` - The result its body was given
/// * `truth`  - The result
///
/// # Returns
///
/// EB_OK, or EB_ERR_ARGUMENT at result if it is NULL or the function
/// gives bytes.
///
/// # Safety
///
/// `result` must be the one the body was given.
#[no_mangle]
pub unsafe extern "C" fn eb_result_bool(
    result: *mut eb_result,
    truth: bool,
) -> eb_status {
    match result.as_mut() {
        Some(result) if result.boolean => {
            result.truth = Some(truth);
            OK
        }
        _ => eb_status::new(EB_ERR_ARGUMENT).argument(1),
    }
}

/// A value, as a variable of a script holds.
#[repr(C)]
pub struct eb_value {
    /// What it holds, an EB_VALUE_ kind
    pub kind: c_int,
    /// Its bytes, for the kinds that have them; may be NULL if len is 0
    pub bytes: *const u8,
    /// The number of bytes
    pub len: usize,
    /// Its number, for EB_VALUE_NUMBER
    pub number: c_double,
}

/// A variable a script starts with.
#[repr(C)]
pub struct eb_variable {
    /// Its name, which the script writes with a `$` in front; the `$`
    /// may be given or not
    pub name: *const c_char,
    /// The value it starts with
    pub value: eb_value,
}

/// Turn a C value into a Rust one.
///
/// # Arguments
///
/// * `value` - The value
///
/// # Returns
///
/// The value.
///
/// # Errors
///
/// Returns EB_ERR_ARGUMENT, for the caller to place, if its kind isn't
/// one, or its bytes are NULL but their length isn't 0.
///
/// # Safety
///
/// `value.bytes` must be NULL or point to `value.len` bytes.
unsafe fn value(value: &eb_value) -> Result<Value, eb_status> {
    let bad = eb_status::new(EB_ERR_ARGUMENT);
    let bytes = || -> Result<Vec<u8>, eb_status> {
        match (value.bytes.is_null(), value.len) {
            (true, 0) => Ok(Vec::new()),
            (true, _) => Err(bad.field(c"bytes")),
            (false, len) => {
                Ok(std::slice::from_raw_parts(value.bytes, len).to_vec())
            }
        }
    };
    Ok(match value.kind {
        EB_VALUE_BYTES => Value::Bytes(bytes()?),
        EB_VALUE_NUMBER => Value::Number(value.number),
        EB_VALUE_NONE => Value::NoneValue,
        EB_VALUE_NOMATCH => Value::NoMatch(bytes()?),
        EB_VALUE_TIMEOUT => Value::Timeout(bytes()?),
        EB_VALUE_EOF => Value::Eof(bytes()?),
        EB_VALUE_OVERRUN => Value::Overrun(bytes()?),
        _ => return Err(bad.field(c"kind")),
    })
}

/// Set options to their defaults, which are expectb's, and expect(1)'s:
/// the I/O object's read size, a ten-second timeout, no limit on reads,
/// log_user on, no trace or interactive session, 2000 bytes kept of what
/// came and of a line typed, memory allocated only until the script runs,
/// and each call's room on the stack checked.
///
/// # Safety
///
/// `options` must point to an eb_options.
#[no_mangle]
pub unsafe extern "C" fn eb_options_init(options: *mut eb_options) {
    if let Some(options) = options.as_mut() {
        *options = eb_options {
            read_size: 0,
            timeout: 10.0,
            max_retries: -1,
            log_user: true,
            verbose: false,
            interact: false,
            mem_alloc: EB_MEM_ALLOC_PARSING_ONLY,
            match_max: DEFAULT_MATCH_MAX as i64,
            expect_tty_max: DEFAULT_EXPECT_TTY_MAX as i64,
            stack_check: true,
        };
    }
}

/// A parsed script, ready to run any number of times.
pub struct eb_script {
    /// The script, with its XTCE, if any, kept from run to run
    script: Script,
    /// The functions the program gave, for each run
    functions: Vec<HostFunction>,
    /// The warnings parsing it gave, one to a line, as C reads them
    warnings: CString,
}

/// The parse options eb_parse_options_init() gives: expectb's limit on
/// the matcher's memory, recursion an error, and no functions or XTCE.
const DEFAULT_PARSE_OPTIONS: eb_parse_options = eb_parse_options {
    max_match_memory: 0,
    recursion: EB_RECURSION_ERROR,
    functions: std::ptr::null(),
    function_count: 0,
    xtce: std::ptr::null(),
};

/// How to parse a script.
#[repr(C)]
pub struct eb_parse_options {
    /// The most memory, in bytes, its expect and match commands may use:
    /// 0 for expectb's default, or a negative number for no limit
    pub max_match_memory: i64,
    /// The functions scripts may call besides the built-in ones, or NULL
    pub functions: *const eb_function,
    /// The number of functions
    pub function_count: usize,
    /// The XTCE document the script's ${...} names come from, from
    /// eb_xtce_parse(), or NULL for none
    pub xtce: *const eb_xtce,
    /// What a procedure that calls itself is: an EB_RECURSION_ value
    pub recursion: c_int,
}

/// A procedure that recurses is an error, the default
pub const EB_RECURSION_ERROR: c_int = 0;
/// A procedure that recurses gives a warning
pub const EB_RECURSION_WARN: c_int = 1;
/// A procedure that recurses is allowed
pub const EB_RECURSION_ALLOW: c_int = 2;

/// Set parse options to their defaults: expectb's limit on the matcher's
/// memory, and no functions or XTCE.
///
/// # Safety
///
/// `options` must point to an eb_parse_options.
#[no_mangle]
pub unsafe extern "C" fn eb_parse_options_init(options: *mut eb_parse_options) {
    if let Some(options) = options.as_mut() {
        *options = DEFAULT_PARSE_OPTIONS;
    }
}

/// Turn C parse options into Rust ones.
///
/// # Arguments
///
/// * `options` - The options
///
/// # Returns
///
/// The options.
///
/// # Errors
///
/// Returns EB_ERR_OPTION at the recursion field if it isn't one, for the
/// caller to give its argument.
fn compile_options(
    options: &eb_parse_options,
) -> Result<CompileOptions, eb_status> {
    let recursion = match options.recursion {
        EB_RECURSION_ERROR => Recursion::Error,
        EB_RECURSION_WARN => Recursion::Warn,
        EB_RECURSION_ALLOW => Recursion::Allow,
        _ => return Err(eb_status::new(EB_ERR_OPTION).field(c"recursion")),
    };
    Ok(CompileOptions {
        max_match_memory: match options.max_match_memory {
            0 => Some(DEFAULT_MAX_MATCH_MEMORY),
            n if n < 0 => None,
            n => Some(n as u64),
        },
        recursion,
    })
}

/// Parse a script.
///
/// # Arguments
///
/// * `text`             - The script
/// * `max_match_memory` - As eb_parse_options' field of that name
/// * `script`           - Where the script goes, to be freed with
///                        eb_script_free()
///
/// # Returns
///
/// EB_OK, or the error, as eb_script_parse_with() gives it.
///
/// # Safety
///
/// `text` must be a NUL-terminated string, and `script` point to where a
/// pointer goes.
#[no_mangle]
pub unsafe extern "C" fn eb_script_parse(
    text: *const c_char,
    max_match_memory: i64,
    script: *mut *mut eb_script,
) -> eb_status {
    let options = eb_parse_options {
        max_match_memory,
        ..DEFAULT_PARSE_OPTIONS
    };
    let status =
        eb_script_parse_with(text, &options, std::ptr::null(), 0, script);
    // Its third argument is this one's script
    match status.argument {
        5 => status.argument(3),
        _ => status,
    }
}

/// Parse a script, with options, that starts with variables already set.
///
/// # Arguments
///
/// * `text`      - The script
/// * `options`   - How to parse it, or NULL for the defaults
/// * `variables` - The variables it starts with, or NULL for none
/// * `count`     - The number of variables
/// * `script`    - Where the script goes, to be freed with
///                 eb_script_free()
///
/// # Returns
///
/// EB_OK, or the error: at an argument, a field of the options, a
/// variable, or a line and column of the script.
///
/// # Safety
///
/// `text` must be a NUL-terminated string, `options` NULL or point to
/// eb_parse_options, `variables` NULL or point to `count` variables,
/// each with a NUL-terminated name and bytes as its len says, and
/// `script` point to where a pointer goes.
#[no_mangle]
pub unsafe extern "C" fn eb_script_parse_with(
    text: *const c_char,
    options: *const eb_parse_options,
    variables: *const eb_variable,
    count: usize,
    script: *mut *mut eb_script,
) -> eb_status {
    guard(|| {
        status_of((|| {
            let text = string(text, 1)?;
            let out = script
                .as_mut()
                .ok_or(eb_status::new(EB_ERR_ARGUMENT).argument(5))?;
            let given = options.as_ref().unwrap_or(&DEFAULT_PARSE_OPTIONS);
            let at_options = |e: eb_status| e.argument(2);
            let compile = compile_options(given).map_err(at_options)?;
            let host = host_functions(given).map_err(at_options)?;
            let table = functions(&host).map_err(at_options)?;
            let doc = given.xtce.as_ref().map(|x| &x.doc);
            if variables.is_null() && count != 0 {
                return Err(eb_status::new(EB_ERR_ARGUMENT).argument(3));
            }
            let mut list = Vec::with_capacity(count);
            for i in 0..count {
                let variable = &*variables.add(i);
                let at = |e: eb_status| e.argument(3).index(i);
                let name = string(variable.name, 3)
                    .map_err(|e| at(e).field(c"name"))?;
                list.push((name, value(&variable.value).map_err(at)?));
            }
            let compiled = Script::compile(text, &compile, &table, &list, doc)
                .map_err(|e| compile_status(&e, &list))?;
            *out = Box::into_raw(Box::new(eb_script {
                // Messages are made from the script's text, which has no NUL
                warnings: CString::new(compiled.warnings().join("\n"))
                    .unwrap_or_default(),
                script: compiled,
                functions: host,
            }));
            Ok(())
        })())
    })
}

/// Give the status of an error compiling a script.
///
/// # Arguments
///
/// * `error`     - The error
/// * `variables` - The variables the script was to start with
///
/// # Returns
///
/// The status: the kind of error, at its place in the script, or, for a
/// variable's name, at the variable.
fn compile_status(
    error: &CompileError,
    variables: &[(&str, Value)],
) -> eb_status {
    let code = match error {
        CompileError::Parse(..) | CompileError::Parser(_) => EB_ERR_SYNTAX,
        CompileError::MatchMemory(..) => EB_ERR_MATCH_MEMORY,
        CompileError::Resolve(..) => EB_ERR_SCRIPT,
        CompileError::BadVariable(name) => {
            let at = variables.iter().position(|(n, _)| n == name);
            let status = eb_status::new(EB_ERR_VARIABLE).argument(3);
            return match at {
                Some(i) => status.index(i).field(c"name"),
                None => status,
            };
        }
    };
    let place = error.place().unwrap_or_default();
    eb_status::new(code).at(place.line, place.column)
}

/// Copy the functions the program gave in parse options, to keep with a
/// script.
///
/// # Arguments
///
/// * `options` - The options
///
/// # Returns
///
/// The functions.
///
/// # Errors
///
/// Returns EB_ERR_OPTION at the functions field if they are NULL but
/// their count isn't 0, or EB_ERR_FUNCTION_DEF at a function given
/// wrongly, for the caller to give its argument.
///
/// # Safety
///
/// `options.functions` must be NULL or point to `function_count`
/// functions, each with a NUL-terminated name and `nargs` argument kinds.
unsafe fn host_functions(
    options: &eb_parse_options,
) -> Result<Vec<HostFunction>, eb_status> {
    if options.functions.is_null() {
        return match options.function_count {
            0 => Ok(Vec::new()),
            _ => Err(eb_status::new(EB_ERR_OPTION).field(c"functions")),
        };
    }
    let mut host = Vec::with_capacity(options.function_count);
    for i in 0..options.function_count {
        let f = &*options.functions.add(i);
        let bad =
            |field| eb_status::new(EB_ERR_FUNCTION_DEF).index(i).field(field);
        if f.name.is_null() {
            return Err(bad(c"name"));
        }
        let name = CStr::from_ptr(f.name)
            .to_str()
            .map_err(|_| bad(c"name"))?
            .to_string();
        let body = f.body.ok_or(bad(c"body"))?;
        if f.args.is_null() && f.nargs != 0 {
            return Err(bad(c"args"));
        }
        let mut args = Vec::with_capacity(f.nargs);
        for k in 0..f.nargs {
            args.push(match *f.args.add(k) {
                EB_ARG_VALUE => ArgKind::Value,
                EB_ARG_WORD => ArgKind::Word,
                _ => return Err(bad(c"args")),
            });
        }
        host.push(HostFunction {
            name,
            args,
            min_args: f.min_args,
            max_len: usize::try_from(f.max_len).ok(),
            body,
            data: FunctionData(f.data),
            boolean: f.boolean,
        });
    }
    Ok(host)
}

/// Give the memory a script's matching needs.
///
/// # Safety
///
/// `script` must be a script from eb_script_parse().
#[no_mangle]
pub unsafe extern "C" fn eb_script_match_memory(
    script: *const eb_script,
) -> u64 {
    script
        .as_ref()
        .map_or(0, |script| script.script.match_memory())
}

/// Give the warnings parsing a script gave.
///
/// # Safety
///
/// `script` must be a script from eb_script_parse().
#[no_mangle]
pub unsafe extern "C" fn eb_script_warnings(
    script: *const eb_script,
) -> *const c_char {
    match script.as_ref() {
        Some(script) => script.warnings.as_ptr(),
        None => c"".as_ptr(),
    }
}

/// Free a script.
///
/// # Safety
///
/// `script` must be NULL or a script from eb_script_parse() that hasn't
/// been freed.
#[no_mangle]
pub unsafe extern "C" fn eb_script_free(script: *mut eb_script) {
    if !script.is_null() {
        drop(Box::from_raw(script));
    }
}

/// Run a script on an I/O object, which is opened first and closed when
/// the script ends.
///
/// # Arguments
///
/// * `script`  - The script
/// * `io`      - The I/O type and its attributes
/// * `args`    - The I/O object's arguments
/// * `nargs`   - The number of arguments
/// * `options` - The settings, or NULL for the defaults
///
/// # Returns
///
/// EB_OK if the script succeeded, EB_FAILURE if it ran exit failure, or
/// the error, at the line of the command that failed where there is one.
///
/// # Safety
///
/// `script` must be from eb_script_parse(), `io` a NUL-terminated
/// string, `args` point to `nargs` of them, and `options` be NULL or
/// point to eb_options.
#[no_mangle]
pub unsafe extern "C" fn eb_run(
    script: *const eb_script,
    io: *const c_char,
    args: *const *const c_char,
    nargs: usize,
    options: *const eb_options,
) -> eb_status {
    guard(|| {
        let run_it = || -> Result<bool, eb_status> {
            let script = script
                .as_ref()
                .ok_or(eb_status::new(EB_ERR_ARGUMENT).argument(1))?;
            let io = string(io, 2)?;
            if args.is_null() && nargs != 0 {
                return Err(eb_status::new(EB_ERR_ARGUMENT).argument(3));
            }
            let mut io_args = Vec::with_capacity(nargs);
            for i in 0..nargs {
                io_args.push(string(*args.add(i), 3).map_err(|e| e.index(i))?);
            }
            let options = with_defaults(options);
            run(script, io, &io_args, &options)
        };
        match run_it() {
            Ok(true) => OK,
            Ok(false) => eb_status::new(EB_FAILURE),
            Err(status) => status,
        }
    })
}

/// Give the options a program gave, or the defaults for none.
///
/// # Arguments
///
/// * `options` - The options, or NULL
///
/// # Returns
///
/// The options.
///
/// # Safety
///
/// `options` must be NULL or point to eb_options.
unsafe fn with_defaults(options: *const eb_options) -> eb_options {
    match options.as_ref() {
        Some(options) => *options,
        None => {
            let mut defaults = std::mem::MaybeUninit::<eb_options>::uninit();
            eb_options_init(defaults.as_mut_ptr());
            defaults.assume_init()
        }
    }
}

/// Turn C run options into Rust ones.
///
/// # Arguments
///
/// * `options` - The settings
///
/// # Returns
///
/// The settings.
///
/// # Errors
///
/// Returns EB_ERR_OPTION at the field of a setting that isn't one, for
/// the caller to give its argument.
fn run_options(options: &eb_options) -> Result<RunOptions, eb_status> {
    let bad = |field| eb_status::new(EB_ERR_OPTION).field(field);
    let timeout = match options.timeout {
        t if t < 0.0 => None,
        t => Some(timeout_from_secs(t).ok_or(bad(c"timeout"))?),
    };
    let max_retries = match options.max_retries {
        n if n < 0 => None,
        n => Some(u32::try_from(n).map_err(|_| bad(c"max_retries"))?),
    };
    let mem_alloc = match options.mem_alloc {
        EB_MEM_ALLOC_ANY => MemAlloc::Any,
        EB_MEM_ALLOC_PARSING_ONLY => MemAlloc::ParsingOnly,
        _ => return Err(bad(c"mem_alloc")),
    };
    Ok(RunOptions {
        read_size: match options.read_size {
            0 => None,
            n => Some(n),
        },
        max_retries,
        timeout,
        verbose: options.verbose as u8,
        log_user: options.log_user,
        match_max: usize::try_from(options.match_max).ok(),
        expect_tty_max: usize::try_from(options.expect_tty_max).ok(),
        mem_alloc,
        // A C program doesn't install the counting allocator, so the run
        // isn't checked
        check_allocation: false,
        stack_check: options.stack_check,
    })
}

/// Give the status of an error running a script, or opening its I/O
/// object.
///
/// # Arguments
///
/// * `error` - The error
///
/// # Returns
///
/// The status: the kind of error, at the line of the command it came
/// from, where there is one.
fn run_status(error: &ExpectbExecutorError) -> eb_status {
    use ExpectbExecutorError as E;
    let code = match error.kind() {
        E::UnsupportedSocketType(_)
        | E::UnknownProtocol(_)
        | E::UnsupportedProtocol(_)
        | E::UnsupportedAddressFamily(_)
        | E::InvalidAddress(_)
        | E::TooFewAddresses
        | E::TooManyAddresses
        | E::UnknownSocketFlag(_)
        | E::IoSpec(_)
        | E::UnknownIoType(_) => EB_ERR_IO_SPEC,
        E::StreamCreateFailed
        | E::LocalSocketCreateFailed
        | E::RemoteSocketCreateFailed
        | E::ConnectFailed(..)
        | E::ListenFailed(..)
        | E::BindFailed(..)
        | E::DnsLookupError(..)
        | E::OpenFailed(..) => EB_ERR_IO_OPEN,
        E::IoSizeError(..)
        | E::IoError(_)
        | E::CantInteract
        | E::Control(_) => EB_ERR_IO,
        E::ExpectMismatch(..) => EB_ERR_EXPECT_MISMATCH,
        E::ExpectTimeout(..) => EB_ERR_EXPECT_TIMEOUT,
        E::ExpectOverrun(..) => EB_ERR_EXPECT_OVERRUN,
        E::FunctionFailed(..) => EB_ERR_FUNCTION,
        E::CantKeepParsingOnly(..) | E::NotCounting | E::Allocated { .. } => {
            EB_ERR_ALLOCATION
        }
        _ => EB_ERR_RUN,
    };
    eb_status::new(code).at(error.line().unwrap_or(0), 0)
}

/// Run a script, once its arguments are Rust's.
///
/// # Arguments
///
/// * `script`  - The script
/// * `io`      - The I/O type and its attributes
/// * `args`    - The I/O object's arguments
/// * `options` - The settings
///
/// # Returns
///
/// True if the script succeeded, false if it ran exit failure.
///
/// # Errors
///
/// Returns the status of what went wrong: EB_ERR_OPTION at the options,
/// the fifth argument, or the run's error.
fn run(
    script: &eb_script,
    io: &str,
    args: &[&str],
    options: &eb_options,
) -> Result<bool, eb_status> {
    let run_options = run_options(options).map_err(|e| e.argument(5))?;
    let io_object =
        libexpectb::io::open(io, args).map_err(|e| run_status(&e))?;
    let ending = script
        .script
        .run(
            io_object,
            &run_options,
            Some(functions(&script.functions)?),
            options.interact,
        )
        .map_err(|e| run_status(&e))?;
    Ok(ending.success())
}

/// Check, without running a script, that under the options' mem_alloc
/// its commands would allocate nothing while it runs, as expectb -n
/// does. The I/O object isn't checked, as none is made.
///
/// # Arguments
///
/// * `script`  - The script
/// * `options` - The settings it would run with, or NULL for the
///               defaults
///
/// # Returns
///
/// EB_OK, or EB_ERR_ALLOCATION at the line of the first command that
/// would allocate, or another error.
///
/// # Safety
///
/// `script` must be from eb_script_parse(), and `options` NULL or an
/// eb_options.
#[no_mangle]
pub unsafe extern "C" fn eb_script_check(
    script: *const eb_script,
    options: *const eb_options,
) -> eb_status {
    guard(|| {
        status_of((|| {
            let script = script
                .as_ref()
                .ok_or(eb_status::new(EB_ERR_ARGUMENT).argument(1))?;
            let options = run_options(&with_defaults(options))
                .map_err(|e| e.argument(2))?;
            script
                .script
                .check_parsing_only(&options)
                .map_err(|e| run_status(&e))
        })())
    })
}

/// What each code says, for eb_status_text(), indexed by the code.
const DESCRIPTIONS: [&str; 25] = [
    "success",
    "the script ran exit failure",
    "an argument is NULL or not one the call takes",
    "a string isn't UTF-8",
    "an option isn't one of its values",
    "a function the program gives is wrong",
    "a variable's name isn't one a script could use",
    "a syntax error in the script",
    "the script uses a name that isn't bound, or calls something wrongly",
    "the script's matching needs more memory than its limit",
    "an XTCE document isn't XTCE, or can't be read",
    "an XTCE document has something that isn't supported",
    "an XTCE document has a mistake in it",
    "an XTCE document defines something in terms of itself",
    "an XTCE document can't be read",
    "the I/O type, its attributes or its arguments aren't ones expectb takes",
    "the I/O object couldn't be opened",
    "reading, writing or controlling the I/O object failed",
    "an expect met what its pattern can't match",
    "an expect's time or reads ran out",
    "more came than an expect keeps",
    "a function the script called failed",
    "something would allocate while the script runs",
    "running the script failed",
    "an internal error in libexpectb",
];

/// A writer into a caller's buffer, which keeps what fits, leaving room
/// for a NUL, and counts all it is given.
struct BufWriter<'a> {
    /// The buffer
    buf: &'a mut [u8],
    /// The bytes given so far, whether they fit or not
    len: usize,
}

impl std::fmt::Write for BufWriter<'_> {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        let room = self.buf.len().saturating_sub(1);
        for &b in s.as_bytes() {
            if self.len < room {
                self.buf[self.len] = b;
            }
            self.len += 1;
        }
        Ok(())
    }
}

/// Make text saying what a status says, into the caller's buffer, as
/// snprintf() does: what fits, ended with a NUL.
///
/// # Arguments
///
/// * `status` - The status
/// * `buf`    - The buffer, or NULL to only count
/// * `len`    - Its size, in bytes
///
/// # Returns
///
/// The length of the whole text, not counting the NUL; it was cut short
/// if this is len or more.
///
/// # Safety
///
/// `buf` must be NULL or point to `len` bytes, and the status's field and
/// document be NULL or NUL-terminated strings.
#[no_mangle]
pub unsafe extern "C" fn eb_status_text(
    status: eb_status,
    buf: *mut c_char,
    len: usize,
) -> usize {
    let buf: &mut [u8] = match buf.is_null() {
        true => &mut [],
        false => std::slice::from_raw_parts_mut(buf as *mut u8, len),
    };
    let mut out = BufWriter { buf, len: 0 };
    let text = |s: *const c_char| CStr::from_ptr(s).to_string_lossy();
    let description = usize::try_from(status.code)
        .ok()
        .and_then(|code| DESCRIPTIONS.get(code));
    let _ = match description {
        Some(description) => out.write_str(description),
        None => write!(
            out,
            "code {}, which isn't one libexpectb gives",
            status.code
        ),
    };
    if status.argument != 0 {
        let _ = write!(out, ": argument {}", status.argument);
    }
    if status.index != 0 {
        let _ = write!(out, ", element {}", status.index);
    }
    if !status.field.is_null() {
        let _ = write!(out, ", field {}", text(status.field));
    }
    if !status.document.is_null() {
        let _ = write!(out, ": {}", text(status.document));
    }
    if status.line != 0 {
        let sep = if status.document.is_null() {
            ": line"
        } else {
            ", line"
        };
        let _ = write!(out, "{} {}", sep, status.line);
    }
    if status.column != 0 {
        let _ = write!(out, ", column {}", status.column);
    }
    if let Some(end) = out.buf.len().checked_sub(1) {
        let at = out.len.min(end);
        out.buf[at] = 0;
    }
    out.len
}
