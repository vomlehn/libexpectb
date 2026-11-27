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
/// /dev/tty and read a line from it.
///
/// # Arguments
///
/// * `prompt` - What to print first
/// * `secret` - True to turn echo off while the line is typed, and print a
///              newline after it
/// * `max`    - The longest line taken, or None for no limit
///
/// # Returns
///
/// The line, without its newline.
///
/// # Errors
///
/// Returns an error if there is no terminal, the input ends first, or the
/// line is longer than `max`.
pub fn expect_tty(
    prompt: &[u8],
    secret: bool,
    max: Option<usize>,
) -> Result<Vec<u8>, ExpectbExecutorError> {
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
    tty.write_all(prompt)?;
    tty.flush()?;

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

    let mut line = Vec::new();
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
    Ok(line)
}

/// Tell the person at the terminal something: write it to /dev/tty, so
/// that it reaches them whatever standard output and standard error are,
/// or to standard error if there is no terminal, as under cron.
///
/// # Arguments
///
/// * `text` - What to write
///
/// # Errors
///
/// Returns an error if the writing fails.
pub fn send_tty(text: &[u8]) -> Result<(), ExpectbExecutorError> {
    match OpenOptions::new().write(true).open("/dev/tty") {
        Ok(mut tty) => {
            tty.write_all(text)?;
            tty.flush()?;
        }
        Err(_) => {
            let mut err = std::io::stderr();
            err.write_all(text)?;
            err.flush()?;
        }
    }
    Ok(())
}
