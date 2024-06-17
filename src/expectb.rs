// Buffer I/O and matching

use crate::error::Error;

trait ExpectB {
    fn read(buffer: &[u8], size: usize)->Result<usize, Error>;
    fn write(buffer: &mut[u8], size: usize)->
        Result<usize, Error>;
    fn is_match()->bool;
}
