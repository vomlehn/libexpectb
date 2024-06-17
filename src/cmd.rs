use crate::expect::ExpectExpr;
use crate::{Expectb, ExpectbExecutorError};
use crate::send::SendExpr;
use std::fmt;
use std::io::{stdout, Write};
use std::rc::Rc;
use std::thread::sleep;
use std::time::Duration;

//#[derive(Debug)]
pub struct Cmds {
	cmds:	Vec<Rc<Box<dyn Cmd>>>,
}

impl Cmds {
	pub fn new()->Cmds {
		Cmds {
			cmds:	Vec::<Rc<Box<dyn Cmd>>>::new(),
		}
	}

    pub fn push(&mut self, cmd: Box<dyn Cmd>) {
        self.cmds.push(Rc::new(cmd));
    }

    // Execute a sequence of commands, return true if we should exit from
    // this block of commands
	pub fn execute (&self, expectb: &mut Expectb)->
        Result<bool, ExpectbExecutorError> {
        let mut exit = Ok(false);

		for cmd in &self.cmds {
            println!("{}", cmd);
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

    pub fn as_slice(&self)->&[Rc<Box<dyn Cmd>>] {
        self.cmds.as_slice()
    }

    pub fn len(&self)->usize {
        self.cmds.len()
    }
}

impl fmt::Display for Cmds {
    fn fmt(&self, f: &mut fmt::Formatter<'_>)->fmt::Result {
		for cmd in &self.cmds {
            if let Err(e) = write!(f, "{}", cmd) {
                return Err(e);
            }
        }

        Ok(())
    }
}

impl Clone for Cmds {
    fn clone(&self)->Self {
		let mut cmds = Vec::<Rc<Box<dyn Cmd>>>::new();
        for cmd in &self.cmds {
            cmds.push(cmd.clone());
        }

        Cmds {
            cmds:   cmds,
        }
    }
}

pub trait Cmd: std::fmt::Display {
    // Execute a command. Return true if we should exit to the
    // next higher level.
	fn execute(&self, expectb: &mut Expectb)->
        Result<bool, ExpectbExecutorError>;
}

#[derive(Clone, Debug)]
pub struct Break {
}

impl Break {
    pub fn new()->Break {
        Break {
        }
    }
}

impl fmt::Display for Break {
    fn fmt(&self, f: &mut fmt::Formatter<'_>)->fmt::Result {
        write!(f, "break")
    }
}

impl Cmd for Break {
	fn execute(&self, _expectb: &mut Expectb)->
        Result<bool, ExpectbExecutorError> {
        println!("break");
		return Ok(true);
	}
}

#[derive(Clone, Debug)]
pub enum ExitStatus {
	Success,
	Failure,
}

impl fmt::Display for ExitStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>)->fmt::Result {
        let exit_status = match self {
            ExitStatus::Success=>"success",
            ExitStatus::Failure=>"failure",
        };
        write!(f, "{}", exit_status)
    }
}

#[derive(Clone, Debug)]
pub struct Exit {
	status:	ExitStatus,
}

impl Exit {
	pub fn new(status: ExitStatus)->Exit {
		Exit {
			status:	status,
		}
	}
}

impl fmt::Display for Exit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>)->fmt::Result {
        write!(f, "exit {}", self.status)
    }
}

impl Cmd for Exit {
	fn execute(&self, _expectb: &mut Expectb)->
        Result<bool, ExpectbExecutorError> {
		// FIXME: This should be operating system independent but isn't
		let exit_status = match self.status {
			ExitStatus::Success=>0,
			ExitStatus::Failure=>1,
		};
		std::process::exit(exit_status);
	}
}

#[derive(Clone, Debug)]
pub struct Expect {
	expr:	ExpectExpr,
}

impl Expect {
	pub fn new(expr: ExpectExpr)->Expect {
		Expect {
			expr:	expr,
		}
	}
}

impl fmt::Display for Expect {
    fn fmt(&self, f: &mut fmt::Formatter<'_>)->fmt::Result {
        write!(f, "expect {}", self.expr)
    }
}

impl Cmd for Expect {
	fn execute(&self, _expectb: &mut Expectb)->
        Result<bool, ExpectbExecutorError> {
		return Ok(false);
	}
}

#[derive(Clone)]
pub struct Loop {
	cmds:	Cmds,
}

impl Loop {
	pub fn new(cmds: Cmds)->Loop {
		Loop {
			cmds:	cmds,
		}
	}
}

impl fmt::Display for Loop {
    fn fmt(&self, f: &mut fmt::Formatter<'_>)->fmt::Result {
        // FIXME: fix this up
        write!(f, "loop TBD", )
    }
}

impl Cmd for Loop {
	fn execute(&self, expectb: &mut Expectb)->
        Result<bool, ExpectbExecutorError> {
        println!("loop");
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
    expr:   ExpectExpr,
    cmds:   Cmds,
}

impl fmt::Display for Try {
    fn fmt(&self, f: &mut fmt::Formatter<'_>)->fmt::Result {
        // FIXME: fix this up
        write!(f, "try TBD", )
    }
}

impl Try {
    pub fn new(expr: ExpectExpr, cmds: Cmds)->Try {
        Try {
            expr:   expr,
            cmds:   cmds,
        }
    }
}

// Process a list of Trys.
#[derive(Clone)]
pub struct Match {
	tries:	    Vec<Try>,
    otherwise:  Option<Cmds>,
}

impl Match {
	pub fn new(tries: Vec<Try>, otherwise: Option<Cmds>)->Match {
		Match {
			tries:	    tries,
            otherwise:  otherwise,
		}
	}

    pub fn push(&mut self, try_clause: Try)->&Match {
println!("Pushing Try");
        self.tries.push(try_clause);
        self
    }
}

impl fmt::Display for Match {
    fn fmt(&self, f: &mut fmt::Formatter<'_>)->fmt::Result {
        // FIXME: fix this up
        write!(f, "match TBD", )
    }
}

impl Cmd for Match {
    // FIXME: this should really return Result<bool, ExpectbExecutorError>
    fn execute(&self, expectb: &mut Expectb)->
        Result<bool, ExpectbExecutorError> {
        println!("match");
        let mut exit = Ok(false);
        let mut cmds = None;
        let mut matched_len = 0;

        for one_try in &self.tries {
println!("doing match atom");
            let this_len = one_try.expr.match_len()?;

            if this_len > matched_len {
                cmds = Some(&one_try.cmds);
                matched_len = this_len;
            }
        }
        
        if cmds.is_some() {
            exit = cmds.unwrap().execute(expectb);
        } else if self.otherwise.is_some() {
            exit = self.otherwise.as_ref().unwrap().execute(expectb);
        }

        exit
    }
}

// Print a string with no automatic trailing newline
#[derive(Clone, Debug)]
pub struct Print {
	string: String,
}

impl Print {
	pub fn new(string: String)->Print {
		Print {
			string: string,
		}
	}
}

impl fmt::Display for Print {
    fn fmt(&self, f: &mut fmt::Formatter<'_>)->fmt::Result {
        // FIXME: fix this up
        write!(f, "print {}", self.string)
    }
}

impl Cmd for Print {
	fn execute(&self, _expectb: &mut Expectb)->
            Result<bool, ExpectbExecutorError> {
        // FIXME: use escape characters where needed
		print!("print \"{}\"", self.string);
        stdout().flush().unwrap();
		return Ok(false);
	}
}

// Print a string with automatic trailing newline
#[derive(Clone, Debug)]
pub struct Println {
	string:	String,
}

impl Println {
	pub fn new(string: String)->Println {
		Println {
			string: string,
		}
	}
}

impl fmt::Display for Println {
    fn fmt(&self, f: &mut fmt::Formatter<'_>)->fmt::Result {
        // FIXME: fix this up
        write!(f, "println {}", self.string)
    }
}

impl Cmd for Println {
	fn execute(&self, _expectb: &mut Expectb)->
        Result<bool, ExpectbExecutorError> {
        // FIXME: use escape characters where needed
		print!("print \"{}\"", self.string);
        stdout().flush().unwrap();
		return Ok(false);
	}
}

#[derive(Clone, Debug)]
pub struct Send {
	expr:	SendExpr,
}

impl Send {
	pub fn new(expr: SendExpr)->Send {
		Send {
			expr:	expr,
		}
	}
}

impl fmt::Display for Send {
    fn fmt(&self, f: &mut fmt::Formatter<'_>)->fmt::Result {
        // FIXME: fix this up
        write!(f, "send {}", self.expr)
    }
}

impl Cmd for Send {
	fn execute(&self, expectb: &mut Expectb)->
        Result<bool, ExpectbExecutorError> {
        let size = self.expr.write(expectb)?;

        if size != self.expr.bytes.len() {
            return Err(ExpectbExecutorError::IoSizeError(self.expr.bytes.len(),
                size));
        }

        Ok(false)
	}
}

#[derive(Clone, Debug)]
pub struct Sleep {
    duration:   Duration,
}

impl Sleep {
    pub fn new(duration: f64)->Sleep {
        Sleep {
            duration:   Duration::from_secs_f64(duration),
        }
    }
}

impl fmt::Display for Sleep {
    fn fmt(&self, f: &mut fmt::Formatter<'_>)->fmt::Result {
        write!(f, "sleep {}",
            Duration::as_secs_f64(&self.duration))
    }
}

impl Cmd for Sleep {
    fn execute(&self, _expectb: &mut Expectb)->
        Result<bool, ExpectbExecutorError> {
        sleep(self.duration);
        return Ok(false);
    }
}
