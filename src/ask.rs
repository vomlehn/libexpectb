//! Asking the person at the terminal for a line, for expect_tty and
//! expect_tty_secret, as an expect(1) script does with expect_tty and,
//! for a password, stty -echo.

use crate::ExpectbExecutorError;
use std::fs::OpenOptions;
use std::io::{Read, Write};
use std::os::unix::io::AsRawFd;
use termios::{tcsetattr, Termios, ECHO, TCSANOW};

/// Puts a terminal's echo back as it was when dropped, however the read
/// ends.
struct EchoOff {
    /// The terminal's file descriptor
    fd: i32,
    /// The settings before echo was turned off
    saved: Termios,
}

impl Drop for EchoOff {
    fn drop(&mut self) {
        // Nothing can be done if this fails
        let _ = tcsetattr(self.fd, TCSANOW, &self.saved);
    }
}

/// Ask the person at the terminal for a line: print the prompt on
/// /dev/tty and read a line from it. Nothing is allocated if the buffer
/// has room for the line.
///
/// # Arguments
///
/// * `prompt` - Writes what to print first
/// * `secret` - True to turn echo off while the line is typed, and print a
///              newline after it
/// * `max`    - The longest line taken, or None for no limit
/// * `line`   - Where the line goes, without its newline
///
/// # Errors
///
/// Returns an error if there is no terminal, the prompt can't be written,
/// the input ends first, or the line is longer than `max`.
pub fn expect_tty(
    prompt: impl FnOnce(&mut dyn Write) -> std::io::Result<()>,
    secret: bool,
    max: Option<usize>,
    line: &mut Vec<u8>,
) -> Result<(), ExpectbExecutorError> {
    let mut tty = OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/tty")
        .map_err(|e| {
            ExpectbExecutorError::IoSpec(format!(
                "there is no terminal to ask on ({}); give the value with \
                 env instead",
                e
            ))
        })?;
    // Echo goes off before the prompt is printed, so that a secret typed
    // as soon as the prompt shows, or pasted, is never echoed
    let _echo = if secret {
        let fd = tty.as_raw_fd();
        let saved = Termios::from_fd(fd)?;
        let mut quiet = saved;
        quiet.c_lflag &= !ECHO;
        tcsetattr(fd, TCSANOW, &quiet)?;
        Some(EchoOff { fd, saved })
    } else {
        None
    };
    prompt(&mut tty)?;
    tty.flush()?;

    line.clear();
    let mut byte = [0u8; 1];
    loop {
        match tty.read(&mut byte)? {
            0 => {
                return Err(ExpectbExecutorError::IoSpec(
                    "the input ended before a line was typed".to_string(),
                ))
            }
            _ if byte[0] == b'\n' => break,
            _ => {
                line.push(byte[0]);
                if max.map_or(false, |max| line.len() > max) {
                    return Err(ExpectbExecutorError::IoSpec(format!(
                        "the line typed is longer than --expect-tty-max, {} \
                         bytes",
                        max.unwrap()
                    )));
                }
            }
        }
    }
    if line.last() == Some(&b'\r') {
        line.pop();
    }
    if secret {
        tty.write_all(b"\n")?;
    }
    Ok(())
}

/// Tell the person at the terminal something: write it to /dev/tty, so
/// that it reaches them whatever standard output and standard error are,
/// or to standard error if there is no terminal, as under cron.
///
/// # Arguments
///
/// * `text` - Writes what to write
///
/// # Errors
///
/// Returns an error if the writing fails.
pub fn send_tty(
    text: impl FnOnce(&mut dyn Write) -> std::io::Result<()>,
) -> Result<(), ExpectbExecutorError> {
    match OpenOptions::new().write(true).open("/dev/tty") {
        Ok(mut tty) => {
            text(&mut tty)?;
            tty.flush()?;
        }
        Err(_) => {
            let mut err = std::io::stderr();
            text(&mut err)?;
            err.flush()?;
        }
    }
    Ok(())
}
