/// Definitions of data for send command
use std::fmt;

use crate::Expectb;
use crate::ExpectbExecutorError;

// Data for sending a single byte. This lets us check types
// properly, but we really pull the u8 value for internal
// use because that way we can write a vector of u8 values
// without converting from a vector of SendBytes.
#[derive(Clone, Debug)]
pub struct SendByte {
    byte: u8,
}

impl SendByte {
    pub fn new(byte: u8) -> SendByte {
        SendByte { byte }
    }
}

// Definition of one piece of a send expression
#[derive(Clone, Debug)]
pub struct SendLiteral {
    bytes: Vec<u8>,
}

impl SendLiteral {
    pub fn new() -> SendLiteral {
        SendLiteral {
            bytes: Vec::<u8>::new(),
        }
    }

    pub fn push(&mut self, byte: SendByte) {
        self.bytes.push(byte.byte);
    }

    pub fn append(&mut self, literal: &mut SendLiteral) {
        self.bytes.append(&mut literal.bytes);
    }

    pub fn append_bytes(&mut self, bytes: &[SendByte]) {
        for byte in bytes {
            self.push(SendByte { byte: byte.byte });
        }
    }
}

impl Default for SendLiteral {
    fn default() -> Self {
        Self::new()
    }
}

// Expression holding data used for the send command
#[derive(Clone, Debug)]
pub struct SendExpr {
    pub bytes: Vec<u8>,
}

impl SendExpr {
    pub fn new() -> SendExpr {
        SendExpr {
            bytes: Vec::<u8>::new(),
        }
    }

    pub fn append(&mut self, literal: &mut SendLiteral) {
        self.bytes.append(&mut literal.bytes);
    }

    // Return the length in SendByte
    pub fn len(&self) -> usize {
        self.bytes.len()
    }

    // Whether there are no bytes to send
    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }

    pub fn write(
        &self,
        expectb: &mut Expectb,
    ) -> Result<usize, ExpectbExecutorError> {
        let size = expectb.io.write(&self.bytes)?;
        if size != self.bytes.len() {
            return Err(ExpectbExecutorError::IoSizeError(
                self.bytes.len(),
                size,
            ));
        }
        Ok(size)
    }
}

impl Default for SendExpr {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Display for SendExpr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", crate::hex_string(&self.bytes))
    }
}
