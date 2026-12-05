//! The C interface to libexpectb, declared for C and C++ in
//! `include/expectb.h`.
//!
//! A program parses a script once, with eb_script_parse(), and runs it as
//! often as it likes, each time on an I/O object written as on expectb's
//! command line, with eb_run(). Errors are reported by return values, and
//! eb_error() gives the message of the latest one on the calling thread.
//!
//! No Rust panic unwinds into C: every function catches one and reports
//! it as an error.

#![allow(non_camel_case_types)]

use libexpectb::alloc::MemAlloc;
use libexpectb::functions::{Arg, ArgKind, Context, Functions};
use libexpectb::parse::{CompileOptions, Recursion, DEFAULT_MAX_MATCH_MEMORY};
use libexpectb::script::Script;
use libexpectb::settings::timeout_from_secs;
use libexpectb::value::Value;
use libexpectb::xtce::XtceDoc;
use libexpectb::{RunOptions, DEFAULT_EXPECT_TTY_MAX, DEFAULT_MATCH_MAX};
use std::cell::RefCell;
use std::ffi::{CStr, CString};
use std::os::raw::c_void;
use std::os::raw::{c_char, c_double, c_int};
use std::panic::{catch_unwind, AssertUnwindSafe};

/// The script succeeded
pub const EB_OK: c_int = 0;
/// The script ran `exit failure`
pub const EB_FAILURE: c_int = 1;
/// Something went wrong; eb_error() says what
pub const EB_ERROR: c_int = -1;

thread_local! {
    /// The message of the latest error on this thread
    static LAST_ERROR: RefCell<CString> = RefCell::new(CString::default());
}

/// Record an error's message for eb_error().
///
/// # Arguments
///
/// * `message` - The message
fn set_error(message: &str) {
    let message =
        CString::new(message.replace('\0', "\\0")).unwrap_or_default();
    LAST_ERROR.with(|last| *last.borrow_mut() = message);
}

/// Run a function, turning a panic into an error, so that no panic
/// unwinds into C.
///
/// # Arguments
///
/// * `failed` - What to return if it panics
/// * `f`      - The function
///
/// # Returns
///
/// What the function returns, or `failed`.
fn guard<T>(failed: T, f: impl FnOnce() -> T) -> T {
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(value) => value,
        Err(panic) => {
            let what = panic
                .downcast_ref::<&str>()
                .map(|s| s.to_string())
                .or_else(|| panic.downcast_ref::<String>().cloned())
                .unwrap_or_default();
            set_error(&format!("internal error: {}", what));
            failed
        }
    }
}

/// Turn a C string into a Rust one.
///
/// # Arguments
///
/// * `s`    - The C string
/// * `what` - What it is, for the error message
///
/// # Returns
///
/// The string, or None, with the error set, if it is NULL or not UTF-8.
///
/// # Safety
///
/// `s` must be NULL or point to a NUL-terminated string.
unsafe fn string<'a>(s: *const c_char, what: &str) -> Option<&'a str> {
    if s.is_null() {
        set_error(&format!("{} is NULL", what));
        return None;
    }
    match CStr::from_ptr(s).to_str() {
        Ok(s) => Some(s),
        Err(_) => {
            set_error(&format!("{} isn't UTF-8", what));
            None
        }
    }
}

/// The settings for running a script, which a program sets as expectb's
/// command line options do.
#[repr(C)]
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
    /// Why it failed, if it did
    error: Option<String>,
    /// True if the function gives true or false, with eb_result_bool(),
    /// rather than bytes
    boolean: bool,
    /// The true or false it gave, if it is such a function and gave one
    truth: Option<bool>,
}

/// The body of a function a program gives scripts: given its data, its
/// arguments and where its result goes, it writes the result with
/// eb_result_write(), and returns 0, or reports why it failed with
/// eb_result_error(), or returns non-zero.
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
/// The table, or a message saying why one can't be added.
fn functions(host: &[HostFunction]) -> Result<Functions, String> {
    let mut table = Functions::builtin();
    for f in host {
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
                error: None,
                boolean,
                truth: None,
            };
            // SAFETY: the program gave the body and its data, and
            // promised they are valid while the script is
            let status = unsafe {
                body(data, values.as_ptr(), values.len(), &mut result)
            };
            match (status, result.error) {
                (_, Some(message)) => Err(message),
                (0, None) => Ok(result.truth),
                (status, None) => Err(format!("it returned {}", status)),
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
        added.map_err(|e| e.to_string())?;
    }
    Ok(table)
}

/// Read and resolve an XTCE document, for scripts to be parsed with, as
/// eb_parse_options.xtce.
///
/// # Safety
///
/// `text` must point to `len` bytes.
#[no_mangle]
pub unsafe extern "C" fn eb_xtce_parse(
    text: *const c_char,
    len: usize,
) -> *mut eb_xtce {
    guard(std::ptr::null_mut(), || {
        if text.is_null() {
            set_error("the XTCE document is NULL");
            return std::ptr::null_mut();
        }
        let bytes = std::slice::from_raw_parts(text as *const u8, len);
        match XtceDoc::read(bytes) {
            Ok(doc) => Box::into_raw(Box::new(eb_xtce { doc })),
            Err(message) => {
                set_error(&format!("the XTCE document: {}", message));
                std::ptr::null_mut()
            }
        }
    })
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
/// # Safety
///
/// `result` must be the one the body was given, and `bytes` point to
/// `len` bytes.
#[no_mangle]
pub unsafe extern "C" fn eb_result_write(
    result: *mut eb_result,
    bytes: *const c_void,
    len: usize,
) -> c_int {
    match (result.as_mut(), bytes.is_null() && len != 0) {
        // A function that gives true or false gives no bytes
        (Some(result), _) if result.boolean => EB_ERROR,
        (Some(result), false) => {
            if len > 0 {
                let bytes = std::slice::from_raw_parts(bytes as *const u8, len);
                (*result.out).extend_from_slice(bytes);
            }
            EB_OK
        }
        _ => EB_ERROR,
    }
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
/// EB_OK, or EB_ERROR if result is NULL or the function gives bytes.
///
/// # Safety
///
/// `result` must be the one the body was given.
#[no_mangle]
pub unsafe extern "C" fn eb_result_bool(
    result: *mut eb_result,
    truth: bool,
) -> c_int {
    match result.as_mut() {
        Some(result) if result.boolean => {
            result.truth = Some(truth);
            EB_OK
        }
        _ => EB_ERROR,
    }
}

/// Say why a function failed: the script's call of it fails with this
/// message.
///
/// # Safety
///
/// `result` must be the one the body was given, and `message` a
/// NUL-terminated string.
#[no_mangle]
pub unsafe extern "C" fn eb_result_error(
    result: *mut eb_result,
    message: *const c_char,
) {
    if let Some(result) = result.as_mut() {
        let text = match message.is_null() {
            true => "it failed".to_string(),
            false => CStr::from_ptr(message).to_string_lossy().into_owned(),
        };
        result.error = Some(text);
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
/// The value, or None, with the error set, if its kind isn't one, or its
/// bytes are NULL but their length isn't 0.
///
/// # Safety
///
/// `value.bytes` must be NULL or point to `value.len` bytes.
unsafe fn value(value: &eb_value) -> Option<Value> {
    let bytes = || -> Option<Vec<u8>> {
        match (value.bytes.is_null(), value.len) {
            (true, 0) => Some(Vec::new()),
            (true, _) => {
                set_error("a variable's bytes are NULL");
                None
            }
            (false, len) => {
                Some(std::slice::from_raw_parts(value.bytes, len).to_vec())
            }
        }
    };
    Some(match value.kind {
        EB_VALUE_BYTES => Value::Bytes(bytes()?),
        EB_VALUE_NUMBER => Value::Number(value.number),
        EB_VALUE_NONE => Value::NoneValue,
        EB_VALUE_NOMATCH => Value::NoMatch(bytes()?),
        EB_VALUE_TIMEOUT => Value::Timeout(bytes()?),
        EB_VALUE_EOF => Value::Eof(bytes()?),
        EB_VALUE_OVERRUN => Value::Overrun(bytes()?),
        kind => {
            set_error(&format!("{} isn't a kind of value", kind));
            return None;
        }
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
/// The options, or None, with the error set, if recursion isn't one.
fn compile_options(options: &eb_parse_options) -> Option<CompileOptions> {
    let recursion = match options.recursion {
        EB_RECURSION_ERROR => Recursion::Error,
        EB_RECURSION_WARN => Recursion::Warn,
        EB_RECURSION_ALLOW => Recursion::Allow,
        n => {
            set_error(&format!("{} isn't a recursion setting", n));
            return None;
        }
    };
    Some(CompileOptions {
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
/// # Safety
///
/// `text` must be a NUL-terminated string.
#[no_mangle]
pub unsafe extern "C" fn eb_script_parse(
    text: *const c_char,
    max_match_memory: i64,
) -> *mut eb_script {
    let options = eb_parse_options {
        max_match_memory,
        ..DEFAULT_PARSE_OPTIONS
    };
    eb_script_parse_with(text, &options, std::ptr::null(), 0)
}

/// Parse a script, with options, that starts with variables already set.
///
/// # Safety
///
/// `text` must be a NUL-terminated string, `options` NULL or point to
/// eb_parse_options, and `variables` NULL or point to `count` variables,
/// each with a NUL-terminated name and bytes as its len says.
#[no_mangle]
pub unsafe extern "C" fn eb_script_parse_with(
    text: *const c_char,
    options: *const eb_parse_options,
    variables: *const eb_variable,
    count: usize,
) -> *mut eb_script {
    guard(std::ptr::null_mut(), || {
        let text = match string(text, "the script") {
            Some(text) => text,
            None => return std::ptr::null_mut(),
        };
        let given = options.as_ref().unwrap_or(&DEFAULT_PARSE_OPTIONS);
        let options = match compile_options(given) {
            Some(options) => options,
            None => return std::ptr::null_mut(),
        };
        let host = match host_functions(given) {
            Ok(host) => host,
            Err(message) => {
                set_error(&message);
                return std::ptr::null_mut();
            }
        };
        let table = match functions(&host) {
            Ok(table) => table,
            Err(message) => {
                set_error(&message);
                return std::ptr::null_mut();
            }
        };
        let doc = given.xtce.as_ref().map(|x| &x.doc);
        if variables.is_null() && count != 0 {
            set_error("the variables are NULL");
            return std::ptr::null_mut();
        }
        let mut list = Vec::with_capacity(count);
        for i in 0..count {
            let variable = &*variables.add(i);
            let name = match string(variable.name, "a variable's name") {
                Some(name) => name,
                None => return std::ptr::null_mut(),
            };
            match value(&variable.value) {
                Some(v) => list.push((name, v)),
                None => return std::ptr::null_mut(),
            }
        }
        match Script::compile(text, &options, &table, &list, doc) {
            Ok(script) => Box::into_raw(Box::new(eb_script {
                // Messages are made from the script's text, which has no NUL
                warnings: CString::new(script.warnings().join("\n"))
                    .unwrap_or_default(),
                script,
                functions: host,
            })),
            Err(e) => {
                set_error(&e.to_string());
                std::ptr::null_mut()
            }
        }
    })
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
/// Returns a message for a function given wrongly.
///
/// # Safety
///
/// `options.functions` must be NULL or point to `function_count`
/// functions, each with a NUL-terminated name and `nargs` argument kinds.
unsafe fn host_functions(
    options: &eb_parse_options,
) -> Result<Vec<HostFunction>, String> {
    if options.functions.is_null() {
        return match options.function_count {
            0 => Ok(Vec::new()),
            _ => Err("the functions are NULL".to_string()),
        };
    }
    let mut host = Vec::with_capacity(options.function_count);
    for i in 0..options.function_count {
        let f = &*options.functions.add(i);
        if f.name.is_null() {
            return Err(format!("function {} has no name", i));
        }
        let name = CStr::from_ptr(f.name).to_string_lossy().into_owned();
        let body = f
            .body
            .ok_or_else(|| format!("function {} has no body", name))?;
        if f.args.is_null() && f.nargs != 0 {
            return Err(format!("function {}'s arguments are NULL", name));
        }
        let mut args = Vec::with_capacity(f.nargs);
        for k in 0..f.nargs {
            args.push(match *f.args.add(k) {
                EB_ARG_VALUE => ArgKind::Value,
                EB_ARG_WORD => ArgKind::Word,
                n => {
                    return Err(format!(
                        "function {}: {} isn't an argument kind",
                        name, n
                    ))
                }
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

/// Run a script on an I/O object.
///
/// # Safety
///
/// `script` must be from eb_script_parse(), `io` a NUL-terminated string,
/// `args` an array of `nargs` NUL-terminated strings (NULL if `nargs` is
/// 0), and `options` NULL or an eb_options.
#[no_mangle]
pub unsafe extern "C" fn eb_run(
    script: *const eb_script,
    io: *const c_char,
    args: *const *const c_char,
    nargs: usize,
    options: *const eb_options,
) -> c_int {
    guard(EB_ERROR, || {
        let script = match script.as_ref() {
            Some(script) => script,
            None => {
                set_error("the script is NULL");
                return EB_ERROR;
            }
        };
        let io = match string(io, "the I/O type") {
            Some(io) => io,
            None => return EB_ERROR,
        };
        let mut io_args = Vec::with_capacity(nargs);
        for i in 0..nargs {
            match string(*args.add(i), "an I/O argument") {
                Some(arg) => io_args.push(arg),
                None => return EB_ERROR,
            }
        }
        let mut defaults = std::mem::MaybeUninit::<eb_options>::uninit();
        let options = match options.as_ref() {
            Some(options) => options,
            None => {
                eb_options_init(defaults.as_mut_ptr());
                defaults.assume_init_ref()
            }
        };
        match run(script, io, &io_args, options) {
            Ok(true) => EB_OK,
            Ok(false) => EB_FAILURE,
            Err(message) => {
                set_error(&message);
                EB_ERROR
            }
        }
    })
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
/// Returns the message of a setting that isn't one.
fn run_options(options: &eb_options) -> Result<RunOptions, String> {
    let timeout = match options.timeout {
        t if t < 0.0 => None,
        t => Some(
            timeout_from_secs(t)
                .ok_or_else(|| format!("invalid timeout {}", t))?,
        ),
    };
    let max_retries = match options.max_retries {
        n if n < 0 => None,
        n => Some(u32::try_from(n).map_err(|_| "max_retries is too big")?),
    };
    let mem_alloc = match options.mem_alloc {
        EB_MEM_ALLOC_ANY => MemAlloc::Any,
        EB_MEM_ALLOC_PARSING_ONLY => MemAlloc::ParsingOnly,
        n => return Err(format!("{} isn't a mem_alloc setting", n)),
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
/// Returns the message of what went wrong.
fn run(
    script: &eb_script,
    io: &str,
    args: &[&str],
    options: &eb_options,
) -> Result<bool, String> {
    let run_options = run_options(options)?;
    let io_object =
        libexpectb::io::open(io, args).map_err(|e| e.to_string())?;
    let ending = script
        .script
        .run(
            io_object,
            &run_options,
            Some(functions(&script.functions)?),
            options.interact,
        )
        .map_err(|e| e.to_string())?;
    Ok(ending.success())
}

/// Check, without running a script, that under the options' mem_alloc
/// its commands would allocate nothing while it runs, as expectb -n
/// does. The I/O object isn't checked, as none is made.
///
/// # Safety
///
/// `script` must be from eb_script_parse(), and `options` NULL or an
/// eb_options.
#[no_mangle]
pub unsafe extern "C" fn eb_script_check(
    script: *const eb_script,
    options: *const eb_options,
) -> c_int {
    guard(EB_ERROR, || {
        let script = match script.as_ref() {
            Some(script) => script,
            None => {
                set_error("the script is NULL");
                return EB_ERROR;
            }
        };
        let mut defaults = std::mem::MaybeUninit::<eb_options>::uninit();
        let options = match options.as_ref() {
            Some(options) => options,
            None => {
                eb_options_init(defaults.as_mut_ptr());
                defaults.assume_init_ref()
            }
        };
        let checked = run_options(options).and_then(|options| {
            script
                .script
                .check_parsing_only(&options)
                .map_err(|e| e.to_string())
        });
        match checked {
            Ok(()) => EB_OK,
            Err(message) => {
                set_error(&message);
                EB_ERROR
            }
        }
    })
}

/// Give the message of the latest error on this thread.
///
/// # Returns
///
/// The message, valid until the next call on this thread that fails, or
/// an empty string if there has been no error.
#[no_mangle]
pub extern "C" fn eb_error() -> *const c_char {
    LAST_ERROR.with(|last| last.borrow().as_ptr())
}
