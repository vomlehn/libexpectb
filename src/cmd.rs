use crate::expect::{ExpectExpr, MatchResult};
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

#[derive(Clone, Debug)]
pub struct Expect {
    expr: ExpectExpr,
}

impl Expect {
    pub fn new(expr: ExpectExpr) -> Expect {
        Expect { expr: expr }
    }
}

impl fmt::Display for Expect {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "expect {};", self.expr)
    }
}

impl Cmd for Expect {
    // Wait for input matching the expression and consume it. It is an error
    // if the input doesn't match or doesn't arrive in time.
    fn execute(
        &self,
        expectb: &mut Expectb,
    ) -> Result<bool, ExpectbExecutorError> {
        expectb.read_until(|input| {
            self.expr.match_len(input) != MatchResult::NeedMore
        })?;

        match self.expr.match_len(expectb.input()) {
            MatchResult::Match(len) => {
                expectb.consume(len);
                Ok(false)
            }
            MatchResult::NoMatch => Err(ExpectbExecutorError::ExpectMismatch(
                self.expr.to_hex_string(),
                expectb.input().to_vec(),
            )),
            MatchResult::NeedMore => Err(ExpectbExecutorError::ExpectTimeout(
                self.expr.to_hex_string(),
                expectb.input().to_vec(),
            )),
        }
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
}

// Holds an ExpectExpr and a list of commands to be executed
// if it's true
#[derive(Clone)]
pub struct Try {
    expr: ExpectExpr,
    cmds: Cmds,
}

impl fmt::Display for Try {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "try {} ", self.expr)?;
        fmt_block(f, &self.cmds)
    }
}

impl Try {
    pub fn new(expr: ExpectExpr, cmds: Cmds) -> Try {
        Try {
            expr: expr,
            cmds: cmds,
        }
    }
}

// Process a list of Trys.
#[derive(Clone)]
pub struct Match {
    tries: Vec<Try>,
    otherwise: Option<Cmds>,
}

impl Match {
    pub fn new(tries: Vec<Try>, otherwise: Option<Cmds>) -> Match {
        Match {
            tries: tries,
            otherwise: otherwise,
        }
    }

    pub fn push(&mut self, try_clause: Try) -> &Match {
        self.tries.push(try_clause);
        self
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
    // Wait until each try either matches or can't match, then execute the
    // commands of the try with the longest match, consuming the matched input.
    // If several have the same length, the first wins. If no try matches when
    // the input times out, execute the otherwise commands, if any.
    fn execute(
        &self,
        expectb: &mut Expectb,
    ) -> Result<bool, ExpectbExecutorError> {
        expectb.read_until(|input| {
            self.tries
                .iter()
                .all(|t| t.expr.match_len(input) != MatchResult::NeedMore)
        })?;

        let mut best: Option<(usize, &Try)> = None;

        for one_try in &self.tries {
            if let MatchResult::Match(len) =
                one_try.expr.match_len(expectb.input())
            {
                if best.is_none() || len > best.unwrap().0 {
                    best = Some((len, one_try));
                }
            }
        }

        match best {
            Some((len, one_try)) => {
                expectb.consume(len);
                one_try.cmds.execute(expectb)
            }
            None => match &self.otherwise {
                Some(otherwise) => otherwise.execute(expectb),
                None => Ok(false),
            },
        }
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
