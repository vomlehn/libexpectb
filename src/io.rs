// Input- and output-related functionality

use crate::ExpectbExecutorError;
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
}

pub trait Io: Input + Output {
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
