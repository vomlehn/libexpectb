use crate::matcher::MatchSizing;
use crate::nfa::Program;
use crate::pattern::Pattern;
use crate::send::SendExpr;
use crate::{Expectb, ExpectbExecutorError};
use std::fmt;
use std::io::{stderr, stdout, Write};
use std::rc::Rc;
use std::thread::sleep;
use std::time::Duration;

//#[derive(Debug)]
pub struct Cmds {
    cmds: Vec<Rc<Box<dyn Cmd>>>,
}

impl Cmds {
    pub fn new() -> Cmds {
        Cmds {
            cmds: Vec::<Rc<Box<dyn Cmd>>>::new(),
        }
    }

    pub fn push(&mut self, cmd: Box<dyn Cmd>) {
        self.cmds.push(Rc::new(cmd));
    }

    // Execute a sequence of commands, return true if we should exit from
    // this block of commands
    pub fn execute(
        &self,
        expectb: &mut Expectb,
    ) -> Result<bool, ExpectbExecutorError> {
        let mut exit = Ok(false);

        for cmd in &self.cmds {
            if expectb.verbose() > 0 || crate::debug::debug_enabled() {
                eprintln!("{}", cmd);
            }
            exit = cmd.execute(expectb);
            if exit.is_err() {
                return exit;
            }

            if *exit.as_ref().unwrap() {
                break;
            }
        }

        exit
    }

    pub fn as_slice(&self) -> &[Rc<Box<dyn Cmd>>] {
        self.cmds.as_slice()
    }

    pub fn len(&self) -> usize {
        self.cmds.len()
    }

    /// Work out what the matcher needs for these commands and every
    /// command inside them.
    ///
    /// # Returns
    ///
    /// The sizing.
    pub fn match_sizing(&self) -> MatchSizing {
        let mut sizing = MatchSizing::default();
        for cmd in &self.cmds {
            sizing.combine(&cmd.match_sizing());
        }
        sizing
    }
}

// Commands are written on one line, separated by spaces
impl fmt::Display for Cmds {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut sep = "";

        for cmd in &self.cmds {
            write!(f, "{}{}", sep, cmd)?;
            sep = " ";
        }

        Ok(())
    }
}

// Write a block of commands surrounded by braces
fn fmt_block(f: &mut fmt::Formatter<'_>, cmds: &Cmds) -> fmt::Result {
    match cmds.len() {
        0 => write!(f, "{{}}"),
        _ => write!(f, "{{ {} }}", cmds),
    }
}

// Quote a text string the way it would be written in a script
fn quote_text(string: &str) -> String {
    let mut quoted = String::from("\"");

    for c in string.chars() {
        match c {
            '\r' => quoted.push_str("\\r"),
            '\n' => quoted.push_str("\\n"),
            '\\' => quoted.push_str("\\\\"),
            c => quoted.push(c),
        }
    }

    quoted.push('"');
    quoted
}

impl Clone for Cmds {
    fn clone(&self) -> Self {
        let mut cmds = Vec::<Rc<Box<dyn Cmd>>>::new();
        for cmd in &self.cmds {
            cmds.push(cmd.clone());
        }

        Cmds { cmds: cmds }
    }
}

pub trait Cmd: std::fmt::Display {
    // Execute a command. Return true if we should exit to the
    // next higher level.
    fn execute(
        &self,
        expectb: &mut Expectb,
    ) -> Result<bool, ExpectbExecutorError>;

    /// Work out what the matcher needs for this command and every command
    /// inside it.
    ///
    /// # Returns
    ///
    /// The sizing; nothing, for a command that doesn't match input.
    fn match_sizing(&self) -> MatchSizing {
        MatchSizing::default()
    }
}

/// Work out what the matcher needs for a program.
///
/// # Arguments
///
/// * `prog` - The program
///
/// # Returns
///
/// The sizing.
fn program_sizing(prog: &Program) -> MatchSizing {
    MatchSizing::for_program(prog.insts().len() as u64, prog.horns() as u64)
}

#[derive(Clone, Debug)]
pub struct Break {}

impl Break {
    pub fn new() -> Break {
        Break {}
    }
}

impl fmt::Display for Break {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "break;")
    }
}

impl Cmd for Break {
    fn execute(
        &self,
        _expectb: &mut Expectb,
    ) -> Result<bool, ExpectbExecutorError> {
        return Ok(true);
    }
}

#[derive(Clone, Debug)]
pub enum ExitStatus {
    Success,
    Failure,
}

impl fmt::Display for ExitStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let exit_status = match self {
            ExitStatus::Success => "success",
            ExitStatus::Failure => "failure",
        };
        write!(f, "{}", exit_status)
    }
}

#[derive(Clone, Debug)]
pub struct Exit {
    status: ExitStatus,
}

impl Exit {
    pub fn new(status: ExitStatus) -> Exit {
        Exit { status: status }
    }
}

impl fmt::Display for Exit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "exit {};", self.status)
    }
}

impl Cmd for Exit {
    fn execute(
        &self,
        _expectb: &mut Expectb,
    ) -> Result<bool, ExpectbExecutorError> {
        // FIXME: This should be operating system independent but isn't
        let exit_status = match self.status {
            ExitStatus::Success => 0,
            ExitStatus::Failure => 1,
        };
        std::process::exit(exit_status);
    }
}

/// Wait for input matching a pattern and consume it.
#[derive(Clone, Debug)]
pub struct Expect {
    /// The pattern, as written
    pattern: Pattern,
    /// The pattern compiled
    program: Program,
}

impl Expect {
    /// Make an expect command, compiling its pattern.
    ///
    /// # Arguments
    ///
    /// * `pattern` - The pattern to match
    ///
    /// # Returns
    ///
    /// The command.
    pub fn new(pattern: Pattern) -> Expect {
        let program = Program::compile(&[&pattern]);
        Expect { pattern, program }
    }
}

impl fmt::Display for Expect {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "expect {};", self.pattern)
    }
}

impl Cmd for Expect {
    /// Wait for input matching the pattern and consume it. It is an error
    /// if the input doesn't match or doesn't arrive in time.
    fn execute(
        &self,
        expectb: &mut Expectb,
    ) -> Result<bool, ExpectbExecutorError> {
        let outcome = expectb.run_matcher(&self.program)?;

        match (outcome.winner, outcome.cut_short) {
            (Some(_), _) => Ok(false),
            (None, false) => Err(ExpectbExecutorError::ExpectMismatch(
                self.pattern.to_string(),
                expectb.looked_at(),
            )),
            (None, true) => Err(ExpectbExecutorError::ExpectTimeout(
                self.pattern.to_string(),
                expectb.looked_at(),
            )),
        }
    }

    fn match_sizing(&self) -> MatchSizing {
        program_sizing(&self.program)
    }
}

#[derive(Clone)]
pub struct Loop {
    cmds: Cmds,
}

impl Loop {
    pub fn new(cmds: Cmds) -> Loop {
        Loop { cmds: cmds }
    }
}

impl fmt::Display for Loop {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "loop ")?;
        fmt_block(f, &self.cmds)
    }
}

impl Cmd for Loop {
    fn execute(
        &self,
        expectb: &mut Expectb,
    ) -> Result<bool, ExpectbExecutorError> {
        loop {
            let exit = self.cmds.execute(expectb);
            if exit.is_err() {
                return exit;
            }

            if exit.unwrap() {
                break;
            }
        }
        Ok(false)
    }

    fn match_sizing(&self) -> MatchSizing {
        self.cmds.match_sizing()
    }
}

/// One horn of a match: a pattern, and the commands to execute if it
/// wins.
#[derive(Clone)]
pub struct Try {
    /// The pattern
    pattern: Pattern,
    /// The commands to execute if the pattern wins
    cmds: Cmds,
}

impl fmt::Display for Try {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "try {} ", self.pattern)?;
        fmt_block(f, &self.cmds)
    }
}

impl Try {
    /// Make a try clause.
    ///
    /// # Arguments
    ///
    /// * `pattern` - The pattern
    /// * `cmds`    - The commands to execute if the pattern wins
    ///
    /// # Returns
    ///
    /// The clause.
    pub fn new(pattern: Pattern, cmds: Cmds) -> Try {
        Try { pattern, cmds }
    }
}

/// Wait until every horn is decided, then execute the winner's commands.
#[derive(Clone)]
pub struct Match {
    /// The horns, in order
    tries: Vec<Try>,
    /// The commands to execute if no horn matches, if any
    otherwise: Option<Cmds>,
    /// Every horn's pattern compiled into one program
    program: Program,
}

impl Match {
    /// Make a match command, compiling the patterns of its horns.
    ///
    /// # Arguments
    ///
    /// * `tries`     - The horns, in order
    /// * `otherwise` - The commands to execute if no horn matches, if any
    ///
    /// # Returns
    ///
    /// The command.
    pub fn new(tries: Vec<Try>, otherwise: Option<Cmds>) -> Match {
        let patterns: Vec<&Pattern> =
            tries.iter().map(|t| &t.pattern).collect();
        let program = Program::compile(&patterns);
        Match {
            tries,
            otherwise,
            program,
        }
    }
}

impl fmt::Display for Match {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "match {{")?;

        for one_try in &self.tries {
            write!(f, " {}", one_try)?;
        }

        if let Some(otherwise) = &self.otherwise {
            write!(f, " otherwise ")?;
            fmt_block(f, otherwise)?;
        }

        write!(f, " }}")
    }
}

impl Cmd for Match {
    /// Wait until each try is decided or the command is cut short, then
    /// execute the commands of the try with the longest match. If several
    /// have the same length, the first wins. Every byte that some try
    /// advanced over is consumed. If no try matches, execute the otherwise
    /// commands, if any.
    fn execute(
        &self,
        expectb: &mut Expectb,
    ) -> Result<bool, ExpectbExecutorError> {
        let outcome = expectb.run_matcher(&self.program)?;

        match outcome.winner {
            Some(horn) => self.tries[horn].cmds.execute(expectb),
            None => match &self.otherwise {
                Some(otherwise) => otherwise.execute(expectb),
                None => Ok(false),
            },
        }
    }

    fn match_sizing(&self) -> MatchSizing {
        let mut sizing = program_sizing(&self.program);
        for one_try in &self.tries {
            sizing.combine(&one_try.cmds.match_sizing());
        }
        if let Some(otherwise) = &self.otherwise {
            sizing.combine(&otherwise.match_sizing());
        }
        sizing
    }
}

// Print a string with no automatic trailing newline
#[derive(Clone, Debug)]
pub struct Print {
    string: String,
}

impl Print {
    pub fn new(string: String) -> Print {
        Print { string: string }
    }
}

impl fmt::Display for Print {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "print {};", quote_text(&self.string))
    }
}

impl Cmd for Print {
    fn execute(
        &self,
        _expectb: &mut Expectb,
    ) -> Result<bool, ExpectbExecutorError> {
        print!("{}", self.string);
        stdout().flush()?;
        return Ok(false);
    }
}

// Print a string with automatic trailing newline
#[derive(Clone, Debug)]
pub struct Println {
    string: String,
}

impl Println {
    pub fn new(string: String) -> Println {
        Println { string: string }
    }
}

impl fmt::Display for Println {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "println {};", quote_text(&self.string))
    }
}

impl Cmd for Println {
    fn execute(
        &self,
        _expectb: &mut Expectb,
    ) -> Result<bool, ExpectbExecutorError> {
        println!("{}", self.string);
        stdout().flush()?;
        return Ok(false);
    }
}

// Print a string on stderr with no automatic trailing newline
#[derive(Clone, Debug)]
pub struct Eprint {
    string: String,
}

impl Eprint {
    pub fn new(string: String) -> Eprint {
        Eprint { string: string }
    }
}

impl fmt::Display for Eprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "eprint {};", quote_text(&self.string))
    }
}

impl Cmd for Eprint {
    fn execute(
        &self,
        _expectb: &mut Expectb,
    ) -> Result<bool, ExpectbExecutorError> {
        eprint!("{}", self.string);
        stderr().flush()?;
        return Ok(false);
    }
}

// Print a string on stderr with automatic trailing newline
#[derive(Clone, Debug)]
pub struct Eprintln {
    string: String,
}

impl Eprintln {
    pub fn new(string: String) -> Eprintln {
        Eprintln { string: string }
    }
}

impl fmt::Display for Eprintln {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "eprintln {};", quote_text(&self.string))
    }
}

impl Cmd for Eprintln {
    fn execute(
        &self,
        _expectb: &mut Expectb,
    ) -> Result<bool, ExpectbExecutorError> {
        eprintln!("{}", self.string);
        stderr().flush()?;
        return Ok(false);
    }
}

#[derive(Clone, Debug)]
pub struct Send {
    expr: SendExpr,
}

impl Send {
    pub fn new(expr: SendExpr) -> Send {
        Send { expr: expr }
    }
}

impl fmt::Display for Send {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "send {};", self.expr)
    }
}

impl Cmd for Send {
    fn execute(
        &self,
        expectb: &mut Expectb,
    ) -> Result<bool, ExpectbExecutorError> {
        let size = self.expr.write(expectb)?;

        if size != self.expr.bytes.len() {
            return Err(ExpectbExecutorError::IoSizeError(
                self.expr.bytes.len(),
                size,
            ));
        }

        Ok(false)
    }
}

#[derive(Clone, Debug)]
pub struct Sleep {
    duration: Duration,
}

impl Sleep {
    pub fn new(duration: f64) -> Sleep {
        Sleep {
            duration: Duration::from_secs_f64(duration),
        }
    }
}

impl fmt::Display for Sleep {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "sleep {};", Duration::as_secs_f64(&self.duration))
    }
}

impl Cmd for Sleep {
    fn execute(
        &self,
        _expectb: &mut Expectb,
    ) -> Result<bool, ExpectbExecutorError> {
        sleep(self.duration);
        return Ok(false);
    }
}
