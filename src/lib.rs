//! Top level libexpectb command definitions

use crate::buffer::Buffer;
use crate::cmd::{Cmd, Cmds};
use crate::io::Io;
use crate::matcher::{Matcher, Outcome};
use crate::nfa::Program;
use nix::sys::time::TimeSpec;
use std::time::{Duration, Instant};
use thiserror::Error;

pub mod buffer;
pub mod cmd;
pub mod debug;
pub mod io;
pub mod matcher;
pub mod nfa;
pub mod pattern;
pub mod send;
pub mod socket;

/// The root structure of libexpectb: a script, the I/O object it runs on
/// and everything it needs to run, all allocated before it starts.
pub struct Expectb {
    /// Maximum number of reads a single expect or match command may
    /// issue, or None for no limit
    max_retries: Option<u32>,
    /// Maximum time a single expect or match command waits for input, or
    /// None to wait forever
    timeout: Option<TimeSpec>,
    /// If non-zero, print each command on stderr as it is executed
    verbose: u8,
    /// The I/O object the script runs on
    io: Box<dyn Io>,
    /// The script
    cmds: Cmds,
    /// Room for one read, holding the bytes not yet looked at
    buffer: Buffer,
    /// The matcher, with room for the script's largest program
    matcher: Matcher,
}

impl Expectb {
    /// Make everything needed to run a script, so that nothing more is
    /// allocated for input or matching while it runs.
    ///
    /// # Arguments
    ///
    /// * `read_size`   - The size of a read, which is the size of the
    ///                   input buffer, or None for the I/O object's
    ///                   default
    /// * `max_retries` - Maximum number of reads a single expect or match
    ///                   command may issue, or None for no limit
    /// * `timeout`     - Maximum time a single expect or match command
    ///                   waits for input, or None to wait forever
    /// * `verbose`     - If non-zero, print each command on stderr as it
    ///                   is executed
    /// * `io`          - The I/O object to run the script on
    /// * `cmds`        - The script
    ///
    /// # Returns
    ///
    /// The structure, ready for execute().
    pub fn new(
        read_size: Option<usize>,
        max_retries: Option<u32>,
        timeout: Option<TimeSpec>,
        verbose: u8,
        io: Box<dyn Io>,
        cmds: Cmds,
    ) -> Expectb {
        let read_size = read_size.unwrap_or_else(|| io.default_read_size());
        let matcher = Matcher::new(&cmds.match_sizing());
        Expectb {
            max_retries,
            timeout,
            verbose,
            io,
            cmds,
            buffer: Buffer::new(read_size),
            matcher,
        }
    }

    /// Run the script.
    ///
    /// # Errors
    ///
    /// Returns the error of the first command that fails.
    pub fn execute(&mut self) -> Result<(), ExpectbExecutorError> {
        let cmds = self.cmds.clone();
        match cmds.execute(self) {
            Err(e) => Err(e),
            Ok(_) => Ok(()),
        }
    }

    /// Add a command to the end of the script. Its program must be no
    /// bigger than those already in the script.
    ///
    /// # Arguments
    ///
    /// * `cmd` - The command
    pub fn push(&mut self, cmd: Box<dyn Cmd>) {
        self.cmds.push(cmd);
    }

    /// Match a command's program against the input. The bytes already
    /// buffered are looked at first; more are read only when they run
    /// out. The command is cut short when the timeout expires, the
    /// maximum number of reads has been issued or the input ends.
    ///
    /// Every byte that some thread advanced over is consumed. The byte
    /// that decided the command by failing every thread, and the rest of
    /// the read after it, are left for the next command.
    ///
    /// # Arguments
    ///
    /// * `prog` - The command's program
    ///
    /// # Returns
    ///
    /// The winning horn, if any, and whether the command was cut short.
    ///
    /// # Errors
    ///
    /// Returns an error if a read fails.
    pub(crate) fn run_matcher(
        &mut self,
        prog: &Program,
    ) -> Result<Outcome, ExpectbExecutorError> {
        let deadline = self.timeout.map(|t| Instant::now() + Duration::from(t));
        let mut reads = 0;

        self.matcher.start(prog);

        loop {
            while !self.matcher.is_decided() {
                match self.buffer.peek() {
                    None => break,
                    Some(byte) => {
                        if self.matcher.step(prog, byte) {
                            self.buffer.advance();
                        }
                    }
                }
            }

            if self.matcher.is_decided() {
                return Ok(self.matcher.outcome(prog, false));
            }

            if let Some(max_retries) = self.max_retries {
                if reads >= max_retries {
                    return Ok(self.matcher.outcome(prog, true));
                }
            }

            let timeout = match deadline {
                None => None,
                Some(deadline) => {
                    let now = Instant::now();
                    if now >= deadline {
                        return Ok(self.matcher.outcome(prog, true));
                    }
                    Some(deadline - now)
                }
            };

            reads += 1;
            match self.io.read(self.buffer.space(), timeout)? {
                // Timeout or end of input
                None | Some(0) => return Ok(self.matcher.outcome(prog, true)),
                Some(size) => self.buffer.filled(size),
            }
        }
    }

    /// Give the last bytes the matcher looked at, for an error message.
    ///
    /// # Returns
    ///
    /// At most matcher::TAIL_SIZE bytes, oldest first.
    pub(crate) fn looked_at(&self) -> Vec<u8> {
        self.matcher.looked_at()
    }

    /// Give the data that has been read but not yet looked at.
    ///
    /// # Returns
    ///
    /// The unused bytes of the latest read.
    pub fn input(&self) -> &[u8] {
        self.buffer.unused()
    }

    /// Give the size of a read, which is the size of the input buffer.
    ///
    /// # Returns
    ///
    /// The number of bytes.
    pub fn read_size(&self) -> usize {
        self.buffer.size()
    }

    /// Give the verbosity.
    ///
    /// # Returns
    ///
    /// Non-zero if each command is printed as it is executed.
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
    use crate::io::{Input, Io, Output};
    use crate::pattern::{ByteAtom, Pattern};
    use crate::send::{SendByte, SendExpr, SendLiteral};
    use crate::{Expectb, ExpectbExecutorError};
    use std::cell::RefCell;
    use std::collections::VecDeque;
    use std::rc::Rc;
    use std::time::Duration;

    /// An I/O object that returns scripted input and records output. Each
    /// read returns the next chunk of input, as much as fits, with None
    /// meaning the read timed out.
    struct MockIo {
        /// The chunks still to be read
        input: VecDeque<Option<Vec<u8>>>,
        /// Everything written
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
                Some(Some(mut chunk)) => {
                    let len = chunk.len().min(buf.len());
                    buf[..len].copy_from_slice(&chunk[..len]);
                    if len < chunk.len() {
                        self.input.push_front(Some(chunk.split_off(len)));
                    }
                    Ok(Some(len))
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

    /// Execute commands with the given input chunks.
    ///
    /// # Arguments
    ///
    /// * `cmds`  - The commands
    /// * `input` - The chunks each read returns, None for a timeout
    ///
    /// # Returns
    ///
    /// The result and everything that was sent.
    fn run(
        cmds: Cmds,
        input: Vec<Option<&[u8]>>,
    ) -> (Result<(), ExpectbExecutorError>, Vec<u8>) {
        run_read_size(cmds, input, None)
    }

    /// Like run(), with the given size of a read.
    ///
    /// # Arguments
    ///
    /// * `cmds`      - The commands
    /// * `input`     - The chunks each read returns, None for a timeout
    /// * `read_size` - The size of a read, or None for the default
    ///
    /// # Returns
    ///
    /// The result and everything that was sent.
    fn run_read_size(
        cmds: Cmds,
        input: Vec<Option<&[u8]>>,
        read_size: Option<usize>,
    ) -> (Result<(), ExpectbExecutorError>, Vec<u8>) {
        let output = Rc::new(RefCell::new(Vec::<u8>::new()));
        let io = MockIo {
            input: input.into_iter().map(|c| c.map(|c| c.to_vec())).collect(),
            output: output.clone(),
        };
        let mut expectb =
            Expectb::new(read_size, Some(3), None, 0, Box::new(io), cmds);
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

    /// Build a pattern from (byte, mask) pairs.
    ///
    /// # Arguments
    ///
    /// * `bytes` - The bytes and their masks
    ///
    /// # Returns
    ///
    /// A literal pattern.
    fn expect_expr(bytes: &[(u8, u8)]) -> Pattern {
        Pattern::Literal(
            bytes
                .iter()
                .map(|(value, mask)| ByteAtom::Mask {
                    value: *value,
                    mask: *mask,
                })
                .collect(),
        )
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
    fn test_read_size_one() {
        // Every byte takes a read of its own; max-retries is 3
        let expr = expect_expr(&[(1, 0xff), (2, 0xff), (3, 0xff)]);
        let cmds = cmds(vec![Box::new(Expect::new(expr)), send(&[0xaa])]);
        let (result, output) =
            run_read_size(cmds, vec![Some(&[1, 2, 3])], Some(1));
        assert!(result.is_ok(), "{:?}", result);
        assert_eq!(output, vec![0xaa]);
    }

    #[test]
    fn test_leftover_feeds_next_command() {
        // One read; the rest of it is used by the commands that follow
        let cmds = cmds(vec![
            Box::new(Expect::new(expect_expr(&[(1, 0xff)]))),
            Box::new(Expect::new(expect_expr(&[(2, 0xff)]))),
            Box::new(Expect::new(expect_expr(&[(3, 0xff)]))),
            send(&[0xaa]),
        ]);
        let (result, output) = run(cmds, vec![Some(&[1, 2, 3])]);
        assert!(result.is_ok(), "{:?}", result);
        assert_eq!(output, vec![0xaa]);
    }

    #[test]
    fn test_match_discards_all_examined() {
        // Tries [01] and [01 02 03] given 01 02 05: [01] wins, 01 02 are
        // consumed and 05 is left for the expect
        let tries = vec![
            Try::new(expect_expr(&[(1, 0xff)]), cmds(vec![send(&[0xa0])])),
            Try::new(
                expect_expr(&[(1, 0xff), (2, 0xff), (3, 0xff)]),
                cmds(vec![send(&[0xb0])]),
            ),
        ];
        let cmds = cmds(vec![
            Box::new(Match::new(tries, None)),
            Box::new(Expect::new(expect_expr(&[(5, 0xff)]))),
            send(&[0xff]),
        ]);
        let (result, output) = run(cmds, vec![Some(&[1, 2, 5])]);
        assert!(result.is_ok(), "{:?}", result);
        assert_eq!(output, vec![0xa0, 0xff]);
    }

    #[test]
    fn test_match_timeout_with_recorded_match() {
        // [01] has matched when the timeout cuts [01 02] short
        let tries = vec![
            Try::new(expect_expr(&[(1, 0xff)]), cmds(vec![send(&[0xa0])])),
            Try::new(
                expect_expr(&[(1, 0xff), (2, 0xff)]),
                cmds(vec![send(&[0xb0])]),
            ),
        ];
        let cmds = cmds(vec![Box::new(Match::new(tries, None))]);
        let (result, output) = run(cmds, vec![Some(&[1]), None]);
        assert!(result.is_ok(), "{:?}", result);
        assert_eq!(output, vec![0xa0]);
    }

    #[test]
    fn test_sizing_from_commands() {
        let tries = vec![
            Try::new(expect_expr(&[(1, 0xff)]), cmds(vec![])),
            Try::new(expect_expr(&[(1, 0xff), (2, 0xff)]), cmds(vec![])),
        ];
        let inner = cmds(vec![
            Box::new(Expect::new(expect_expr(&[(1, 0xff); 4]))),
            Box::new(Match::new(tries, None)),
        ]);
        let cmds = cmds(vec![Box::new(Loop::new(inner)), send(&[0])]);
        let sizing = cmds.match_sizing();
        // expect: 4 + 1; match: 2 + 3
        assert_eq!(sizing.insts, 10);
        assert_eq!(sizing.max_insts, 5);
        assert_eq!(sizing.max_horns, 2);
    }
}
