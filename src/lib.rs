//! Top level libexpectb command definitions

use crate::io::Io;
use crate::cmd::{Cmd, Cmds};
use nix::sys::time::TimeSpec;
use thiserror::Error;

pub mod buffer;
pub mod cmd;
pub mod expect;
pub mod io;
pub mod send;
pub mod socket;

// Root structure for libexpect
pub struct Expectb {
    _max_buffer:     Option<usize>,
    _max_retries:    Option<u32>,
    _timeout:        Option<TimeSpec>,
    _verbose:        u8,
    io:             Box<dyn Io>,
    cmds:           Cmds,
}

impl Expectb {
    pub fn new(max_buffer: Option<usize>, max_retries: Option<u32>,
        timeout: Option<TimeSpec>, verbose: u8, io: Box<dyn Io>, cmds: Cmds)->
        Expectb {
        Expectb {
            _max_buffer:     max_buffer,
            _max_retries:    max_retries,
            _timeout:        timeout,
            _verbose:        verbose,
            io:             io,
            cmds:           cmds,
        }
    }

    pub fn execute(&mut self)->Result<(), ExpectbExecutorError> {
        let cmds = self.cmds.clone();
        match cmds.execute(self) {
            Err(e)=>Err(e),
            Ok(_)=>Ok(()),
        }
    }

    pub fn push(&mut self, cmd: Box<dyn Cmd>) {
        self.cmds.push(cmd);
    }
}

#[derive(Error, Debug)]
pub enum ExpectbExecutorError {
	#[error("unknown error")]
	Unknown,
    #[error("Network socket type '{0}' is unknown")]
    UnknownSocketType(String),
    #[error("Network protocol '{0}' is unknown")]
    UnknownProtocol(String),
    #[error("Network address family '{0}' is unknown")]
    UnknownAddressFamily(String),
    #[error("Too few addresses supplied")]
    TooFewAddresses,
    #[error("Too many addresses supplied")]
    TooManyAddresses,
    #[error("Unable to create stream")]
    StreamCreateFailed,
    #[error("Unable to create local socket")]
    LocalSocketCreateFailed,
    #[error("Unable to create remote socket")]
    RemoteSocketCreateFailed,
    #[error("Expected I/O size of {0} but found {1}")]
    IoSizeError(usize, usize),
    #[error("lookup error: {0}")]
    DnsLookupError(String),
    #[error("I/O error")]
    IoError(#[from] std::io::Error),
}

/*
#[derive(Error, Debug)]
pub struct MyError {
    msg: String,
    #[source]
    source: std::io::Error,
}
*/

#[cfg(test)]
mod tests {
    use crate::expect::{ExpectAtom, ExpectExpr};
    use crate::send::SendExpr;
    use crate::cmd::{Break, Cmds, Exit, ExitStatus, Expect,
        Loop, Match, MatchAtom, Print, Println, Send};

    #[test]
    fn test_printing() {
        println!("Testing println and print");

        let mut cmds = Cmds::new();
        cmds.push(Box::new(Println::new("This is from println")));
        cmds.push(Box::new(Print::new("This ")));
        cmds.push(Box::new(Print::new("is from print\n")));

        cmds.execute();
    }


    #[test]
    #[ignore]                   // Not possible to test in test framework
    fn test_exit_failure() {
        println!("Exit with failure status");

        let mut cmds = Cmds::new();
        cmds.push(Box::new(Exit::new(ExitStatus::Failure)));

        cmds.execute();
    }

    #[test]
    #[ignore]                   // Not possible to test in test framework
    fn test_exit_success() {
        println!("Exit with success status");

        let mut cmds = Cmds::new();
        cmds.push(Box::new(Exit::new(ExitStatus::Success)));

        cmds.execute();
    }

    #[test]
    fn test_loop_break() {
        println!("Exit with success status");

        let mut loop_cmds = Cmds::new();
        loop_cmds.push(Box::new(Println::new("Before break")));
        loop_cmds.push(Box::new(Break::new()));
        loop_cmds.push(Box::new(Println::new("Should not see this")));

        let mut cmds = Cmds::new();
        cmds.push(Box::new(Println::new("Before loop")));
        cmds.push(Box::new(Loop::new(loop_cmds)));
        cmds.push(Box::new(Println::new("After loop")));

        cmds.execute();
    }

    fn match_setup()->Cmds {
        let mut cmds = Cmds::new();
        cmds.push(Box::new(Println::new("Before match")));

        let mut expect_expr1 = ExpectExpr::new();
        expect_expr1.push(ExpectAtom::new(0x00, 0xff));
        let mut match_cmds1 = Cmds::new();
        match_cmds1.push(Box::new(Println::new("Match case 1")));
        let mut match_atom1 = MatchAtom::new(expect_expr1, match_cmds1);
        let mut match_cmd = Match::new();
        match_cmd.push(match_atom1);
        cmds.push(Box::new(match_cmd));

        let mut expect_expr2 = ExpectExpr::new();
        expect_expr2.push(ExpectAtom::new(0x0a, 0x0f));
        let mut match_cmds2 = Cmds::new();
        match_cmds2.push(Box::new(Println::new("Match case 2")));
        let mut match_atom2 = MatchAtom::new(expect_expr2, match_cmds2);
        let mut match_cmd = Match::new();
        match_cmd.push(match_atom2);
        cmds.push(Box::new(match_cmd));

        cmds
    }

    #[test]
    fn test_match_first() {
        println!("Test match first");

        let cmds = match_setup();

        cmds.execute();
    }

    #[test]
    fn test_expect() {
        unimplemented!();
    }

    #[test]
    fn test_send() {
        unimplemented!();
    }
}
