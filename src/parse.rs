//! Parsing a script: turning its text into commands, with the memory the
//! matcher needs worked out as it is parsed.

use crate::budget::Budget;
use crate::cmd::Cmds;
use crate::functions::Functions;
use crate::lexer::Lexer;
use crate::parser;
use crate::parser_error::ParserError;
pub use crate::resolve::Recursion;
use crate::resolve::Resolver;
use crate::syntax_error;
use crate::value::Value;
use std::cell::RefCell;
use thiserror::Error;

/// The most memory the matcher may use, unless a program says otherwise:
/// the default of expectb's --max-match-memory
pub const DEFAULT_MAX_MATCH_MEMORY: u64 = 64 * 1024;

/// Where in a script an error is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Place {
    /// The line, from 1
    pub line: usize,
    /// The column, in characters, from 1, or 0 where only the line is
    /// known
    pub column: usize,
}

/// Why a script couldn't be compiled.
#[derive(Debug, Error)]
pub enum CompileError {
    /// The script has a syntax error, found by the grammar, at a place
    #[error("Parse error: {0}")]
    Parse(String, Place),
    /// The script has an error found while its commands were built
    #[error("ParserError: {0}")]
    Parser(#[from] ParserError),
    /// The script's matching commands need more memory than allowed; the
    /// message gives the amount needed, and the place the line of the
    /// command that needs the most
    #[error("{0}")]
    MatchMemory(String, Place),
    /// A name is used where it isn't bound, a call is wrong, or a capture
    /// has no limit; the message gives each, with its line, and the place
    /// is the first's
    #[error("{0}")]
    Resolve(String, Place),
    /// A name in the variable list isn't a name a script could use
    #[error("variable list: \"{0}\" isn't a name")]
    BadVariable(String),
}

impl CompileError {
    /// Give where in the script the error is.
    ///
    /// # Returns
    ///
    /// The place, or None for an error that isn't at one place in the
    /// script, as a bad variable isn't.
    pub fn place(&self) -> Option<Place> {
        match self {
            CompileError::Parse(_, place)
            | CompileError::MatchMemory(_, place)
            | CompileError::Resolve(_, place) => Some(*place),
            CompileError::Parser(_) | CompileError::BadVariable(_) => None,
        }
    }
}

/// Compile a script, with the default limit on the matcher's memory.
///
/// # Arguments
///
/// * `input` - The text of the script
///
/// # Returns
///
/// The commands.
///
/// # Errors
///
/// Returns an error if the script doesn't parse or needs too much memory.
pub fn compile(input: &str) -> Result<Cmds, CompileError> {
    compile_with_limit(input, Some(DEFAULT_MAX_MATCH_MEMORY))
        .map(|(cmds, _)| cmds)
}

/// Compile a script. The memory each expect and match needs is worked
/// out as it is parsed, and they are only compiled while the script fits
/// the limit.
///
/// # Arguments
///
/// * `input` - The text of the script
/// * `limit` - The most bytes the matcher may use, or None for no limit
///
/// # Returns
///
/// The commands, and the budget, which holds the memory they need.
///
/// # Errors
///
/// Returns a parse error, or `MatchMemory`, giving the memory the whole
/// script needs, if that is more than the limit.
pub fn compile_with_limit(
    input: &str,
    limit: Option<u64>,
) -> Result<(Cmds, Budget), CompileError> {
    let options = CompileOptions {
        max_match_memory: limit,
        ..CompileOptions::default()
    };
    compile_with(input, &options, &Functions::builtin(), &[])
        .map(|compiled| (compiled.cmds, compiled.budget))
}

/// How to compile a script.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CompileOptions {
    /// The most bytes the matcher may use, or None for no limit
    pub max_match_memory: Option<u64>,
    /// What to do when a procedure calls itself, directly or through
    /// others: an error, by default
    pub recursion: Recursion,
}

impl Default for CompileOptions {
    /// Give the defaults: expectb's limit on the matcher's memory, and
    /// recursion an error.
    fn default() -> CompileOptions {
        CompileOptions {
            max_match_memory: Some(DEFAULT_MAX_MATCH_MEMORY),
            recursion: Recursion::Error,
        }
    }
}

/// A compiled script.
pub struct Compiled {
    /// The commands
    pub cmds: Cmds,
    /// The memory the matcher needs for them
    pub budget: Budget,
    /// The warnings, each with its line, such as of a name overriding
    /// another when the options say to warn
    pub warnings: Vec<String>,
}

/// Compile a script, with options, that may start with variables already
/// set, as a program gives them: each is a name the script uses with a
/// `$` in front, and a Value, the same as a variable the script sets
/// itself holds. They are in a block around the script's own, and are
/// read-only: the script may neither change one nor bind its name again.
///
/// # Arguments
///
/// * `input`     - The text of the script
/// * `options`   - How to compile it
/// * `variables` - Each variable's name, with or without its `$`, and its
///                 value
///
/// # Returns
///
/// The compiled script.
///
/// # Errors
///
/// Returns `BadVariable` for a name that isn't one, or what
/// compile_with_limit() returns; overriding a name is a `Resolve` error
/// if the options say so.
pub fn compile_with_options(
    input: &str,
    options: &CompileOptions,
    variables: &[(&str, Value)],
) -> Result<Compiled, CompileError> {
    compile_with(input, options, &Functions::builtin(), variables)
}

/// Check that a variable's name is one a script could use, and give it
/// without its `$`.
///
/// # Arguments
///
/// * `name` - The name, with or without its `$`
///
/// # Returns
///
/// The name without its `$`.
///
/// # Errors
///
/// Returns `BadVariable` if it isn't a name.
fn variable_name(name: &str) -> Result<&str, CompileError> {
    let bare = name.strip_prefix('$').unwrap_or(name);
    let mut chars = bare.chars();
    let first_ok = matches!(chars.next(), Some('a'..='z' | 'A'..='Z' | '_'));
    match first_ok && chars.all(|c| c.is_ascii_alphanumeric() || c == '_') {
        true => Ok(bare),
        false => Err(CompileError::BadVariable(name.to_string())),
    }
}

/// Compile a script that may call functions of a program's own, which
/// must be in the table it is run with, too.
///
/// # Arguments
///
/// * `input`     - The text of the script
/// * `options`   - How to compile it
/// * `functions` - The functions the script may call
/// * `variables` - The variables it starts with, as for
///                 compile_with_options()
///
/// # Returns
///
/// The compiled script.
///
/// # Errors
///
/// Returns `BadVariable`; a parse error; `Resolve`, for names, calls and
/// captures that are wrong; or `MatchMemory`.
pub fn compile_with(
    input: &str,
    options: &CompileOptions,
    functions: &Functions,
    variables: &[(&str, Value)],
) -> Result<Compiled, CompileError> {
    compile_with_xtce(input, options, functions, variables, None)
}

/// Compile a script that may name XTCE parameters and containers, as
/// compile_with() does, looking its `${...}` names up in an XTCE. The
/// script is then run with the same XTCE, given with
/// Expectb::set_xtce().
///
/// # Arguments
///
/// * `input`     - The text of the script
/// * `options`   - How it is compiled
/// * `functions` - The functions it may call
/// * `variables` - The variables it starts with
/// * `xtce`      - The XTCE its names come from, or None for none, so
///                 that naming one is an error
///
/// # Returns
///
/// The compiled script.
///
/// # Errors
///
/// As compile_with(), and `Resolve` for an XTCE name the XTCE doesn't
/// have.
pub fn compile_with_xtce(
    input: &str,
    options: &CompileOptions,
    functions: &Functions,
    variables: &[(&str, Value)],
    xtce: Option<&dyn crate::xtce::Xtce>,
) -> Result<Compiled, CompileError> {
    let mut checked = Vec::with_capacity(variables.len());
    for (name, value) in variables {
        checked.push((variable_name(name)?, value.clone()));
    }
    let lexer = Lexer::new(input);
    let budget = RefCell::new(Budget::new(options.max_match_memory));
    budget.borrow_mut().set_constants(&checked);

    let parser = parser::ProgramParser::new();
    let cmds = match parser.parse(&budget, lexer) {
        Err(e) => {
            return Err(CompileError::Parse(
                syntax_error::message(&e),
                syntax_error::place(&e),
            ))
        }
        Ok(Err(e)) => return Err(CompileError::Parser(e)),
        Ok(Ok(cmds)) => cmds,
    };
    let mut cmds = cmds;
    let resolver = resolve_settled(
        &mut cmds,
        functions,
        xtce,
        options.recursion,
        &checked,
    );
    cmds.set_match_limit(options.max_match_memory);
    if !resolver.errors().is_empty() {
        let line = resolver.first_error_line().unwrap_or(0);
        return Err(CompileError::Resolve(
            resolver.errors().join("\n"),
            Place { line, column: 0 },
        ));
    }

    let budget = budget.into_inner();
    if !budget.fits() {
        let line = budget.largest_line().unwrap_or(0);
        return Err(CompileError::MatchMemory(
            budget.over_message(),
            Place { line, column: 0 },
        ));
    }
    Ok(Compiled {
        cmds,
        budget,
        warnings: resolver.warnings().to_vec(),
    })
}

/// The most passes resolving a script takes for its sizes to settle,
/// before the sizes still growing are taken to have no limit
const MAX_PASSES: usize = 8;

/// Resolve a script until the sizes of its names settle. An assignment
/// may widen a name that something before it has used, as in a loop,
/// and the use must be sized for the widest, so each pass starts every
/// name at the size the pass before found. A name that is still growing
/// after MAX_PASSES, such as one a loop joins more to each time, has no
/// limit.
///
/// # Arguments
///
/// * `cmds`      - The script
/// * `functions` - The functions it may call
/// * `xtce`      - The XTCE its names come from, if any
/// * `recursion` - What to do when a procedure calls itself
/// * `variables` - The variables given to it
///
/// # Returns
///
/// The resolver of the last pass, with its errors and warnings.
fn resolve_settled<'f>(
    cmds: &mut Cmds,
    functions: &'f Functions,
    xtce: Option<&'f dyn crate::xtce::Xtce>,
    recursion: Recursion,
    variables: &[(&str, Value)],
) -> Resolver<'f> {
    let mut floor = Vec::new();
    for pass in 0.. {
        let mut resolver = Resolver::new(functions)
            .with_recursion(recursion)
            .with_floor(floor.clone())
            .with_xtce(xtce);
        cmds.resolve_script(&mut resolver, variables);
        let lens = resolver.slot_lens();
        if lens == floor || !resolver.errors().is_empty() {
            return resolver;
        }
        floor = match pass + 1 >= MAX_PASSES {
            // Whatever still grows has no limit; one more pass sizes the
            // rest with that
            true => lens
                .iter()
                .zip(floor.iter().chain(std::iter::repeat(&None)))
                .map(|(now, before)| (now == before).then_some(*now).flatten())
                .collect(),
            false => lens,
        };
    }
    unreachable!("internal error: resolving never settled")
}
