//! An interactive session: once a script has finished, copy what the user
//! types to the I/O object, and what the I/O object sends to the user,
//! until one of them ends, as expect(1)'s interact does.

use crate::io::Io;
use crate::ExpectbExecutorError;
use nix::errno::Errno;
use nix::poll::{poll, PollFd, PollFlags};
use std::io::Write;
use std::os::unix::io::RawFd;
use std::time::Duration;
use termios::{cfmakeraw, tcsetattr, Termios, TCSANOW};

/// The size of each copy, in either direction
const COPY_SIZE: usize = 4096;

/// The file descriptor of standard input
const STDIN: RawFd = 0;

/// Puts a terminal into raw mode, and puts it back as it was when dropped,
/// however the session ends.
struct RawMode {
    /// The terminal's file descriptor
    fd: RawFd,
    /// The terminal's settings before raw mode
    saved: Termios,
}

impl RawMode {
    /// Put a terminal into raw mode, so that each key the user types is
    /// passed on at once, with no echo, and special keys such as Ctrl-C
    /// go to the other end rather than to expectb.
    ///
    /// # Arguments
    ///
    /// * `fd` - The terminal's file descriptor
    ///
    /// # Returns
    ///
    /// The guard, or None if `fd` isn't a terminal.
    ///
    /// # Errors
    ///
    /// Returns an error if the terminal's settings can't be changed.
    fn enter(fd: RawFd) -> Result<Option<RawMode>, ExpectbExecutorError> {
        if !nix::unistd::isatty(fd).unwrap_or(false) {
            return Ok(None);
        }
        let saved = Termios::from_fd(fd)?;
        let mut raw = saved;
        cfmakeraw(&mut raw);
        tcsetattr(fd, TCSANOW, &raw)?;
        Ok(Some(RawMode { fd, saved }))
    }
}

impl Drop for RawMode {
    fn drop(&mut self) {
        // Nothing can be done if this fails, and the session is over
        let _ = tcsetattr(self.fd, TCSANOW, &self.saved);
    }
}

/// Copy between the user and an I/O object until the I/O object ends.
/// When standard input ends first, which only happens when it isn't a
/// terminal, since a terminal in raw mode passes Ctrl-D on as a byte, the
/// I/O object's output is still shown until it ends too.
///
/// # Arguments
///
/// * `io`       - The I/O object
/// * `leftover` - Input the script read but didn't consume, which is shown
///                to the user first
///
/// # Errors
///
/// Returns an error if the I/O object has no file descriptor to wait on,
/// or if a read or write fails.
pub fn interact(
    io: &mut dyn Io,
    leftover: &[u8],
) -> Result<(), ExpectbExecutorError> {
    let io_fd = io.raw_fd().ok_or(ExpectbExecutorError::CantInteract)?;
    let mut stdout = std::io::stdout();
    stdout.write_all(leftover)?;
    stdout.flush()?;

    let raw = RawMode::enter(STDIN)?;
    let mut buf = vec![0u8; COPY_SIZE];
    let mut stdin_open = true;

    loop {
        // A negative descriptor is ignored by poll, once stdin has ended
        let stdin_fd = if stdin_open { STDIN } else { -1 };
        let mut fds = [
            PollFd::new(stdin_fd, PollFlags::POLLIN),
            PollFd::new(io_fd, PollFlags::POLLIN),
        ];
        match poll(&mut fds, -1) {
            Err(Errno::EINTR) => continue,
            Err(e) => return Err(std::io::Error::from(e).into()),
            Ok(_) => {}
        }
        let ready = |fd: &PollFd| {
            fd.revents().map_or(false, |r| {
                r.intersects(
                    PollFlags::POLLIN | PollFlags::POLLHUP | PollFlags::POLLERR,
                )
            })
        };

        if ready(&fds[1]) {
            match io.read(&mut buf, Some(Duration::from_millis(1)))? {
                None => {}
                Some(0) => return Ok(()),
                Some(n) => {
                    stdout.write_all(&buf[..n])?;
                    stdout.flush()?;
                }
            }
        }
        if stdin_open && ready(&fds[0]) {
            // Read the descriptor itself: std::io::stdin() keeps a buffer
            // of its own, which poll can't see
            let n = match nix::unistd::read(STDIN, &mut buf) {
                Err(Errno::EINTR) => continue,
                Err(e) => return Err(std::io::Error::from(e).into()),
                Ok(n) => n,
            };
            if n == 0 {
                stdin_open = false;
                continue;
            }
            // In raw mode Enter is a return; a program on a pipe wants the
            // newline a pseudo-terminal would have made of it
            if raw.is_some() && io.enter_is_newline() {
                for byte in &mut buf[..n] {
                    if *byte == b'\r' {
                        *byte = b'\n';
                    }
                }
            }
            let mut sent = 0;
            while sent < n {
                sent += io.write(&buf[sent..n])?;
            }
        }
    }
}
