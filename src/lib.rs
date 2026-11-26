//! Top level libexpectb command definitions

use crate::cmd::{Cmd, Cmds};
use crate::io::Io;
use nix::sys::time::TimeSpec;
use std::time::{Duration, Instant};
use thiserror::Error;

pub mod buffer;
pub mod cmd;
pub mod debug;
pub mod expect;
pub mod io;
pub mod send;
pub mod socket;

// Maximum number of bytes requested by a single read
const READ_SIZE: usize = 4096;

// Root structure for libexpect
//
// * max_buffer     Maximum number of bytes of unmatched input to hold, or
//                  None for no limit
//
// * max_retries    Maximum number of reads a single expect or match command
//                  may issue, or None for no limit
//
// * timeout        Maximum time a single expect or match command waits for
//                  input, or None to wait forever
//
// * verbose        If non-zero, print each command on stderr as it is executed
//
// * input          Data that has been read but not yet matched
pub struct Expectb {
    max_buffer: Option<usize>,
    max_retries: Option<u32>,
    timeout: Option<TimeSpec>,
    verbose: u8,
    io: Box<dyn Io>,
    cmds: Cmds,
    input: Vec<u8>,
}

impl Expectb {
    pub fn new(
        max_buffer: Option<usize>,
        max_retries: Option<u32>,
        timeout: Option<TimeSpec>,
        verbose: u8,
        io: Box<dyn Io>,
        cmds: Cmds,
    ) -> Expectb {
        Expectb {
            max_buffer: max_buffer,
            max_retries: max_retries,
            timeout: timeout,
            verbose: verbose,
            io: io,
            cmds: cmds,
            input: Vec::<u8>::new(),
        }
    }

    pub fn execute(&mut self) -> Result<(), ExpectbExecutorError> {
        let cmds = self.cmds.clone();
        match cmds.execute(self) {
            Err(e) => Err(e),
            Ok(_) => Ok(()),
        }
    }

    pub fn push(&mut self, cmd: Box<dyn Cmd>) {
        self.cmds.push(cmd);
    }

    // Read input until done() returns true for the unmatched input, the
    // timeout expires, the maximum number of reads has been issued or the
    // input ends. It is an error for the unmatched input to grow past
    // max_buffer bytes.
    //
    // Returns Ok(true) if done() returned true, Ok(false) if we gave up.
    pub(crate) fn read_until<F>(
        &mut self,
        done: F,
    ) -> Result<bool, ExpectbExecutorError>
    where
        F: Fn(&[u8]) -> bool,
    {
        let deadline = self.timeout.map(|t| Instant::now() + Duration::from(t));
        let mut reads = 0;
        let mut buf = [0u8; READ_SIZE];

        loop {
            if done(&self.input) {
                return Ok(true);
            }

            if let Some(max_retries) = self.max_retries {
                if reads >= max_retries {
                    return Ok(false);
                }
            }

            let timeout = match deadline {
                None => None,
                Some(deadline) => {
                    let now = Instant::now();
                    if now >= deadline {
                        return Ok(false);
                    }
                    Some(deadline - now)
                }
            };

            reads += 1;
            match self.io.read(&mut buf, timeout)? {
                None | Some(0) => return Ok(false), // Timeout or end of input
                Some(size) => self.input.extend_from_slice(&buf[..size]),
            }

            if let Some(max_buffer) = self.max_buffer {
                if self.input.len() > max_buffer {
                    return Err(ExpectbExecutorError::InputBufferFull(
                        max_buffer,
                        self.input.clone(),
                    ));
                }
            }
        }
    }

    // Remove len bytes of matched data from the start of the input
    pub(crate) fn consume(&mut self, len: usize) {
        self.input.drain(..len);
    }

    // Data that has been read but not yet matched
    pub fn input(&self) -> &[u8] {
        &self.input
    }

    pub fn verbose(&self) -> u8 {
        self.verbose
    }
}

// Return bytes as hex, the way they would be written in a script
pub(crate) fn hex_string(bytes: &[u8]) -> String {
    let bytes: Vec<String> =
        bytes.iter().map(|byte| format!("{:02x}", byte)).collect();
    format!("[{}]", bytes.join(" "))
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
    #[error("Socket flag '{0}' is unknown")]
    UnknownSocketFlag(String),
    #[error("No addresses found for stream socket")]
    StreamCreateFailed,
    #[error("No addresses found for local socket")]
    LocalSocketCreateFailed,
    #[error("No addresses found for remote socket")]
    RemoteSocketCreateFailed,
    #[error("Unable to connect to {0}: {1}")]
    ConnectFailed(std::net::SocketAddr, #[source] std::io::Error),
    #[error("Unable to listen on {0}: {1}")]
    ListenFailed(std::net::SocketAddr, #[source] std::io::Error),
    #[error("Unable to bind local socket to {0}: {1}")]
    BindFailed(std::net::SocketAddr, #[source] std::io::Error),
    #[error("Expected I/O size of {0} but found {1}")]
    IoSizeError(usize, usize),
    #[error("Expected {0} but received {}", hex_string(.1))]
    ExpectMismatch(String, Vec<u8>),
    #[error("Timed out waiting for {0}, received {}", hex_string(.1))]
    ExpectTimeout(String, Vec<u8>),
    #[error("Unmatched input grew past the maximum of {0} bytes, received {}", hex_string(.1))]
    InputBufferFull(usize, Vec<u8>),
    #[error("Unable to look up \"{0}\": {1}")]
    DnsLookupError(String, #[source] std::io::Error),
    #[error("I/O error: {0}")]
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
    use crate::cmd::{
        Break, Cmd, Cmds, Exit, ExitStatus, Expect, Loop, Match, Print,
        Println, Send, Try,
    };
    use crate::expect::{ExpectByte, ExpectExpr, ExpectLiteral};
    use crate::io::{Input, Io, Output};
    use crate::send::{SendByte, SendExpr, SendLiteral};
    use crate::{Expectb, ExpectbExecutorError};
    use std::cell::RefCell;
    use std::collections::VecDeque;
    use std::rc::Rc;
    use std::time::Duration;

    // I/O object that returns scripted input and records output. Each read
    // returns the next chunk of input, with None meaning the read timed out.
    struct MockIo {
        input: VecDeque<Option<Vec<u8>>>,
        output: Rc<RefCell<Vec<u8>>>,
    }

    impl Input for MockIo {
        fn pin(&self) {}
        fn unpin(&self) {}
        fn read(
            &mut self,
            buf: &mut [u8],
            _timeout: Option<Duration>,
        ) -> Result<Option<usize>, ExpectbExecutorError> {
            match self.input.pop_front() {
                None => Ok(Some(0)),    // End of input
                Some(None) => Ok(None), // Timeout
                Some(Some(chunk)) => {
                    buf[..chunk.len()].copy_from_slice(&chunk);
                    Ok(Some(chunk.len()))
                }
            }
        }
    }

    impl Output for MockIo {
        fn write(&mut self, buf: &[u8]) -> Result<usize, ExpectbExecutorError> {
            self.output.borrow_mut().extend_from_slice(buf);
            Ok(buf.len())
        }
    }

    impl Io for MockIo {}

    // Execute cmds with the given input chunks, returning the result and
    // everything that was sent
    fn run(
        cmds: Cmds,
        input: Vec<Option<&[u8]>>,
    ) -> (Result<(), ExpectbExecutorError>, Vec<u8>) {
        run_max_buffer(cmds, input, None)
    }

    // Like run(), with a limit on the unmatched input
    fn run_max_buffer(
        cmds: Cmds,
        input: Vec<Option<&[u8]>>,
        max_buffer: Option<usize>,
    ) -> (Result<(), ExpectbExecutorError>, Vec<u8>) {
        let output = Rc::new(RefCell::new(Vec::<u8>::new()));
        let io = MockIo {
            input: input.into_iter().map(|c| c.map(|c| c.to_vec())).collect(),
            output: output.clone(),
        };
        let mut expectb =
            Expectb::new(max_buffer, Some(3), None, 0, Box::new(io), cmds);
        let result = expectb.execute();
        let output = output.borrow().clone();
        (result, output)
    }

    // Build a send command for the given bytes
    fn send(bytes: &[u8]) -> Box<dyn Cmd> {
        let mut literal = SendLiteral::new();
        for byte in bytes {
            literal.push(SendByte::new(*byte));
        }
        let mut expr = SendExpr::new();
        expr.append(&mut literal);
        Box::new(Send::new(expr))
    }

    // Build an expect expression from (byte, mask) pairs
    fn expect_expr(bytes: &[(u8, u8)]) -> ExpectExpr {
        let mut literal = ExpectLiteral::new();
        for (byte, mask) in bytes {
            literal.push(ExpectByte::new(*byte, *mask));
        }
        let mut expr = ExpectExpr::new();
        expr.append(&mut literal);
        expr
    }

    // Build a Cmds from a list of commands
    fn cmds(list: Vec<Box<dyn Cmd>>) -> Cmds {
        let mut cmds = Cmds::new();
        for cmd in list {
            cmds.push(cmd);
        }
        cmds
    }

    #[test]
    fn test_printing() {
        let cmds = cmds(vec![
            Box::new(Println::new("This is from println".to_string())),
            Box::new(Print::new("This ".to_string())),
            Box::new(Print::new("is from print\n".to_string())),
        ]);

        let (result, _) = run(cmds, vec![]);
        assert!(result.is_ok(), "{:?}", result);
    }

    #[test]
    #[ignore] // Not possible to test in test framework
    fn test_exit_failure() {
        let cmds = cmds(vec![Box::new(Exit::new(ExitStatus::Failure))]);
        let _ = run(cmds, vec![]);
    }

    #[test]
    #[ignore] // Not possible to test in test framework
    fn test_exit_success() {
        let cmds = cmds(vec![Box::new(Exit::new(ExitStatus::Success))]);
        let _ = run(cmds, vec![]);
    }

    #[test]
    fn test_send() {
        let (result, output) =
            run(cmds(vec![send(b"hi"), send(&[0, 0xff])]), vec![]);
        assert!(result.is_ok(), "{:?}", result);
        assert_eq!(output, b"hi\x00\xff".to_vec());
    }

    #[test]
    fn test_loop_break() {
        let loop_cmds =
            cmds(vec![send(&[1]), Box::new(Break::new()), send(&[2])]);
        let cmds =
            cmds(vec![send(&[0]), Box::new(Loop::new(loop_cmds)), send(&[3])]);

        let (result, output) = run(cmds, vec![]);
        assert!(result.is_ok(), "{:?}", result);
        assert_eq!(output, vec![0, 1, 3]);
    }

    #[test]
    fn test_expect() {
        let expr = expect_expr(&[(0x48, 0xff), (0x69, 0xff)]);
        let cmds = cmds(vec![Box::new(Expect::new(expr)), send(&[0xaa])]);

        // Input split across reads, with leftover data
        let (result, output) = run(cmds, vec![Some(b"H"), Some(b"ix")]);
        assert!(result.is_ok(), "{:?}", result);
        assert_eq!(output, vec![0xaa]);
    }

    #[test]
    fn test_expect_mask() {
        let expr = expect_expr(&[(0x41, 0xf0)]);
        let cmds = cmds(vec![Box::new(Expect::new(expr))]);

        let (result, _) = run(cmds, vec![Some(&[0x4f])]);
        assert!(result.is_ok(), "{:?}", result);
    }

    #[test]
    fn test_expect_mismatch() {
        let expr = expect_expr(&[(0x48, 0xff), (0x69, 0xff)]);
        let cmds = cmds(vec![Box::new(Expect::new(expr)), send(&[0xaa])]);

        let (result, output) = run(cmds, vec![Some(b"Hx")]);
        match result {
            Err(ExpectbExecutorError::ExpectMismatch(expected, received)) => {
                assert_eq!(expected, "[48 69]");
                assert_eq!(received, b"Hx".to_vec());
            }
            _ => panic!("Unexpected result {:?}", result),
        }
        assert!(output.is_empty());
    }

    #[test]
    fn test_expect_timeout() {
        let expr = expect_expr(&[(0x48, 0xff), (0x69, 0xff)]);
        let cmds = cmds(vec![Box::new(Expect::new(expr))]);

        let (result, _) = run(cmds, vec![Some(b"H"), None]);
        match result {
            Err(ExpectbExecutorError::ExpectTimeout(expected, received)) => {
                assert_eq!(expected, "[48 69]");
                assert_eq!(received, b"H".to_vec());
            }
            _ => panic!("Unexpected result {:?}", result),
        }
    }

    // Match with tries for [00], [0a:0f] and [01 02], sending a0, b0 and c0
    // respectively, followed by sending ff
    fn match_setup(otherwise: Option<Cmds>) -> Cmds {
        let tries = vec![
            Try::new(expect_expr(&[(0x00, 0xff)]), cmds(vec![send(&[0xa0])])),
            Try::new(expect_expr(&[(0x0a, 0x0f)]), cmds(vec![send(&[0xb0])])),
            Try::new(
                expect_expr(&[(0x01, 0xff), (0x02, 0xff)]),
                cmds(vec![send(&[0xc0])]),
            ),
        ];

        cmds(vec![Box::new(Match::new(tries, otherwise)), send(&[0xff])])
    }

    #[test]
    fn test_match_first() {
        let (result, output) = run(match_setup(None), vec![Some(&[0x00])]);
        assert!(result.is_ok(), "{:?}", result);
        assert_eq!(output, vec![0xa0, 0xff]);
    }

    #[test]
    fn test_match_mask() {
        let (result, output) = run(match_setup(None), vec![Some(&[0x1a])]);
        assert!(result.is_ok(), "{:?}", result);
        assert_eq!(output, vec![0xb0, 0xff]);
    }

    #[test]
    fn test_match_split_input() {
        let (result, output) =
            run(match_setup(None), vec![Some(&[0x01]), Some(&[0x02])]);
        assert!(result.is_ok(), "{:?}", result);
        assert_eq!(output, vec![0xc0, 0xff]);
    }

    #[test]
    fn test_match_otherwise() {
        let otherwise = cmds(vec![send(&[0xd0])]);
        let (result, output) =
            run(match_setup(Some(otherwise)), vec![Some(&[0x55])]);
        assert!(result.is_ok(), "{:?}", result);
        assert_eq!(output, vec![0xd0, 0xff]);
    }

    #[test]
    fn test_match_none() {
        let (result, output) = run(match_setup(None), vec![Some(&[0x55])]);
        assert!(result.is_ok(), "{:?}", result);
        assert_eq!(output, vec![0xff]);
    }

    #[test]
    fn test_match_consumes() {
        // The matched byte is consumed, so the expect sees the next one
        let mut cmds = match_setup(None);
        cmds.push(Box::new(Expect::new(expect_expr(&[(0x42, 0xff)]))));

        let (result, output) = run(cmds, vec![Some(&[0x00, 0x42])]);
        assert!(result.is_ok(), "{:?}", result);
        assert_eq!(output, vec![0xa0, 0xff]);
    }

    #[test]
    fn test_display() {
        let otherwise = cmds(vec![
            Box::new(Println::new("no \\ match\r\n".to_string())),
            Box::new(Exit::new(ExitStatus::Failure)),
        ]);
        let mut cmds = match_setup(Some(otherwise));
        cmds.push(Box::new(Loop::new(cmds_list_for_loop())));
        cmds.push(Box::new(Loop::new(Cmds::new())));

        assert_eq!(
            cmds.to_string(),
            "match { try [00] { send [a0]; } try [0a:0f] { send [b0]; } \
            try [01 02] { send [c0]; } \
            otherwise { println \"no \\\\ match\\r\\n\"; exit failure; } } \
            send [ff]; loop { print \"x\"; break; } loop {}"
        );
    }

    fn cmds_list_for_loop() -> Cmds {
        cmds(vec![
            Box::new(Print::new("x".to_string())),
            Box::new(Break::new()),
        ])
    }

    #[test]
    fn test_error_display() {
        let expr = expect_expr(&[(0x48, 0xff), (0x69, 0xff)]);
        let cmds = cmds(vec![Box::new(Expect::new(expr))]);

        let (result, _) = run(cmds, vec![Some(b"Hx")]);
        assert_eq!(
            result.unwrap_err().to_string(),
            "Expected [48 69] but received [48 78]"
        );
    }

    #[test]
    fn test_max_buffer() {
        let expr = expect_expr(&[(1, 0xff), (2, 0xff), (3, 0xff)]);
        let expect = || cmds(vec![Box::new(Expect::new(expr.clone()))]);

        // Exactly at the limit is fine
        let (result, _) =
            run_max_buffer(expect(), vec![Some(&[1, 2, 3])], Some(3));
        assert!(result.is_ok(), "{:?}", result);

        // Past the limit in one read
        let (result, _) =
            run_max_buffer(expect(), vec![Some(&[1, 2, 3])], Some(2));
        match result {
            Err(ExpectbExecutorError::InputBufferFull(max, received)) => {
                assert_eq!(max, 2);
                assert_eq!(received, vec![1, 2, 3]);
            }
            _ => panic!("Unexpected result {:?}", result),
        }

        // Past the limit over several reads
        let (result, _) = run_max_buffer(
            expect(),
            vec![Some(&[1]), Some(&[2]), Some(&[3])],
            Some(2),
        );
        assert!(
            matches!(result, Err(ExpectbExecutorError::InputBufferFull(2, _))),
            "{:?}",
            result
        );
    }
}
