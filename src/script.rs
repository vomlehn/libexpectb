//! A script compiled once and run as often as wanted, as the expectb
//! command and the C, C++ and Python front-ends all use one: compiling it,
//! with its warnings and the memory its matching needs; checking, without
//! running it, that it would allocate nothing while it runs; and running
//! it on an I/O object, with its XTCE taken for the run and kept, with its
//! parameters' current values, for the next, then handing the I/O object
//! to the user if asked, as expect(1)'s interact does.
//!
//! ```ignore
//! let script = Script::compile(text, &CompileOptions::default(),
//!                              &Functions::builtin(), &[], None)?;
//! let io = io::open("socket:inet,dgram,udp", &["127.0.0.1:9999"])?;
//! let ending = script.run(io, &RunOptions::default(), None, false)?;
//! ```

use crate::alloc::MemAlloc;
use crate::budget::Budget;
use crate::cmd::Cmds;
use crate::functions::Functions;
use crate::io::Io;
use crate::parse::{compile_with_xtce, CompileError, CompileOptions};
use crate::value::Value;
use crate::xtce::{Xtce, XtceDoc};
use crate::{Ending, Expectb, ExpectbExecutorError, RunOptions};
use std::sync::{Mutex, MutexGuard};

/// A compiled script, ready to run.
pub struct Script {
    /// The commands
    cmds: Cmds,
    /// The memory the matcher needs for them
    budget: Budget,
    /// The warnings compiling it gave, each with its line
    warnings: Vec<String>,
    /// The XTCE the script was compiled with, if any, with its
    /// parameters' current values; it is taken while the script runs,
    /// and the lock held, so that runs of the script take turns
    xtce: Mutex<Option<Box<dyn Xtce>>>,
}

impl Script {
    /// Compile a script.
    ///
    /// # Arguments
    ///
    /// * `text`      - The script
    /// * `options`   - How to compile it
    /// * `functions` - The functions it may call
    /// * `variables` - The variables it starts with, each a name and a
    ///                 value
    /// * `xtce`      - The XTCE it may name, if any; the script gets a
    ///                 codec of its own from it
    ///
    /// # Returns
    ///
    /// The script.
    ///
    /// # Errors
    ///
    /// Returns why it doesn't compile, as compile_with_xtce() does.
    pub fn compile(
        text: &str,
        options: &CompileOptions,
        functions: &Functions,
        variables: &[(&str, Value)],
        xtce: Option<&XtceDoc>,
    ) -> Result<Script, CompileError> {
        let codec = xtce.map(|doc| doc.codec());
        let compiled = compile_with_xtce(
            text,
            options,
            functions,
            variables,
            codec.as_ref().map(|c| c as &dyn Xtce),
        )?;
        Ok(Script {
            cmds: compiled.cmds,
            budget: compiled.budget,
            warnings: compiled.warnings,
            xtce: Mutex::new(codec.map(|c| Box::new(c) as Box<dyn Xtce>)),
        })
    }

    /// Give the script's commands.
    ///
    /// # Returns
    ///
    /// The commands.
    pub fn cmds(&self) -> &Cmds {
        &self.cmds
    }

    /// Give the warnings compiling the script gave.
    ///
    /// # Returns
    ///
    /// The warnings, each with its line.
    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }

    /// Give the memory the script's expect and match commands need.
    ///
    /// # Returns
    ///
    /// The bytes.
    pub fn match_memory(&self) -> u64 {
        self.budget.bytes()
    }

    /// Say how much memory the script's matching needs, against its
    /// limit, as expectb -v reports it.
    ///
    /// # Returns
    ///
    /// The message.
    pub fn usage_message(&self) -> String {
        self.budget.usage_message()
    }

    /// Check, without running the script, that under the options' memory
    /// setting its commands would allocate nothing while it runs, as
    /// expectb -n does. The I/O object isn't checked, as none is made.
    ///
    /// # Arguments
    ///
    /// * `options` - The settings it would run with
    ///
    /// # Errors
    ///
    /// Returns `CantKeepParsingOnly`, naming each command, with its line,
    /// that would allocate.
    pub fn check_parsing_only(
        &self,
        options: &RunOptions,
    ) -> Result<(), ExpectbExecutorError> {
        if options.mem_alloc != MemAlloc::ParsingOnly {
            return Ok(());
        }
        let wrong = self
            .cmds
            .parsing_only_problems(options.match_max, options.expect_tty_max);
        match wrong.is_empty() {
            true => Ok(()),
            false => {
                let line = self.cmds.first_problem_line(
                    options.match_max,
                    options.expect_tty_max,
                );
                Err(ExpectbExecutorError::CantKeepParsingOnly(
                    wrong.join("; "),
                    line.unwrap_or(0),
                ))
            }
        }
    }

    /// Run the script on an I/O object.
    ///
    /// # Arguments
    ///
    /// * `io`        - The I/O object
    /// * `options`   - The settings
    /// * `functions` - The functions it calls, or None for the built-in
    ///                 ones; they must be those it was compiled with
    /// * `interact`  - True to hand the I/O object to the user once the
    ///                 script has run to its end
    ///
    /// # Returns
    ///
    /// How the script ended.
    ///
    /// # Errors
    ///
    /// Returns the error of the script, or of the interactive session.
    pub fn run(
        &self,
        io: Box<dyn Io>,
        options: &RunOptions,
        functions: Option<Functions>,
        interact: bool,
    ) -> Result<Ending, ExpectbExecutorError> {
        self.run_then(io, options, functions, interact, |_| {})
    }

    /// Run the script on an I/O object, as run() does, giving the run to
    /// a function once the script has ended, whether it succeeded or
    /// failed, before any interactive session.
    ///
    /// # Arguments
    ///
    /// * `io`        - The I/O object
    /// * `options`   - The settings
    /// * `functions` - The functions it calls, or None for the built-in
    ///                 ones; they must be those it was compiled with
    /// * `interact`  - True to hand the I/O object to the user once the
    ///                 script has run to its end
    /// * `ended`     - What to do with the run once the script has ended,
    ///                 such as report the memory it allocated
    ///
    /// # Returns
    ///
    /// How the script ended.
    ///
    /// # Errors
    ///
    /// Returns the error of the script, or of the interactive session.
    pub fn run_then(
        &self,
        io: Box<dyn Io>,
        options: &RunOptions,
        functions: Option<Functions>,
        interact: bool,
        ended: impl FnOnce(&Expectb),
    ) -> Result<Ending, ExpectbExecutorError> {
        let mut expectb = Expectb::new(io, self.cmds.clone(), options)?;
        if let Some(functions) = functions {
            expectb.set_functions(functions);
        }
        // A script's XTCE holds its parameters' current values, so runs of
        // a script that has one take turns: the lock is held while one
        // runs. Runs of a script with none may go at once.
        let mut held = self.locked();
        let held = match held.take() {
            Some(xtce) => {
                expectb.set_xtce(xtce);
                Some(held)
            }
            None => {
                drop(held);
                None
            }
        };
        let ending = expectb.execute();
        // The XTCE, with its parameters' current values, is kept for the
        // next run
        if let Some(mut held) = held {
            *held = expectb.release_xtce();
        }
        ended(&expectb);
        let ending = ending?;
        // A script that ends with exit doesn't start a session, as in
        // expect(1), where exit comes after interact
        if interact && ending == Ending::Completed {
            expectb.interact()?;
        }
        Ok(ending)
    }

    /// Lock the script's XTCE, even if a run holding it panicked.
    ///
    /// # Returns
    ///
    /// The XTCE, locked.
    fn locked(&self) -> MutexGuard<'_, Option<Box<dyn Xtce>>> {
        self.xtce.lock().unwrap_or_else(|e| e.into_inner())
    }
}
