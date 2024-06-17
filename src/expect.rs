// Atomic pieces used for the expect and other matching
// commands

use std::fmt;

use crate::ExpectbExecutorError;

// ExpectByte - The regex strings used to match incoming data
//  are all in Unicode, so the minimal unit required to handle
//  a byte consists of a char value and a u8 mask. The byte
//  value must never exceed 0xff
#[derive(Clone, Debug)]
pub struct ExpectByte {
    byte:   char,
    mask:   u8,
}

impl ExpectByte {
    // Create a new ExpectByte.
    pub fn new(byte: u8, mask: u8)->ExpectByte {
        ExpectByte {
            byte: byte as char,
            mask: mask,
        }
    }
}

impl PartialEq for ExpectByte {
    fn eq(&self, r: &ExpectByte)->bool {
        self.byte as u8 == (r.byte as u8 & self.mask)
    }
}

// ExpectLiteral - data and masks
// bytes:   A vector of data to be compared with the input
//          data after the input has been masked. This is
//          a vector of UTF-8 characters
// masks:   A vector of bytes to be used to mask off input
//          data before comparing with the literal data in
//          bytes.
#[derive(Clone, Debug)]
pub struct ExpectLiteral {
    bytes:    Vec<char>,
    masks:    Vec<u8>,
}

impl ExpectLiteral {
    pub fn new()->ExpectLiteral {
        ExpectLiteral {
            bytes:   Vec::<char>::new(),
            masks:   Vec::<u8>::new(),
        }
    }

    pub fn push(&mut self, expect_byte: ExpectByte) {
        self.bytes.push(expect_byte.byte);
        self.masks.push(expect_byte.mask);
    }

    pub fn append(&mut self, literal: &mut ExpectLiteral) {
        self.bytes.append(&mut literal.bytes);
        self.masks.append(&mut literal.masks);
    }

    pub fn append_bytes(&mut self, string: &[u8]) {
        for byte in string {
            self.push(ExpectByte::new(*byte, 0xffu8));
        }
    }
}

impl PartialEq for ExpectLiteral {
    fn eq(&self, r: &ExpectLiteral)->bool {
        self.bytes == r.bytes && self.masks == r.masks
    }
}

// Expression holding data used for the send command
#[derive(Clone, Debug)]
pub struct ExpectExpr {
	pub bytes:	Vec<char>,
	pub masks:	Vec<u8>,
}

impl ExpectExpr {
    pub fn new()->ExpectExpr {
        ExpectExpr {
            bytes:  Vec::<char>::new(),
            masks:  Vec::<u8>::new(),
        }
    }

    // For now, ExpectLiterals are all just vectors of bytes, so add them
    // on to the end
    pub fn append(&mut self, literal: &mut ExpectLiteral) {
        self.bytes.append(&mut literal.bytes);
        self.masks.append(&mut literal.masks);
    }

    // Return the length in u8s
    pub fn len(&self)->usize {
        self.bytes.len()
    }

    pub fn match_len(&self)->Result<usize, ExpectbExecutorError> {
        Ok(0)
    }

/* Remove this
    pub fn write(&self, expectb: &mut Expectb)->Result<usize, ExpectbExecutorError> {
        let size = expectb.io.write(&self.bytes)?;
        if size != self.bytes.len() {
            return Err(ExpectbExecutorError::IoSizeError(self.bytes.len(), size));
        }
        Ok(size)
    }
*/
}

impl fmt::Display for ExpectExpr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>)->fmt::Result {

        if let Err(e) = write!(f, "[") {
            return Err(e);
        }

        let mut sep = "";

        for (byte, mask) in self.bytes.iter().zip(self.masks.iter()) {
            let res = write!(f, "{}{}:{}", sep, byte, mask);
            if let Err(e) = res {
                return Err(e);
            }
            sep = ", ";
        }

        write!(f, "]")
    }
}

impl PartialEq<[u8]> for ExpectExpr {
    fn eq(&self, r: &[u8])->bool {
        for (l_byte, r_byte) in self.bytes.iter().zip(r) {
            if *l_byte != *r_byte as char {
                return false;
            }
        }
        return true;
     }
}
 
impl PartialEq<ExpectExpr> for &[u8] {
    fn eq(&self, r: &ExpectExpr)->bool {
        self == r
    }
}
