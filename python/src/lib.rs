//! The Python interface to libexpectb: the extension module
//! expectb.expectb_native, whose names the expectb package gives.
//!
//! ```python
//! import expectb
//! script = expectb.Script('expect "login: "; send "admin\r";')
//! ok = script.run("socket:inet,stream,tcp", ["device:23"])
//! ```

use libexpectb::alloc::MemAlloc;
use libexpectb::parse::{
    compile_with_options, CompileOptions, Overrides, DEFAULT_MAX_MATCH_MEMORY,
};
use libexpectb::value::Value;
use libexpectb::{cmd::Cmds, Ending, Expectb, RunOptions};
use pyo3::create_exception;
use pyo3::exceptions::PyException;
use pyo3::prelude::*;
use pyo3::types::{PyBytes, PyDict, PyString};
use std::time::Duration;

create_exception!(
    expectb_native,
    Error,
    PyException,
    "An error from libexpectb: a script that doesn't parse, an I/O object \
     that can't be opened, or a command that fails."
);

/// A parsed script, ready to run any number of times.
#[pyclass(unsendable, module = "expectb")]
struct Script {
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
    ///                        or None
    /// * `overrides`        - What binding a name in a block inside one
    ///                        where it is already bound, as a variable
    ///                        given is, does: "allow", "warn", giving a
    ///                        warning in warnings, or "error"
    ///
    /// # Returns
    ///
    /// The script.
    ///
    /// # Errors
    ///
    /// Raises expectb.Error if it doesn't parse, ValueError for an
    /// overrides that isn't one, or TypeError for a variable whose value
    /// can't be one.
    #[new]
    #[pyo3(signature = (
        text,
        max_match_memory = Some(DEFAULT_MAX_MATCH_MEMORY),
        *,
        variables = None,
        overrides = "allow",
    ))]
    fn new(
        text: &str,
        max_match_memory: Option<u64>,
        variables: Option<&Bound<'_, PyDict>>,
        overrides: &str,
    ) -> PyResult<Script> {
        let overrides = match overrides {
            "allow" => Overrides::Allow,
            "warn" => Overrides::Warn,
            "error" => Overrides::Error,
            other => {
                return Err(pyo3::exceptions::PyValueError::new_err(format!(
                    "overrides must be \"allow\", \"warn\" or \"error\", \
                     not \"{}\"",
                    other
                )))
            }
        };
        let mut names = Vec::new();
        let mut values = Vec::new();
        for (name, v) in variables.into_iter().flat_map(|d| d.iter()) {
            let name: String = name.extract()?;
            values.push(value(&name, &v)?);
            names.push(name);
        }
        let list: Vec<(&str, Value)> =
            names.iter().map(String::as_str).zip(values).collect();
        let options = CompileOptions {
            max_match_memory,
            overrides,
        };
        let compiled = compile_with_options(text, &options, &list)
            .map_err(|e| Error::new_err(e.to_string()))?;
        Ok(Script {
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
    /// * `mem_alloc`      - When memory may be allocated: "any", or
    ///                      "parsing-only", under which a script whose
    ///                      commands or I/O object would allocate while it
    ///                      runs is refused; the run itself isn't checked
    /// * `match_max`      - The most an expect or match keeps of what came,
    ///                      unless it gives its own max, or None for no
    ///                      limit
    /// * `expect_tty_max` - The longest line expect_tty takes, unless it
    ///                      gives its own max, or None for no limit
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
                        mem_alloc = "any",
                        match_max = Some(libexpectb::DEFAULT_MATCH_MAX),
                        expect_tty_max = None))]
    #[allow(clippy::too_many_arguments)]
    fn run(
        &self,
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
        };
        let mut expectb = Expectb::new(io_object, self.cmds.clone(), &options)
            .map_err(|e| Error::new_err(e.to_string()))?;
        let ending = expectb
            .execute()
            .map_err(|e| Error::new_err(e.to_string()))?;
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
    m.add("Error", m.py().get_type::<Error>())?;
    Ok(())
}
