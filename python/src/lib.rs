//! The Python interface to libexpectb: the extension module
//! expectb.expectb_native, whose names the expectb package gives.
//!
//! ```python
//! import expectb
//! script = expectb.Script('expect "login: "; send "admin\r";')
//! ok = script.run("socket:inet,stream,tcp", ["device:23"])
//! ```

use libexpectb::alloc::MemAlloc;
use libexpectb::functions::{Arg, ArgKind, Context, Functions};
use libexpectb::parse::{
    compile_with_xtce, CompileOptions, Recursion, DEFAULT_MAX_MATCH_MEMORY,
};
use libexpectb::value::Value;
use libexpectb::xtce::Xtce as XtceTrait;
use libexpectb::xtce::XtceDoc;
use libexpectb::{cmd::Cmds, Ending, Expectb, RunOptions};
use pyo3::create_exception;
use pyo3::exceptions::PyException;
use pyo3::prelude::*;
use pyo3::types::{PyBytes, PyDict, PyString, PyTuple};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

create_exception!(
    expectb_native,
    Error,
    PyException,
    "An error from libexpectb: a script that doesn't parse, an I/O object \
     that can't be opened, or a command that fails."
);

/// Lock a script's XTCE. A thread that panicked while holding the lock
/// left it poisoned, but the XTCE is only ever taken out and put back
/// whole, so what it holds is still sound and is used.
///
/// # Arguments
///
/// * `xtce` - The script's XTCE
///
/// # Returns
///
/// It, locked.
fn locked<T>(xtce: &Mutex<T>) -> MutexGuard<'_, T> {
    xtce.lock().unwrap_or_else(|e| e.into_inner())
}

/// An XTCE document, read and resolved, which any number of scripts can
/// be parsed with, each keeping the current values of its parameters
/// apart. It is unsendable, kept to the thread that made it, until
/// tcs-dynxtce's Mission, which it holds, is Send and Sync.
#[pyclass(unsendable, module = "expectb")]
struct Xtce {
    /// The document
    doc: XtceDoc,
}

#[pymethods]
impl Xtce {
    /// Read and resolve an XTCE document.
    ///
    /// # Arguments
    ///
    /// * `text` - The document's text, str or bytes
    ///
    /// # Returns
    ///
    /// The document.
    ///
    /// # Errors
    ///
    /// Raises expectb.Error if it can't be read.
    #[new]
    fn new(text: &Bound<'_, PyAny>) -> PyResult<Xtce> {
        let bytes: Vec<u8> = match text.downcast::<PyString>() {
            Ok(s) => s.to_str()?.as_bytes().to_vec(),
            Err(_) => text.extract::<Vec<u8>>()?,
        };
        let doc = XtceDoc::read(&bytes)
            .map_err(|m| Error::new_err(format!("the XTCE document: {}", m)))?;
        Ok(Xtce { doc })
    }
}

/// A function scripts may call, as `call name(...)`: a Python callable,
/// with the kinds of its arguments.
#[pyclass(module = "expectb")]
struct Function {
    /// The callable, given the arguments, giving bytes or str
    body: Py<PyAny>,
    /// The kind of each argument
    args: Vec<ArgKind>,
    /// The fewest arguments it takes
    min_args: usize,
    /// The longest result it gives, if known
    max_len: Option<usize>,
}

#[pymethods]
impl Function {
    /// Make a function scripts may call.
    ///
    /// # Arguments
    ///
    /// * `body`     - The callable: given each argument, bytes for a
    ///                value's bytes, a float or int for a number, str for
    ///                a word and None for none, it gives bytes or str, or
    ///                raises to make the call fail
    /// * `args`     - The kind of each argument, "value" or "word"; by
    ///                default, a value for each of the callable's
    ///                parameters
    /// * `min_args` - The fewest arguments it takes; by default, all of
    ///                them, or the callable's parameters with no default
    /// * `max_len`  - The longest result it gives, in bytes, if known
    ///
    /// # Returns
    ///
    /// The function.
    ///
    /// # Errors
    ///
    /// Raises ValueError for an argument kind that is neither.
    #[new]
    #[pyo3(signature = (body, args = None, min_args = None, max_len = None))]
    fn new(
        py: Python<'_>,
        body: Py<PyAny>,
        args: Option<Vec<String>>,
        min_args: Option<usize>,
        max_len: Option<usize>,
    ) -> PyResult<Function> {
        let (kinds, required) = match args {
            Some(args) => {
                let mut kinds = Vec::new();
                for a in &args {
                    kinds.push(match a.as_str() {
                        "value" => ArgKind::Value,
                        "word" => ArgKind::Word,
                        other => {
                            return Err(
                                pyo3::exceptions::PyValueError::new_err(
                                    format!(
                                    "an argument is \"value\" or \"word\", \
                                     not \"{}\"",
                                    other
                                ),
                                ),
                            )
                        }
                    });
                }
                let n = kinds.len();
                (kinds, n)
            }
            None => parameters(py, &body)?,
        };
        Ok(Function {
            body,
            min_args: min_args.unwrap_or(required),
            args: kinds,
            max_len,
        })
    }
}

/// Count a callable's parameters, as a function's values.
///
/// # Arguments
///
/// * `py`   - Python
/// * `body` - The callable
///
/// # Returns
///
/// A value for each parameter, and the number of them without a
/// default.
///
/// # Errors
///
/// Raises what inspect.signature() raises.
fn parameters(
    py: Python<'_>,
    body: &Py<PyAny>,
) -> PyResult<(Vec<ArgKind>, usize)> {
    let signature = py
        .import("inspect")?
        .getattr("signature")?
        .call1((body.bind(py),))?;
    let empty = py
        .import("inspect")?
        .getattr("Parameter")?
        .getattr("empty")?;
    let mut kinds = Vec::new();
    let mut required = 0;
    for p in signature
        .getattr("parameters")?
        .call_method0("values")?
        .try_iter()?
    {
        let p = p?;
        kinds.push(ArgKind::Value);
        if p.getattr("default")?.is(&empty) {
            required += 1;
        }
    }
    Ok((kinds, required))
}

/// A function a script was parsed with, kept for each run.
struct HostFunction {
    /// Its name
    name: String,
    /// The callable
    body: Py<PyAny>,
    /// The kind of each argument
    args: Vec<ArgKind>,
    /// The fewest arguments it takes
    min_args: usize,
    /// The longest result it gives, if known
    max_len: Option<usize>,
}

/// Give a function's argument to Python.
///
/// # Arguments
///
/// * `py`  - Python
/// * `arg` - The argument
///
/// # Returns
///
/// It as a Python object.
fn py_arg(py: Python<'_>, arg: &Arg) -> PyResult<Py<PyAny>> {
    use libexpectb::expr::Raw;
    Ok(match arg {
        Arg::Word(w) => PyString::new(py, w).into_any().unbind(),
        Arg::Value(Value::Number(n)) => {
            n.into_pyobject(py)?.into_any().unbind()
        }
        Arg::Value(Value::Num(n)) => match n.raw {
            Raw::Int(i) => i.into_pyobject(py)?.into_any().unbind(),
            Raw::Float(x) => x.into_pyobject(py)?.into_any().unbind(),
            Raw::Bool(b) => pyo3::types::PyBool::new(py, b)
                .to_owned()
                .into_any()
                .unbind(),
        },
        Arg::Value(v) => match v.received() {
            Some(b) => PyBytes::new(py, b).into_any().unbind(),
            None => py.None(),
        },
    })
}

/// Make the table of functions a script is parsed and run with: the
/// built-in ones and those the program gave.
///
/// # Arguments
///
/// * `py`   - Python
/// * `host` - The functions the program gave
///
/// # Returns
///
/// The table.
///
/// # Errors
///
/// Raises expectb.Error if one can't be added.
fn functions(py: Python<'_>, host: &[HostFunction]) -> PyResult<Functions> {
    let mut table = Functions::builtin();
    for f in host {
        let body = f.body.clone_ref(py);
        let call = move |_: &Context, args: &[Arg], out: &mut Vec<u8>| {
            Python::attach(|py| {
                let list: PyResult<Vec<Py<PyAny>>> =
                    args.iter().map(|a| py_arg(py, a)).collect();
                let result = list
                    .and_then(|list| PyTuple::new(py, list))
                    .and_then(|tuple| body.call1(py, tuple));
                match result {
                    Err(e) => Err(e.to_string()),
                    Ok(r) => {
                        let r = r.bind(py);
                        if let Ok(s) = r.downcast::<PyString>() {
                            out.extend_from_slice(
                                s.to_str()
                                    .map_err(|e| e.to_string())?
                                    .as_bytes(),
                            );
                        } else if let Ok(b) = r.downcast::<PyBytes>() {
                            out.extend_from_slice(b.as_bytes());
                        } else if !r.is_none() {
                            return Err("a function gives bytes, str or None"
                                .to_string());
                        }
                        Ok(())
                    }
                }
            })
        };
        table
            .add(
                &f.name,
                f.args.clone(),
                f.min_args,
                f.max_len,
                Box::new(call),
            )
            .map_err(|e| Error::new_err(e.to_string()))?;
    }
    Ok(table)
}

/// A parsed script, ready to run any number of times. It is unsendable,
/// kept to the thread that made it, until the XTCE it may hold is Send;
/// everything else in it already is.
#[pyclass(unsendable, module = "expectb")]
struct Script {
    /// The functions the program gave, for each run
    functions: Vec<HostFunction>,
    /// The XTCE the script's names come from, if any, with the current
    /// values of its parameters, kept from run to run
    xtce: Mutex<Option<Box<dyn XtceTrait>>>,
    /// The commands
    cmds: Cmds,
    /// The memory the matcher needs for them, in bytes
    match_memory: u64,
    /// The warnings parsing it gave
    warnings: Vec<String>,
}

/// Turn a Python value into one a script's variable holds: bytes or a
/// str, as bytes; an int or a float, as a number; or None, as none.
///
/// # Arguments
///
/// * `name`  - The variable's name, for the error message
/// * `value` - The value
///
/// # Returns
///
/// The value.
///
/// # Errors
///
/// Raises TypeError for a value of another type.
fn value(name: &str, value: &Bound<'_, PyAny>) -> PyResult<Value> {
    if value.is_none() {
        Ok(Value::NoneValue)
    } else if let Ok(bytes) = value.downcast::<PyBytes>() {
        Ok(Value::Bytes(bytes.as_bytes().to_vec()))
    } else if let Ok(text) = value.downcast::<PyString>() {
        Ok(Value::Bytes(text.to_str()?.as_bytes().to_vec()))
    } else if let Ok(number) = value.extract::<f64>() {
        Ok(Value::Number(number))
    } else {
        Err(pyo3::exceptions::PyTypeError::new_err(format!(
            "variable {}: a value must be bytes, str, int, float or None",
            name
        )))
    }
}

#[pymethods]
impl Script {
    /// Parse a script.
    ///
    /// # Arguments
    ///
    /// * `text`             - The script
    /// * `max_match_memory` - The most memory, in bytes, its expect and
    ///                        match commands may use, or None for no limit
    /// * `variables`        - The variables it starts with, by name, with
    ///                        or without the `$`: bytes or str, a number,
    ///                        or None; they are read-only
    /// * `recursion`        - What a procedure that calls itself is:
    ///                        "error", the default, "warn", giving a
    ///                        warning in warnings, or "allow"
    ///
    /// # Returns
    ///
    /// The script.
    ///
    /// # Errors
    ///
    /// Raises expectb.Error if it doesn't parse, ValueError for a
    /// recursion that isn't one, or TypeError for a
    /// variable whose value can't be one.
    #[new]
    #[pyo3(signature = (
        text,
        max_match_memory = Some(DEFAULT_MAX_MATCH_MEMORY),
        *,
        variables = None,
        recursion = "error",
        functions = None,
        xtce = None,
    ))]
    fn new(
        py: Python<'_>,
        text: &str,
        max_match_memory: Option<u64>,
        variables: Option<&Bound<'_, PyDict>>,
        recursion: &str,
        functions: Option<&Bound<'_, PyDict>>,
        xtce: Option<PyRef<'_, Xtce>>,
    ) -> PyResult<Script> {
        let mut names = Vec::new();
        let mut values = Vec::new();
        for (name, v) in variables.into_iter().flat_map(|d| d.iter()) {
            let name: String = name.extract()?;
            values.push(value(&name, &v)?);
            names.push(name);
        }
        let list: Vec<(&str, Value)> =
            names.iter().map(String::as_str).zip(values).collect();
        let recursion = match recursion {
            "error" => Recursion::Error,
            "warn" => Recursion::Warn,
            "allow" => Recursion::Allow,
            other => {
                return Err(pyo3::exceptions::PyValueError::new_err(format!(
                    "recursion must be \"error\", \"warn\" or \"allow\", \
                     not \"{}\"",
                    other
                )))
            }
        };
        let options = CompileOptions {
            max_match_memory,
            recursion,
        };
        let mut host = Vec::new();
        for (name, f) in functions.into_iter().flat_map(|d| d.iter()) {
            let name: String = name.extract()?;
            let f = match f.downcast::<Function>() {
                Ok(f) => f.clone().unbind(),
                Err(_) => Py::new(
                    py,
                    Function::new(py, f.clone().unbind(), None, None, None)?,
                )?,
            };
            let f = f.borrow(py);
            host.push(HostFunction {
                name,
                body: f.body.clone_ref(py),
                args: f.args.clone(),
                min_args: f.min_args,
                max_len: f.max_len,
            });
        }
        let table = self::functions(py, &host)?;
        let codec = xtce.map(|x| x.doc.codec());
        let compiled = compile_with_xtce(
            text,
            &options,
            &table,
            &list,
            codec.as_ref().map(|c| c as &dyn XtceTrait),
        )
        .map_err(|e| Error::new_err(e.to_string()))?;
        Ok(Script {
            functions: host,
            xtce: Mutex::new(codec.map(|c| Box::new(c) as Box<dyn XtceTrait>)),
            cmds: compiled.cmds,
            match_memory: compiled.budget.bytes(),
            warnings: compiled.warnings,
        })
    }

    /// The warnings parsing the script gave, each with its line.
    #[getter]
    fn warnings(&self) -> Vec<String> {
        self.warnings.clone()
    }

    /// The memory the script's expect and match commands need, in bytes.
    #[getter]
    fn match_memory(&self) -> u64 {
        self.match_memory
    }

    /// Run the script on an I/O object, written as on expectb's command
    /// line.
    ///
    /// # Arguments
    ///
    /// * `io`             - The I/O type and its attributes, as
    ///                      "socket:inet,stream,tcp"
    /// * `args`           - The I/O object's arguments, as
    ///                      ["127.0.0.1:9999"]
    /// * `read_size`      - The size of a read, or None for the I/O
    ///                      object's default
    /// * `timeout`        - The seconds one expect or match waits, or None
    /// * `max_retries`    - The most reads one expect or match may issue,
    ///                      or None
    /// * `log_user`       - True to copy what is read to standard output
    /// * `verbose`        - True to print each command on standard error
    /// * `interact`       - True to connect the terminal to the I/O object
    ///                      once the script has run to its end
    /// * `mem_alloc`      - When memory may be allocated: "parsing-only",
    ///                      the default, under which a script whose
    ///                      commands or I/O object would allocate while it
    ///                      runs is refused, or "any"; the run itself isn't
    ///                      checked
    /// * `match_max`      - The most an expect or match keeps of what came,
    ///                      unless it gives its own max, or None for no
    ///                      limit
    /// * `expect_tty_max` - The longest line expect_tty takes, unless it
    ///                      gives its own max, 2000 by default, or None
    ///                      for no limit
    /// * `stack_check`    - True, the default, to check at each call of a
    ///                      procedure that the thread's stack has room for
    ///                      it, so that calls nested too deep fail rather
    ///                      than overflow the stack; False to leave it out
    ///
    /// # Returns
    ///
    /// True if the script succeeded, False if it ran exit failure.
    ///
    /// # Errors
    ///
    /// Raises expectb.Error if the I/O object can't be opened or a
    /// command fails.
    #[pyo3(signature = (io, args, *, read_size = None, timeout = Some(10.0),
                        max_retries = None, log_user = true,
                        verbose = false, interact = false,
                        mem_alloc = "parsing-only",
                        match_max = Some(libexpectb::DEFAULT_MATCH_MAX),
                        expect_tty_max =
                            Some(libexpectb::DEFAULT_EXPECT_TTY_MAX),
                        stack_check = true))]
    #[allow(clippy::too_many_arguments)]
    fn run(
        &self,
        py: Python<'_>,
        io: &str,
        args: Vec<String>,
        read_size: Option<usize>,
        timeout: Option<f64>,
        max_retries: Option<u32>,
        log_user: bool,
        verbose: bool,
        interact: bool,
        mem_alloc: &str,
        match_max: Option<usize>,
        expect_tty_max: Option<usize>,
        stack_check: bool,
    ) -> PyResult<bool> {
        let timeout = match timeout {
            None => None,
            Some(t) => Some(
                Duration::try_from_secs_f64(t)
                    .ok()
                    .filter(|d| !d.is_zero())
                    .ok_or_else(|| {
                        Error::new_err(format!("invalid timeout {}", t))
                    })?,
            ),
        };
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let io_object = libexpectb::io::open(io, &args)
            .map_err(|e| Error::new_err(e.to_string()))?;
        let mem_alloc = match mem_alloc {
            "any" => MemAlloc::Any,
            "parsing-only" => MemAlloc::ParsingOnly,
            other => {
                return Err(pyo3::exceptions::PyValueError::new_err(format!(
                    "mem_alloc must be \"any\" or \"parsing-only\", not \
                     \"{}\"",
                    other
                )))
            }
        };
        let options = RunOptions {
            read_size,
            max_retries,
            timeout,
            verbose: verbose as u8,
            log_user,
            match_max,
            expect_tty_max,
            mem_alloc,
            // Python doesn't use the counting allocator, so the run isn't
            // checked
            check_allocation: false,
            stack_check,
        };
        let mut expectb = Expectb::new(io_object, self.cmds.clone(), &options)
            .map_err(|e| Error::new_err(e.to_string()))?;
        expectb.set_functions(functions(py, &self.functions)?);
        if let Some(xtce) = locked(&self.xtce).take() {
            expectb.set_xtce(xtce);
        }
        let ending = expectb.execute();
        // The XTCE, with its parameters' current values, is kept for the
        // next run
        *locked(&self.xtce) = expectb.release_xtce();
        let ending = ending.map_err(|e| Error::new_err(e.to_string()))?;
        if interact && ending == Ending::Completed {
            expectb
                .interact()
                .map_err(|e| Error::new_err(e.to_string()))?;
        }
        Ok(ending.success())
    }
}

/// The extension module.
///
/// # Arguments
///
/// * `m` - The module being made
///
/// # Errors
///
/// Returns an error if a name can't be added.
#[pymodule]
fn expectb_native(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_class::<Script>()?;
    m.add_class::<Xtce>()?;
    m.add_class::<Function>()?;
    m.add("Error", m.py().get_type::<Error>())?;
    Ok(())
}
