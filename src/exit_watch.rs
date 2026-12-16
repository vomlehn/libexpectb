//! Waiting for a process to exit, with a deadline, and killing it,
//! without a polling loop: through a Linux pidfd, which poll() finds
//! readable once the process has exited, and which names that process
//! alone, so a signal sent through it can't reach another that has since
//! taken its process id. Needs Linux 5.3 or later.

use nix::errno::Errno;
use nix::poll::{poll, PollFd, PollFlags};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::process::Child;
use std::time::Instant;

/// A watch on a process, for waiting for it to exit and for killing it.
/// It may be sent to and shared between threads.
pub struct ExitWatch {
    /// The process's pidfd
    fd: OwnedFd,
}

impl ExitWatch {
    /// Watch a process that hasn't been waited for yet.
    ///
    /// # Arguments
    ///
    /// * `child` - The process
    ///
    /// # Returns
    ///
    /// The watch.
    ///
    /// # Errors
    ///
    /// Returns the system's error if it can't give a pidfd, as before
    /// Linux 5.3, or once the process has been waited for.
    pub fn new(child: &Child) -> std::io::Result<ExitWatch> {
        // SAFETY: pidfd_open takes a process id and flags, and gives a new
        // file descriptor, which nothing else owns, or -1
        let fd = unsafe {
            libc::syscall(libc::SYS_pidfd_open, child.id() as libc::pid_t, 0)
        };
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: fd is a file descriptor just opened, owned by nothing else
        Ok(ExitWatch {
            fd: unsafe { OwnedFd::from_raw_fd(fd as i32) },
        })
    }

    /// Wait, asleep in poll(), until the process exits or the deadline
    /// passes. The process isn't reaped: Child::wait does that after.
    ///
    /// # Arguments
    ///
    /// * `deadline` - When to give up
    ///
    /// # Returns
    ///
    /// True if it has exited, false if the deadline passed first.
    ///
    /// # Errors
    ///
    /// Returns the system's error if poll() fails for a reason other
    /// than a signal, which only resumes the wait.
    pub fn wait(&self, deadline: Instant) -> std::io::Result<bool> {
        loop {
            // Rounded up, so as not to give up before the deadline
            let left = deadline.saturating_duration_since(Instant::now());
            let ms = left.as_nanos().div_ceil(1_000_000);
            let ms = ms.min(i32::MAX as u128) as i32;
            let mut fds = [PollFd::new(self.fd.as_raw_fd(), PollFlags::POLLIN)];
            match poll(&mut fds, ms) {
                Ok(0) => return Ok(false),
                Ok(_) => return Ok(true),
                // A signal cut the sleep short: sleep for what is left
                Err(Errno::EINTR) => continue,
                Err(e) => return Err(e.into()),
            }
        }
    }

    /// Kill the process with SIGKILL, through the pidfd.
    ///
    /// # Errors
    ///
    /// Returns the system's error if the signal can't be sent; one that
    /// has exited, though not been reaped, can still be sent it.
    pub fn kill(&self) -> std::io::Result<()> {
        // SAFETY: pidfd_send_signal takes the pidfd, a signal, a NULL
        // siginfo and flags; it reads nothing else
        let sent = unsafe {
            libc::syscall(
                libc::SYS_pidfd_send_signal,
                self.fd.as_raw_fd(),
                libc::SIGKILL,
                std::ptr::null::<libc::siginfo_t>(),
                0,
            )
        };
        match sent {
            0 => Ok(()),
            _ => Err(std::io::Error::last_os_error()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};
    use std::time::Duration;

    /// The longest a test waits for a process that should exit.
    const WAIT: Duration = Duration::from_secs(30);

    /// Start cat reading a pipe the test holds open, so that it runs
    /// until the test closes the pipe or kills it.
    ///
    /// # Returns
    ///
    /// The process.
    fn cat() -> Child {
        Command::new("cat")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap()
    }

    #[test]
    fn a_running_process_runs_past_the_deadline() {
        // cat can't exit while its input is open, so the wait ends at
        // its deadline, saying so, and not before it
        let mut child = cat();
        let watch = ExitWatch::new(&child).unwrap();
        let deadline = Instant::now() + Duration::from_millis(100);
        assert!(!watch.wait(deadline).unwrap());
        assert!(Instant::now() >= deadline);
        assert!(child.try_wait().unwrap().is_none());
        // Closing its input ends it, which the wait then sees
        drop(child.stdin.take());
        assert!(watch.wait(Instant::now() + WAIT).unwrap());
        assert!(child.wait().unwrap().success());
    }

    #[test]
    fn an_exit_already_made_is_seen() {
        // A process that has exited, though not been waited for, is seen
        // at once, even with a deadline that has passed
        let mut child = cat();
        drop(child.stdin.take());
        let watch = ExitWatch::new(&child).unwrap();
        assert!(watch.wait(Instant::now() + WAIT).unwrap());
        assert!(watch.wait(Instant::now()).unwrap());
        assert!(child.wait().unwrap().success());
    }

    #[test]
    fn kill_ends_it() {
        // Killing through the watch ends the process, by SIGKILL
        use std::os::unix::process::ExitStatusExt;
        let mut child = cat();
        let watch = ExitWatch::new(&child).unwrap();
        watch.kill().unwrap();
        assert!(watch.wait(Instant::now() + WAIT).unwrap());
        assert_eq!(child.wait().unwrap().signal(), Some(libc::SIGKILL));
    }
}
