// Input- and output-related functionality

use crate::ExpectbExecutorError;
use std::os::unix::io::RawFd;
use std::time::Duration;

/// The size of a read for an I/O object that doesn't give its own
pub const DEFAULT_READ_SIZE: usize = 4096;

pub trait Input {
    fn pin(&self);
    fn unpin(&self);

    /// Give the size of a read to use when none is given by the user. An
    /// object that reads messages, such as datagrams, should give one big
    /// enough for any message it might receive.
    ///
    /// # Returns
    ///
    /// The number of bytes.
    fn default_read_size(&self) -> usize {
        DEFAULT_READ_SIZE
    }

    /// Give the file descriptor that input arrives on, so that it can be
    /// waited on with others, as in an interactive session.
    ///
    /// # Returns
    ///
    /// The file descriptor, or None if the object has none.
    fn raw_fd(&self) -> Option<RawFd> {
        None
    }

    /// Say whether the Enter key should reach the I/O object as a newline
    /// in an interactive session, as a pseudo-terminal would make it, for
    /// an object with no terminal of its own, such as a program on a pipe.
    ///
    /// # Returns
    ///
    /// True to send a newline for Enter.
    fn enter_is_newline(&self) -> bool {
        false
    }

    /// Say whether the I/O object is the process's own standard input and
    /// output, so that an interactive session talks to the person at
    /// /dev/tty instead.
    ///
    /// # Returns
    ///
    /// True if it is.
    fn is_stdio(&self) -> bool {
        false
    }

    /// Say whether the object reads and writes messages, such as
    /// datagrams, each read giving one and each write sending one, rather
    /// than a stream of bytes.
    ///
    /// # Returns
    ///
    /// True for messages; false, the default, for a stream.
    fn messages(&self) -> bool {
        false
    }

    /// Give the real length of the message the last read gave, which may
    /// be longer than what fit in its buffer.
    ///
    /// # Returns
    ///
    /// The length, or None for a stream or before the first read.
    fn message_len(&self) -> Option<usize> {
        None
    }

    // Read whatever data is available into buf, waiting for at most timeout
    // (forever if None) for some to arrive. The timeout is never zero.
    //
    // Returns Ok(None) on timeout, Ok(Some(0)) at the end of the input and
    // Ok(Some(n)) if n bytes were read.
    fn read(
        &mut self,
        buf: &mut [u8],
        timeout: Option<Duration>,
    ) -> Result<Option<usize>, ExpectbExecutorError>;
}

pub trait Output {
    fn write(&mut self, buf: &[u8]) -> Result<usize, ExpectbExecutorError>;

    /// Give the control actions the object has, such as "break" for a
    /// terminal.
    ///
    /// # Returns
    ///
    /// Their names; none, unless the object has some.
    fn controls(&self) -> &'static [&'static str] {
        &[]
    }

    /// Do a control action.
    ///
    /// # Arguments
    ///
    /// * `action` - The action, one controls() gives
    /// * `args`   - Its arguments
    ///
    /// # Errors
    ///
    /// Returns `Control` if the object has no such action, the arguments
    /// are wrong, or the action fails.
    fn control(
        &mut self,
        action: &str,
        args: &[crate::cmd::ControlArg],
    ) -> Result<(), ExpectbExecutorError> {
        let _ = args;
        Err(ExpectbExecutorError::Control(format!(
            "this I/O object has no action \"{}\"",
            action
        )))
    }
}

/// What an I/O object says about where it talks to, for config's
/// peer_host and the other settings that describe the run.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct IoInfo {
    /// The host at the other end, as given, or for a passive socket the
    /// address the connection came from
    pub peer_host: Option<String>,
    /// The port at the other end
    pub peer_port: Option<u16>,
    /// The address of this end
    pub local_host: Option<String>,
    /// The port of this end
    pub local_port: Option<u16>,
}

/// An I/O object a script runs on. It is Send, so that a run can be moved
/// to another thread.
pub trait Io: Input + Output + Send {
    /// Describe where the I/O object talks to.
    ///
    /// # Returns
    ///
    /// What it knows; nothing, for an object that isn't on a network.
    fn describe(&self) -> IoInfo {
        IoInfo::default()
    }

    /// Say whether the object reads and writes without allocating memory,
    /// once it is open, as --mem-alloc=parsing-only needs.
    ///
    /// # Returns
    ///
    /// True if it does; false, the default, if nobody has checked.
    fn runs_without_allocating(&self) -> bool {
        false
    }

    /// Give the I/O type the object was opened as, such as "tty".
    ///
    /// # Returns
    ///
    /// The type, as on expectb's command line, or "" if it wasn't opened
    /// by open().
    fn io_type(&self) -> &'static str {
        ""
    }

    // All structs implementing this need a function:
    //
    // pub new(io_config: Vec<&str>, io_spec: Vec<&str>)->Box<dyn Io>;
    //
    // * io_config  A vector of configuration strings, dependent on the
    //              type of the specific I/O object structure. These determine
    //              how the I/O object will be configured, but not which one to
    //              use.
    //
    //              The vector will be zero length if no values were specified.
    //              Values must not have commas as commas are used for
    //              separating values and any leading and trailing spaces will
    //              have been removed. Otherwise, the values are unrestricted.
    //
    // * io_spec    A vector of I/O object-specification strings. These
    //              specify the particular I/O object to be used.
}

/// Open an I/O object from the way it is written on expectb's command
/// line: its type, its attributes, written in the form usual for the type,
/// and its arguments.
///
/// # Arguments
///
/// * `spec` - The type and its attributes, as `socket:inet,stream,tcp`
///            or `tty:115200:8n1`
/// * `args` - The arguments, such as `127.0.0.1:9999` or `/dev/ttyUSB0`
///
/// # Returns
///
/// The I/O object.
///
/// # Errors
///
/// Returns `UnknownIoType` for a type expectb doesn't have, or the error
/// of the type that couldn't be opened.
pub fn open(
    spec: &str,
    args: &[&str],
) -> Result<Box<dyn Io>, ExpectbExecutorError> {
    use crate::fdio::FdIo;
    use crate::socket::Socket;

    // Each I/O type takes its attributes in the form usual for it, so only
    // the type is split off here: socket attributes are separated by
    // commas, and a tty's by colons
    let (io_type, attrs) = match spec.find(':') {
        None => (spec, ""),
        Some(pos) => (&spec[..pos], &spec[pos + 1..]),
    };
    crate::debug!(
        "I/O type {} attributes {:?} arguments {:?}",
        io_type,
        attrs,
        args
    );
    let (io_type, io) = match io_type {
        "socket" => {
            let attrs = match attrs {
                "" => Vec::new(),
                attrs => attrs.split(',').map(str::trim).collect(),
            };
            ("socket", Socket::open(&attrs, args)?)
        }
        "file" => ("file", FdIo::file(attrs, args)?),
        "fifo" => ("fifo", FdIo::fifo(attrs, args)?),
        "pipe" => ("pipe", FdIo::pipe(attrs, args)?),
        "fd" => ("fd", FdIo::fd(attrs, args)?),
        "stdio" => ("stdio", FdIo::stdio(attrs, args)?),
        "tty" => ("tty", FdIo::tty(attrs, args)?),
        _ => {
            return Err(ExpectbExecutorError::UnknownIoType(
                io_type.to_string(),
            ))
        }
    };
    Ok(Box::new(Typed { io_type, io }))
}

/// The I/O types, as written on expectb's command line.
pub const IO_TYPES: &[&str] =
    &["socket", "file", "fifo", "pipe", "fd", "stdio", "tty"];

/// The kind of an argument a control action takes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ControlArgKind {
    /// A number
    Number,
    /// A word
    Word,
    /// Bytes, from a text or hex string
    Bytes,
}

/// A control action an I/O type has, and the arguments it takes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ControlSpec {
    /// The action's name
    pub action: &'static str,
    /// The kinds of its arguments, in order
    pub args: &'static [ControlArgKind],
}

/// break: send a break condition, as a terminal can
const BREAK: ControlSpec = ControlSpec {
    action: "break",
    args: &[],
};

/// Give the control actions an I/O type has. An object of the type may
/// lack one when it runs, as an fd that isn't a terminal has no break;
/// Output::controls() says what an open object has.
///
/// # Arguments
///
/// * `io_type` - The type, as on the command line
///
/// # Returns
///
/// The actions; none for a type that has none, or that isn't one.
pub fn type_controls(io_type: &str) -> &'static [ControlSpec] {
    match io_type {
        // These may be terminals
        "tty" | "fd" | "stdio" => &[BREAK],
        _ => &[],
    }
}

/// An I/O object, with the type it was opened as.
struct Typed {
    /// The type, as on the command line
    io_type: &'static str,
    /// The object
    io: Box<dyn Io>,
}

impl Input for Typed {
    fn pin(&self) {
        self.io.pin()
    }
    fn unpin(&self) {
        self.io.unpin()
    }
    fn default_read_size(&self) -> usize {
        self.io.default_read_size()
    }
    fn raw_fd(&self) -> Option<RawFd> {
        self.io.raw_fd()
    }
    fn enter_is_newline(&self) -> bool {
        self.io.enter_is_newline()
    }
    fn messages(&self) -> bool {
        self.io.messages()
    }
    fn message_len(&self) -> Option<usize> {
        self.io.message_len()
    }
    fn read(
        &mut self,
        buf: &mut [u8],
        timeout: Option<Duration>,
    ) -> Result<Option<usize>, ExpectbExecutorError> {
        self.io.read(buf, timeout)
    }
}

impl Output for Typed {
    fn write(&mut self, buf: &[u8]) -> Result<usize, ExpectbExecutorError> {
        self.io.write(buf)
    }
    fn controls(&self) -> &'static [&'static str] {
        self.io.controls()
    }
    fn control(
        &mut self,
        action: &str,
        args: &[crate::cmd::ControlArg],
    ) -> Result<(), ExpectbExecutorError> {
        self.io.control(action, args)
    }
}

impl Io for Typed {
    fn describe(&self) -> IoInfo {
        self.io.describe()
    }
    fn runs_without_allocating(&self) -> bool {
        self.io.runs_without_allocating()
    }
    fn io_type(&self) -> &'static str {
        self.io_type
    }
}
