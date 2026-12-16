//! I/O objects that are file descriptors: a serial tty, a pair of FIFOs,
//! regular files, a program run through pipes, descriptors expectb
//! inherited, and expectb's own standard input and output. Each is
//! read by waiting for input with poll(), so that a read can time out, and
//! written by writing everything given.
//!
//! Each kind takes its attributes in the form usual for it: a tty's line
//! settings are colon-separated, as in `115200:8:n:1`, and may be written
//! together, as in `115200:8n1`.

use crate::exit_watch::ExitWatch;
use crate::io::{Input, Io, Output};
use crate::ExpectbExecutorError;
use nix::errno::Errno;
use nix::fcntl::{fcntl, FcntlArg, OFlag};
use nix::poll::{poll, PollFd, PollFlags};
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{FileTypeExt, OpenOptionsExt};
use std::os::unix::io::{AsRawFd, FromRawFd, IntoRawFd, RawFd};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use termios::tcsendbreak;
use termios::{
    cfmakeraw, cfsetspeed, tcsetattr, Termios, CLOCAL, CREAD, CS5, CS6, CS7,
    CS8, CSIZE, CSTOPB, INPCK, IXOFF, IXON, PARENB, PARODD, TCSANOW,
};

/// Where an I/O object's output goes.
enum Sink {
    /// To a file descriptor
    File(File),
    /// To standard output
    Stdout,
    /// Nowhere: the output is thrown away, as for a file read with no
    /// file to write
    Discard,
}

/// Where an I/O object's input comes from.
enum Source {
    /// From a file descriptor
    File(File),
    /// From standard input
    Stdin,
}

impl Source {
    /// Give the file descriptor input is read from.
    ///
    /// # Returns
    ///
    /// The file descriptor.
    fn fd(&self) -> RawFd {
        match self {
            Source::File(file) => file.as_raw_fd(),
            Source::Stdin => 0,
        }
    }
}

/// An I/O object that reads one file descriptor and writes another, or
/// the same one.
pub struct FdIo {
    /// Where input comes from
    source: Source,
    /// Where output goes
    sink: Sink,
    /// True if the terminal may be handed to the user with --interact,
    /// which is so for everything but expectb's own standard input
    interactive: bool,
    /// The program a pipe runs, which is waited for when the I/O object
    /// is dropped
    child: Option<Child>,
    /// Whether input is a socket that reads messages, such as datagrams,
    /// once it is known
    messages: std::sync::OnceLock<bool>,
    /// The real length of the message the last read gave
    message_len: Option<usize>,
}

impl FdIo {
    /// Make an I/O object on expectb's standard input and output.
    ///
    /// # Arguments
    ///
    /// * `attrs` - The attributes, of which there are none
    /// * `args`  - The arguments, of which there are none
    ///
    /// # Returns
    ///
    /// The I/O object.
    ///
    /// # Errors
    ///
    /// Returns an error if attributes or arguments are given.
    pub fn stdio(
        attrs: &str,
        args: &[&str],
    ) -> Result<Box<dyn Io>, ExpectbExecutorError> {
        no_attrs("stdio", attrs)?;
        if !args.is_empty() {
            return Err(spec("stdio takes no arguments"));
        }
        Ok(Box::new(FdIo {
            source: Source::Stdin,
            sink: Sink::Stdout,
            interactive: false,
            child: None,
            messages: std::sync::OnceLock::new(),
            message_len: None,
        }))
    }

    /// Make an I/O object that reads one file and writes another. The
    /// input reaches its end at the end of the file.
    ///
    /// # Arguments
    ///
    /// * `attrs` - The attributes, of which there are none
    /// * `args`  - The file to read, and optionally the file to write,
    ///             which is created or truncated; without it, output is
    ///             thrown away
    ///
    /// # Returns
    ///
    /// The I/O object.
    ///
    /// # Errors
    ///
    /// Returns an error if the arguments are wrong or a file can't be
    /// opened.
    pub fn file(
        attrs: &str,
        args: &[&str],
    ) -> Result<Box<dyn Io>, ExpectbExecutorError> {
        no_attrs("file", attrs)?;
        let (input, output) =
            match args {
                [input] => (*input, None),
                [input, output] => (*input, Some(*output)),
                _ => return Err(spec(
                    "file takes the file to read and, optionally, the file \
                     to write",
                )),
            };
        let source = Source::File(open(input, OpenOptions::new().read(true))?);
        let sink = match output {
            None => Sink::Discard,
            Some(output) => Sink::File(open(
                output,
                OpenOptions::new().write(true).create(true).truncate(true),
            )?),
        };
        Ok(Box::new(FdIo {
            source,
            sink,
            interactive: true,
            child: None,
            messages: std::sync::OnceLock::new(),
            message_len: None,
        }))
    }

    /// Make an I/O object on two FIFOs, one read and one written, since a
    /// FIFO carries data one way only. Opening the FIFO to write waits
    /// until the other end has opened it to read.
    ///
    /// # Arguments
    ///
    /// * `attrs` - Empty, or `create` to make FIFOs that don't exist
    /// * `args`  - The FIFO to read, then the FIFO to write
    ///
    /// # Returns
    ///
    /// The I/O object.
    ///
    /// # Errors
    ///
    /// Returns an error if the arguments are wrong, a path isn't a FIFO,
    /// or a FIFO can't be made or opened.
    pub fn fifo(
        attrs: &str,
        args: &[&str],
    ) -> Result<Box<dyn Io>, ExpectbExecutorError> {
        let create = match attrs {
            "" => false,
            "create" => true,
            other => {
                return Err(spec(&format!(
                    "unknown fifo attribute \"{}\", which may only be \
                     \"create\"",
                    other
                )))
            }
        };
        let (input, output) = match args {
            [input, output] => (*input, *output),
            _ => {
                return Err(spec(
                    "fifo takes the FIFO to read, then the FIFO to write",
                ))
            }
        };
        for path in [input, output] {
            make_fifo(path, create)?;
        }

        // Open the input without waiting, so that both ends can open their
        // FIFOs in either order, then wait for the other end to open the
        // output. Reads then wait with poll(), as for any I/O object.
        let source = open(
            input,
            OpenOptions::new()
                .read(true)
                .custom_flags(OFlag::O_NONBLOCK.bits()),
        )?;
        let sink = open(output, OpenOptions::new().write(true))?;
        set_blocking(source.as_raw_fd())?;
        Ok(Box::new(FdIo {
            source: Source::File(source),
            sink: Sink::File(sink),
            interactive: true,
            child: None,
            messages: std::sync::OnceLock::new(),
            message_len: None,
        }))
    }

    /// Make an I/O object on file descriptors expectb inherited, as
    /// expect(1)'s spawn -open uses a file that is already open. This is
    /// how a program run outside expectb is reached: what runs expectb
    /// starts the program, say on a pseudo-terminal, as expect(1)'s spawn
    /// would, and gives expectb the terminal's other side. The descriptors
    /// are duplicated, so expectb closes only its own copies.
    ///
    /// # Arguments
    ///
    /// * `attrs` - The attributes, of which there are none
    /// * `args`  - One descriptor, to read and write, or one to read and
    ///             one to write
    ///
    /// # Returns
    ///
    /// The I/O object.
    ///
    /// # Errors
    ///
    /// Returns an error if attributes are given, the arguments aren't one
    /// or two descriptors, or a descriptor isn't open.
    pub fn fd(
        attrs: &str,
        args: &[&str],
    ) -> Result<Box<dyn Io>, ExpectbExecutorError> {
        no_attrs("fd", attrs)?;
        let (input, output) = match args {
            [both] => (*both, *both),
            [input, output] => (*input, *output),
            _ => {
                return Err(spec(
                    "fd takes a file descriptor to read and write, or one \
                     to read and one to write",
                ))
            }
        };
        let source = inherited(input)?;
        let sink = inherited(output)?;
        Ok(Box::new(FdIo {
            source: Source::File(source),
            sink: Sink::File(sink),
            interactive: true,
            child: None,
            messages: std::sync::OnceLock::new(),
            message_len: None,
        }))
    }

    /// Make an I/O object that runs a program, writing to its standard
    /// input and reading its standard output through pipes. The program
    /// has no terminal, so it doesn't echo, edit lines, or turn a return
    /// into a newline; for one on a pseudo-terminal, run it outside
    /// expectb and use fd. The program is run directly,
    /// not by a shell; to use a shell, run one, as in `sh -c "..."`.
    ///
    /// # Arguments
    ///
    /// * `attrs` - Empty, or `stderr` to read the program's standard error
    ///             through the same pipe as its standard output, which
    ///             otherwise goes to expectb's standard error
    /// * `args`  - The program, then its arguments
    ///
    /// # Returns
    ///
    /// The I/O object.
    ///
    /// # Errors
    ///
    /// Returns an error if the attributes are wrong, no program is given,
    /// or it can't be started.
    pub fn pipe(
        attrs: &str,
        args: &[&str],
    ) -> Result<Box<dyn Io>, ExpectbExecutorError> {
        let stderr = match attrs {
            "" => false,
            "stderr" => true,
            other => {
                return Err(spec(&format!(
                    "unknown pipe attribute \"{}\", which may only be \
                     \"stderr\"",
                    other
                )))
            }
        };
        let (program, program_args) = match args.split_first() {
            Some((program, rest)) => (*program, rest),
            None => {
                return Err(spec(
                    "pipe takes the program to run, then its arguments",
                ))
            }
        };

        // The program's output goes to a pipe of expectb's own, so that
        // its standard error can be sent there too
        let (read_end, write_end) =
            nix::unistd::pipe().map_err(std::io::Error::from)?;
        // SAFETY: pipe() gave both descriptors, which nothing else owns
        let (output, write_end) = unsafe {
            (File::from_raw_fd(read_end), File::from_raw_fd(write_end))
        };
        let mut command = Command::new(program);
        command
            .args(program_args)
            .stdin(Stdio::piped())
            .stdout(Stdio::from(write_end.try_clone()?));
        if stderr {
            command.stderr(Stdio::from(write_end.try_clone()?));
        }
        let mut child = command.spawn().map_err(|e| {
            ExpectbExecutorError::OpenFailed(program.to_string(), e)
        })?;
        // Only the program holds the write end now, so its output ends
        // when it closes it
        drop(write_end);
        drop(command);
        let input = child
            .stdin
            .take()
            .expect("internal error: the program has no stdin pipe");
        // SAFETY: the program's stdin pipe is taken, so this owns it
        let input = unsafe { File::from_raw_fd(input.into_raw_fd()) };

        Ok(Box::new(FdIo {
            source: Source::File(output),
            sink: Sink::File(input),
            interactive: true,
            child: Some(child),
            messages: std::sync::OnceLock::new(),
            message_len: None,
        }))
    }

    /// Make an I/O object on a serial tty, set to raw mode and, if given,
    /// to a speed and line settings.
    ///
    /// # Arguments
    ///
    /// * `attrs` - Empty, to keep the line's settings, or
    ///             speed[:data:parity:stop][:flow], as in `115200:8:n:1`;
    ///             data, parity and stop may be written together, as in
    ///             `115200:8n1`
    /// * `args`  - The device, such as /dev/ttyUSB0
    ///
    /// # Returns
    ///
    /// The I/O object.
    ///
    /// # Errors
    ///
    /// Returns an error if the arguments or attributes are wrong, or the
    /// device can't be opened or set up.
    pub fn tty(
        attrs: &str,
        args: &[&str],
    ) -> Result<Box<dyn Io>, ExpectbExecutorError> {
        let device = match args {
            [device] => *device,
            _ => return Err(spec("tty takes the device, such as /dev/ttyS0")),
        };
        let line = LineSettings::parse(attrs)?;

        // O_NONBLOCK so that opening doesn't wait for a carrier; reads
        // wait with poll() instead
        let file = open(
            device,
            OpenOptions::new()
                .read(true)
                .write(true)
                .custom_flags((OFlag::O_NOCTTY | OFlag::O_NONBLOCK).bits()),
        )?;
        let fd = file.as_raw_fd();
        let mut termios = Termios::from_fd(fd)?;
        cfmakeraw(&mut termios);
        line.apply(&mut termios)?;
        tcsetattr(fd, TCSANOW, &termios)?;
        set_blocking(fd)?;

        let sink = Sink::File(file.try_clone()?);
        Ok(Box::new(FdIo {
            source: Source::File(file),
            sink,
            interactive: true,
            child: None,
            messages: std::sync::OnceLock::new(),
            message_len: None,
        }))
    }
}

/// A tty's line settings, as given in its attributes.
#[derive(Debug, Default, PartialEq)]
struct LineSettings {
    /// The speed, as a termios speed, or None to keep the line's
    speed: Option<termios::speed_t>,
    /// The data bits, 5 to 8, or None to keep the line's
    data: Option<u8>,
    /// The parity, one of n, e, o, m and s, or None to keep the line's
    parity: Option<char>,
    /// True for two stop bits, or 1.5 with 5 data bits; None to keep the
    /// line's
    two_stop: Option<bool>,
    /// The flow control, "none", "rtscts" or "xonxoff", or None to keep
    /// the line's
    flow: Option<&'static str>,
}

impl LineSettings {
    /// Parse a tty's attributes: speed[:data:parity:stop][:flow], where
    /// data, parity and stop may be written together, as in `8n1`.
    ///
    /// # Arguments
    ///
    /// * `attrs` - The attributes, which may be empty
    ///
    /// # Returns
    ///
    /// The settings.
    ///
    /// # Errors
    ///
    /// Returns an error saying which attribute is wrong.
    fn parse(attrs: &str) -> Result<LineSettings, ExpectbExecutorError> {
        let mut settings = LineSettings::default();
        if attrs.is_empty() {
            return Ok(settings);
        }
        let mut fields: Vec<String> =
            attrs.split(':').map(|f| f.trim().to_lowercase()).collect();

        settings.speed = Some(speed(&fields.remove(0))?);

        // A last field that is flow control
        if let Some(last) = fields.last() {
            settings.flow = match last.as_str() {
                "none" => Some("none"),
                "rtscts" => Some("rtscts"),
                "xonxoff" => Some("xonxoff"),
                _ => None,
            };
            if settings.flow.is_some() {
                fields.pop();
            }
        }

        // 8n1 written together
        if fields.len() == 1 && fields[0].len() >= 3 {
            let short = fields.remove(0);
            let (data, rest) = short.split_at(1);
            let (parity, stop) = rest.split_at(1);
            fields = vec![data.to_string(), parity.to_string(), stop.into()];
        }

        match fields.as_slice() {
            [] => {}
            [data, parity, stop] => {
                settings.data = Some(match data.as_str() {
                    "5" => 5,
                    "6" => 6,
                    "7" => 7,
                    "8" => 8,
                    _ => {
                        return Err(spec(&format!(
                        "invalid tty data bits \"{}\", which must be 5 to 8",
                        data
                    )))
                    }
                });
                settings.parity = Some(match parity.as_str() {
                    "n" | "e" | "o" | "m" | "s" => {
                        parity.chars().next().unwrap()
                    }
                    _ => {
                        return Err(spec(&format!(
                        "invalid tty parity \"{}\", which must be n, e, o, \
                         m or s",
                        parity
                    )))
                    }
                });
                settings.two_stop = Some(match stop.as_str() {
                    "1" => false,
                    "2" => true,
                    "1.5" if data == "5" => true,
                    _ => {
                        return Err(spec(&format!(
                        "invalid tty stop bits \"{}\", which must be 1 or 2, \
                         or 1.5 with 5 data bits",
                        stop
                    )))
                    }
                });
            }
            _ => {
                return Err(spec(&format!(
                    "invalid tty attributes \"{}\", which must be \
                     speed[:data:parity:stop][:flow], as in 115200:8:n:1 \
                     or 115200:8n1:rtscts",
                    attrs
                )))
            }
        }
        Ok(settings)
    }

    /// Set the line settings in a termios, leaving those not given as
    /// they are. The receiver is always on and modem lines are ignored.
    ///
    /// # Arguments
    ///
    /// * `t` - The termios to change
    ///
    /// # Errors
    ///
    /// Returns an error if the speed can't be set.
    fn apply(&self, t: &mut Termios) -> Result<(), ExpectbExecutorError> {
        t.c_cflag |= CREAD | CLOCAL;
        if let Some(speed) = self.speed {
            cfsetspeed(t, speed)?;
        }
        if let Some(data) = self.data {
            t.c_cflag &= !CSIZE;
            t.c_cflag |= match data {
                5 => CS5,
                6 => CS6,
                7 => CS7,
                _ => CS8,
            };
        }
        if let Some(parity) = self.parity {
            use termios::os::linux::CMSPAR;
            t.c_cflag &= !(PARENB | PARODD | CMSPAR);
            t.c_iflag &= !INPCK;
            t.c_cflag |= match parity {
                'e' => PARENB,
                'o' => PARENB | PARODD,
                'm' => PARENB | PARODD | CMSPAR,
                's' => PARENB | CMSPAR,
                _ => 0,
            };
            if parity != 'n' {
                t.c_iflag |= INPCK;
            }
        }
        if let Some(two_stop) = self.two_stop {
            t.c_cflag &= !CSTOPB;
            if two_stop {
                t.c_cflag |= CSTOPB;
            }
        }
        if let Some(flow) = self.flow {
            use termios::os::linux::CRTSCTS;
            t.c_cflag &= !CRTSCTS;
            t.c_iflag &= !(IXON | IXOFF);
            match flow {
                "rtscts" => t.c_cflag |= CRTSCTS,
                "xonxoff" => t.c_iflag |= IXON | IXOFF,
                _ => {}
            }
        }
        Ok(())
    }
}

/// Turn a speed in bits per second into a termios speed.
///
/// # Arguments
///
/// * `field` - The speed, such as "115200"
///
/// # Returns
///
/// The termios speed.
///
/// # Errors
///
/// Returns an error if it isn't a speed termios has.
fn speed(field: &str) -> Result<termios::speed_t, ExpectbExecutorError> {
    use ::termios::os::linux::{
        B1000000, B115200, B1152000, B1500000, B2000000, B230400, B2500000,
        B3000000, B3500000, B4000000, B460800, B500000, B57600, B576000,
        B921600,
    };
    use ::termios::{
        B110, B1200, B134, B150, B1800, B19200, B200, B2400, B300, B38400,
        B4800, B50, B600, B75, B9600,
    };
    Ok(match field {
        "50" => B50,
        "75" => B75,
        "110" => B110,
        "134" => B134,
        "150" => B150,
        "200" => B200,
        "300" => B300,
        "600" => B600,
        "1200" => B1200,
        "1800" => B1800,
        "2400" => B2400,
        "4800" => B4800,
        "9600" => B9600,
        "19200" => B19200,
        "38400" => B38400,
        "57600" => B57600,
        "115200" => B115200,
        "230400" => B230400,
        "460800" => B460800,
        "500000" => B500000,
        "576000" => B576000,
        "921600" => B921600,
        "1000000" => B1000000,
        "1152000" => B1152000,
        "1500000" => B1500000,
        "2000000" => B2000000,
        "2500000" => B2500000,
        "3000000" => B3000000,
        "3500000" => B3500000,
        "4000000" => B4000000,
        _ => {
            return Err(spec(&format!(
                "invalid tty speed \"{}\", which must be a standard speed \
                 from 50 to 4000000, such as 9600 or 115200",
                field
            )))
        }
    })
}

/// Duplicate a file descriptor expectb inherited, for the fd I/O type.
///
/// # Arguments
///
/// * `arg` - The descriptor's number, as given
///
/// # Returns
///
/// A file owning the copy.
///
/// # Errors
///
/// Returns an error if arg isn't a number or the descriptor isn't open.
fn inherited(arg: &str) -> Result<File, ExpectbExecutorError> {
    let fd: RawFd =
        arg.parse().ok().filter(|fd| *fd >= 0).ok_or_else(|| {
            spec(&format!("\"{}\" isn't a file descriptor", arg))
        })?;
    let copy = nix::fcntl::fcntl(fd, nix::fcntl::FcntlArg::F_DUPFD_CLOEXEC(3))
        .map_err(|e| {
            ExpectbExecutorError::OpenFailed(
                format!("file descriptor {}", fd),
                std::io::Error::from(e),
            )
        })?;
    // SAFETY: fcntl() just made the copy, which nothing else owns
    Ok(unsafe { File::from_raw_fd(copy) })
}

/// Make the error for an I/O object given wrongly.
///
/// # Arguments
///
/// * `message` - What is wrong
///
/// # Returns
///
/// The error.
fn spec(message: &str) -> ExpectbExecutorError {
    ExpectbExecutorError::IoSpec(message.to_string())
}

/// Check that an I/O type that takes no attributes was given none.
///
/// # Arguments
///
/// * `io_type` - The I/O type's name
/// * `attrs`   - The attributes given
///
/// # Errors
///
/// Returns an error if attributes were given.
fn no_attrs(io_type: &str, attrs: &str) -> Result<(), ExpectbExecutorError> {
    match attrs {
        "" => Ok(()),
        _ => Err(spec(&format!("{} takes no attributes", io_type))),
    }
}

/// Open a file, saying which one in the error.
///
/// # Arguments
///
/// * `path`    - The file
/// * `options` - How to open it
///
/// # Returns
///
/// The file.
///
/// # Errors
///
/// Returns an error naming the file if it can't be opened.
fn open(
    path: &str,
    options: &OpenOptions,
) -> Result<File, ExpectbExecutorError> {
    options
        .open(path)
        .map_err(|e| ExpectbExecutorError::OpenFailed(path.to_string(), e))
}

/// Check that a path is a FIFO, making it first if it doesn't exist and
/// `create` is set.
///
/// # Arguments
///
/// * `path`   - The path
/// * `create` - True to make a FIFO that doesn't exist
///
/// # Errors
///
/// Returns an error if the path isn't a FIFO, or can't be made.
fn make_fifo(path: &str, create: bool) -> Result<(), ExpectbExecutorError> {
    match std::fs::metadata(path) {
        Ok(meta) if meta.file_type().is_fifo() => Ok(()),
        Ok(_) => Err(spec(&format!("{} isn't a FIFO", path))),
        Err(_) if create => nix::unistd::mkfifo(
            path,
            nix::sys::stat::Mode::from_bits_truncate(0o666),
        )
        .map_err(|e| {
            ExpectbExecutorError::OpenFailed(
                path.to_string(),
                std::io::Error::from(e),
            )
        }),
        Err(e) => Err(ExpectbExecutorError::OpenFailed(path.to_string(), e)),
    }
}

/// Clear O_NONBLOCK on a file descriptor, so that reads and writes wait.
///
/// # Arguments
///
/// * `fd` - The file descriptor
///
/// # Errors
///
/// Returns an error if its flags can't be changed.
fn set_blocking(fd: RawFd) -> Result<(), ExpectbExecutorError> {
    let flags = OFlag::from_bits_truncate(
        fcntl(fd, FcntlArg::F_GETFL).map_err(std::io::Error::from)?,
    );
    fcntl(fd, FcntlArg::F_SETFL(flags & !OFlag::O_NONBLOCK))
        .map_err(std::io::Error::from)?;
    Ok(())
}

impl Drop for FdIo {
    /// Close the I/O object. For a pipe, the program's standard input is
    /// closed, which tells most programs to finish; one that hasn't
    /// finished a second later is killed, so that no program is left
    /// running. The second is waited out asleep, on the program's pidfd;
    /// without one, as before Linux 5.3, the program is killed at once.
    fn drop(&mut self) {
        let mut child = match self.child.take() {
            None => return,
            Some(child) => child,
        };
        self.sink = Sink::Discard;
        let deadline = Instant::now() + Duration::from_secs(1);
        let exited = ExitWatch::new(&child)
            .and_then(|watch| watch.wait(deadline))
            .unwrap_or(false);
        if !exited {
            let _ = child.kill();
        }
        let _ = child.wait();
    }
}

impl Io for FdIo {
    /// Reads and writes are on descriptors, with poll(); standard input
    /// and output's buffers are made before the run starts
    fn runs_without_allocating(&self) -> bool {
        true
    }
}

/// Give a socket's option whose value is an integer.
///
/// # Arguments
///
/// * `fd`     - The socket's descriptor
/// * `level`  - The option's level, such as SOL_SOCKET
/// * `option` - The option, such as SO_TYPE
///
/// # Returns
///
/// Its value, or None if the descriptor isn't a socket or has no such
/// option.
pub(crate) fn socket_option(
    fd: RawFd,
    level: libc::c_int,
    option: libc::c_int,
) -> Option<libc::c_int> {
    let mut value: libc::c_int = 0;
    let mut len = std::mem::size_of::<libc::c_int>() as libc::socklen_t;
    // SAFETY: value and len are valid for getsockopt to write
    let got = unsafe {
        libc::getsockopt(
            fd,
            level,
            option,
            (&mut value as *mut libc::c_int).cast(),
            &mut len,
        )
    };
    (got == 0).then_some(value)
}

/// Say whether a file descriptor is a socket that reads messages: a
/// datagram, raw or sequenced-packet socket.
///
/// # Arguments
///
/// * `fd` - The descriptor
///
/// # Returns
///
/// True if it is.
fn message_socket(fd: RawFd) -> bool {
    matches!(
        socket_option(fd, libc::SOL_SOCKET, libc::SO_TYPE),
        Some(libc::SOCK_DGRAM | libc::SOCK_RAW | libc::SOCK_SEQPACKET)
    )
}

impl Input for FdIo {
    fn pin(&self) {}
    fn unpin(&self) {}

    fn enter_is_newline(&self) -> bool {
        // A program on a pipe has no terminal to turn Enter's return into
        // a newline
        self.child.is_some()
    }

    fn is_stdio(&self) -> bool {
        matches!((&self.source, &self.sink), (Source::Stdin, Sink::Stdout))
    }

    /// A socket whose type is a datagram, raw or sequenced-packet one
    /// reads messages
    fn messages(&self) -> bool {
        *self.messages.get_or_init(|| match &self.source {
            Source::File(file) => message_socket(file.as_raw_fd()),
            Source::Stdin => false,
        })
    }

    fn message_len(&self) -> Option<usize> {
        self.message_len
    }

    fn raw_fd(&self) -> Option<RawFd> {
        match self.interactive {
            true => Some(self.source.fd()),
            false => None,
        }
    }

    fn read(
        &mut self,
        buf: &mut [u8],
        timeout: Option<Duration>,
    ) -> Result<Option<usize>, ExpectbExecutorError> {
        let deadline = timeout.map(|t| Instant::now() + t);
        let fd = self.source.fd();
        loop {
            let wait = match deadline {
                None => -1,
                Some(deadline) => {
                    let left =
                        deadline.saturating_duration_since(Instant::now());
                    // Round up, so that a short wait isn't no wait at all
                    let ms = left.as_millis().min(i32::MAX as u128) as i32;
                    if left.is_zero() {
                        return Ok(None);
                    }
                    ms.max(1)
                }
            };
            let mut fds = [PollFd::new(fd, PollFlags::POLLIN)];
            match poll(&mut fds, wait) {
                Err(Errno::EINTR) => continue,
                Err(e) => return Err(std::io::Error::from(e).into()),
                Ok(0) => return Ok(None),
                Ok(_) => {}
            }
            let messages = self.messages();
            let res = match &mut self.source {
                // A message is read with MSG_TRUNC, for its real length
                Source::File(_) if messages => {
                    let flags = libc::MSG_TRUNC;
                    // SAFETY: buf is valid for buf.len() bytes
                    let n = unsafe {
                        libc::recv(
                            fd,
                            buf.as_mut_ptr().cast(),
                            buf.len(),
                            flags,
                        )
                    };
                    match n {
                        n if n < 0 => Err(std::io::Error::last_os_error()),
                        n => {
                            self.message_len = Some(n as usize);
                            Ok((n as usize).min(buf.len()))
                        }
                    }
                }
                Source::File(file) => file.read(buf),
                Source::Stdin => std::io::stdin().lock().read(buf),
            };
            match res {
                Ok(n) => return Ok(Some(n)),
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                // A pseudo-terminal whose other side has closed, as when
                // its program has exited, gives EIO, which is the end of
                // the input
                Err(e) if e.raw_os_error() == Some(libc::EIO) => {
                    return Ok(Some(0))
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(e) => return Err(e.into()),
            }
        }
    }
}

impl FdIo {
    /// Give the descriptor output goes to, if it is a terminal.
    ///
    /// # Returns
    ///
    /// The descriptor, or None.
    fn terminal(&self) -> Option<std::os::unix::io::RawFd> {
        match &self.sink {
            Sink::File(file)
                if nix::unistd::isatty(file.as_raw_fd()).unwrap_or(false) =>
            {
                Some(file.as_raw_fd())
            }
            _ => None,
        }
    }
}

impl Output for FdIo {
    fn write(&mut self, buf: &[u8]) -> Result<usize, ExpectbExecutorError> {
        match &mut self.sink {
            Sink::File(file) => file.write_all(buf)?,
            Sink::Stdout => {
                let mut stdout = std::io::stdout();
                stdout.write_all(buf)?;
                stdout.flush()?;
            }
            Sink::Discard => {}
        }
        Ok(buf.len())
    }

    /// A terminal, a serial tty or a pseudo-terminal given with fd, has
    /// break; anything else has nothing.
    fn controls(&self) -> &'static [&'static str] {
        match self.terminal() {
            Some(_) => &["break"],
            None => &[],
        }
    }

    /// break sends a break condition, as expect(1)'s send -break does.
    fn control(
        &mut self,
        action: &str,
        args: &[crate::cmd::ControlArg],
    ) -> Result<(), ExpectbExecutorError> {
        let fd = match (action, self.terminal()) {
            ("break", Some(fd)) => fd,
            _ => {
                return Err(ExpectbExecutorError::Control(format!(
                    "this I/O object has no action \"{}\"",
                    action
                )))
            }
        };
        if !args.is_empty() {
            return Err(ExpectbExecutorError::Control(
                "break takes no arguments".to_string(),
            ));
        }
        // 0 is the standard length, from a quarter to half a second
        tcsendbreak(fd, 0)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{FdIo, LineSettings};
    use crate::io::Io;
    use crate::test_util::TestDir;
    use std::fs;
    use std::fs::File;
    use std::io::{Read, Write};
    use std::os::unix::io::FromRawFd;
    use std::process::{Command, Stdio};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    /// Make a test's own directory, numbered, so that the tests run at
    /// once in this process each have one.
    ///
    /// # Returns
    ///
    /// The directory.
    fn test_dir() -> TestDir {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        TestDir::new(format!(
            "libexpectb-fdio-{}",
            NEXT.fetch_add(1, Ordering::SeqCst)
        ))
    }

    /// Read from an I/O object until a given number of bytes has come.
    ///
    /// # Arguments
    ///
    /// * `io`  - The I/O object
    /// * `len` - The number of bytes wanted
    ///
    /// # Returns
    ///
    /// The bytes, which may be fewer if the input ends or times out.
    fn read_some(io: &mut Box<dyn Io>, len: usize) -> Vec<u8> {
        let mut got = Vec::new();
        let mut buf = [0u8; 64];
        while got.len() < len {
            match io.read(&mut buf, Some(Duration::from_secs(5))).unwrap() {
                None | Some(0) => break,
                Some(n) => got.extend_from_slice(&buf[..n]),
            }
        }
        got
    }

    #[test]
    fn test_file() {
        let dir = test_dir();
        fs::write(dir.file("in"), b"hello").unwrap();
        let input = dir.file("in");
        let output = dir.file("out");
        let mut io = FdIo::file("", &[&input, &output]).unwrap();
        assert_eq!(read_some(&mut io, 5), b"hello");
        // The end of the file is the end of the input
        let mut buf = [0u8; 8];
        assert_eq!(io.read(&mut buf, None).unwrap(), Some(0));
        io.write(b"ok").unwrap();
        drop(io);
        assert_eq!(fs::read(&output).unwrap(), b"ok");

        // Without an output file, output is thrown away
        let mut io = FdIo::file("", &[&input]).unwrap();
        assert_eq!(io.write(b"gone").unwrap(), 4);
        assert!(FdIo::file("", &[]).is_err());
        assert!(FdIo::file("x", &[&input]).is_err());
    }

    #[test]
    fn test_fifo() {
        use nix::sys::inotify::{AddWatchFlags, InitFlags, Inotify};
        let dir = test_dir();
        let ours_in = dir.file("in");
        let ours_out = dir.file("out");
        assert!(FdIo::fifo("", &[&ours_in, &ours_out]).is_err());

        // The other end, in a thread: it echoes a line back. It opens its
        // FIFOs only once they exist, which "create" makes them: it is
        // told of each as it is made, by inotify, watching from before
        let (peer_in, peer_out) = (ours_out.clone(), ours_in.clone());
        let made = Inotify::init(InitFlags::empty()).unwrap();
        made.add_watch(dir.path.as_path(), AddWatchFlags::IN_CREATE)
            .unwrap();
        let peer = std::thread::spawn(move || {
            let mut left = 2;
            while left > 0 {
                left -= made.read_events().unwrap().len();
            }
            let mut reader = fs::File::open(&peer_in).unwrap();
            let mut writer =
                fs::OpenOptions::new().write(true).open(&peer_out).unwrap();
            let mut buf = [0u8; 5];
            reader.read_exact(&mut buf).unwrap();
            writer.write_all(&buf).unwrap();
        });

        let mut io = FdIo::fifo("create", &[&ours_in, &ours_out]).unwrap();
        io.write(b"ping\n").unwrap();
        assert_eq!(read_some(&mut io, 5), b"ping\n");
        peer.join().unwrap();
        // The other end has closed its FIFO, so the input ends
        let mut buf = [0u8; 8];
        assert_eq!(
            io.read(&mut buf, Some(Duration::from_secs(5))).unwrap(),
            Some(0)
        );
        assert!(FdIo::fifo("bogus", &[&ours_in, &ours_out]).is_err());
    }

    #[test]
    fn test_tty() {
        // A pseudo-terminal pair stands in for a serial line: the test is
        // the other end, on the master side
        let pty = nix::pty::openpty(None, None).unwrap();
        let slave = nix::unistd::ttyname(pty.slave).unwrap();
        let slave = slave.to_str().unwrap();
        let mut io = FdIo::tty("115200:8n1", &[slave]).unwrap();

        io.write(b"hi\n").unwrap();
        let mut buf = [0u8; 3];
        let mut got = 0;
        while got < 3 {
            got += nix::unistd::read(pty.master, &mut buf[got..]).unwrap();
        }
        // Raw mode: what was sent arrives as it is, with no CR added
        assert_eq!(&buf, b"hi\n");
        nix::unistd::write(pty.master, b"ECHO\n").unwrap();
        assert_eq!(read_some(&mut io, 5), b"ECHO\n");
        // Nothing more comes, so the read times out
        let mut buf = [0u8; 8];
        assert_eq!(
            io.read(&mut buf, Some(Duration::from_millis(50))).unwrap(),
            None
        );

        assert!(FdIo::tty("9600:9n1", &[slave]).is_err());
        assert!(FdIo::tty("", &[]).is_err());
        let _ = nix::unistd::close(pty.master);
        let _ = nix::unistd::close(pty.slave);
    }

    #[test]
    fn test_pipe() {
        // cat echoes what it is sent
        let mut io = FdIo::pipe("", &["cat"]).unwrap();
        io.write(b"ping\n").unwrap();
        assert_eq!(read_some(&mut io, 5), b"ping\n");
        drop(io);

        // With stderr, the program's standard error comes through too
        let mut io =
            FdIo::pipe("stderr", &["sh", "-c", "echo out; echo err >&2"])
                .unwrap();
        let mut got = read_some(&mut io, 8);
        got.sort();
        let mut want = b"out\nerr\n".to_vec();
        want.sort();
        assert_eq!(got, want);
        // The program has ended, so the input ends
        let mut buf = [0u8; 8];
        assert_eq!(
            io.read(&mut buf, Some(Duration::from_secs(5))).unwrap(),
            Some(0)
        );
        drop(io);

        // One that finishes when its input closes is waited for only
        // until it does, not for the second one that doesn't is given
        let io = FdIo::pipe("", &["cat"]).unwrap();
        let started = std::time::Instant::now();
        drop(io);
        assert!(started.elapsed() < Duration::from_millis(500));

        // A program that doesn't finish when its input closes is killed
        let io = FdIo::pipe("", &["sleep", "60"]).unwrap();
        let started = std::time::Instant::now();
        drop(io);
        assert!(started.elapsed() < Duration::from_secs(10));

        assert!(FdIo::pipe("", &[]).is_err());
        assert!(FdIo::pipe("bogus", &["cat"]).is_err());
        assert!(FdIo::pipe("", &["/nonexistent/program"]).is_err());
    }

    #[test]
    fn test_fd() {
        // A pseudo-terminal, with a program on one side run outside the
        // I/O object, as a wrapper would run it
        let pty = nix::pty::openpty(None, None).unwrap();
        // SAFETY: openpty() gave both descriptors, which nothing else owns
        let slave = unsafe { File::from_raw_fd(pty.slave) };
        let mut program = Command::new("sh")
            .args(["-c", "read x; printf \"[%s]\" \"$x\""])
            .stdin(Stdio::from(slave.try_clone().unwrap()))
            .stdout(Stdio::from(slave.try_clone().unwrap()))
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        drop(slave);
        let fd = pty.master.to_string();
        let mut io = FdIo::fd("", &[&fd]).unwrap();
        nix::unistd::close(pty.master).unwrap();
        // The terminal turns a return into a newline, and echoes it
        io.write(b"hi\r").unwrap();
        let got = read_some(&mut io, 8);
        assert!(
            got.ends_with(b"[hi]"),
            "{:?}",
            String::from_utf8_lossy(&got)
        );
        program.wait().unwrap();
        // With the program gone, the input ends
        let mut buf = [0u8; 8];
        assert_eq!(
            io.read(&mut buf, Some(Duration::from_secs(5))).unwrap(),
            Some(0)
        );

        assert!(FdIo::fd("", &[]).is_err());
        assert!(FdIo::fd("", &["1", "2", "3"]).is_err());
        assert!(FdIo::fd("x", &["0"]).is_err());
        assert!(FdIo::fd("", &["minus"]).is_err());
        assert!(FdIo::fd("", &["-1"]).is_err());
        assert!(FdIo::fd("", &["999"]).is_err());
    }

    #[test]
    fn test_stdio_arguments() {
        assert!(FdIo::stdio("", &[]).is_ok());
        assert!(FdIo::stdio("x", &[]).is_err());
        assert!(FdIo::stdio("", &["x"]).is_err());
    }

    #[test]
    fn test_line_settings() {
        use termios::os::linux::B115200;
        let full = LineSettings::parse("115200:8:n:1").unwrap();
        assert_eq!(full.speed, Some(B115200));
        assert_eq!(
            (full.data, full.parity, full.two_stop, full.flow),
            (Some(8), Some('n'), Some(false), None)
        );
        assert_eq!(LineSettings::parse("115200:8N1").unwrap(), full);
        let flow = LineSettings::parse("9600:7e2:rtscts").unwrap();
        assert_eq!(
            (flow.data, flow.parity, flow.two_stop, flow.flow),
            (Some(7), Some('e'), Some(true), Some("rtscts"))
        );
        let speed_only = LineSettings::parse("9600").unwrap();
        assert_eq!(speed_only.data, None);
        assert_eq!(LineSettings::parse("").unwrap(), LineSettings::default());
        assert!(LineSettings::parse("5:1.5").is_err());
        assert!(LineSettings::parse("9600:5:n:1.5").is_ok());
        for bad in ["12345", "9600:9n1", "9600:8x1", "9600:8n3", "9600:8:n"] {
            assert!(LineSettings::parse(bad).is_err(), "{} parsed", bad);
        }
    }
}
