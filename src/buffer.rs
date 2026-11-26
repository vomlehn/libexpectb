//! The input buffer: room for one read, allocated once.
//!
//! The matcher looks at each byte as it arrives, so the buffer only holds
//! the bytes of the latest read that no command has looked at yet. A new
//! read is only made once every buffered byte has been used.

/// A buffer holding the unused bytes of the latest read.
pub struct Buffer {
    /// Room for one read
    data: Box<[u8]>,
    /// The index of the next unused byte
    head: usize,
    /// The index just past the last byte read
    tail: usize,
}

impl Buffer {
    /// Make an empty buffer.
    ///
    /// # Arguments
    ///
    /// * `size` - The size of a read, at least 1
    ///
    /// # Returns
    ///
    /// The buffer.
    pub fn new(size: usize) -> Buffer {
        Buffer {
            data: vec![0u8; size.max(1)].into_boxed_slice(),
            head: 0,
            tail: 0,
        }
    }

    /// Give the size of a read.
    ///
    /// # Returns
    ///
    /// The number of bytes the buffer holds.
    pub fn size(&self) -> usize {
        self.data.len()
    }

    /// Give the next unused byte without using it.
    ///
    /// # Returns
    ///
    /// The byte, or None if every byte has been used.
    pub fn peek(&self) -> Option<u8> {
        match self.head < self.tail {
            true => Some(self.data[self.head]),
            false => None,
        }
    }

    /// Mark the next byte as used.
    pub fn advance(&mut self) {
        if self.head < self.tail {
            self.head += 1;
        }
    }

    /// Give the unused bytes.
    ///
    /// # Returns
    ///
    /// The bytes that have been read but not used.
    pub fn unused(&self) -> &[u8] {
        &self.data[self.head..self.tail]
    }

    /// Empty the buffer and give all of it to be read into. It must have
    /// no unused bytes.
    ///
    /// # Returns
    ///
    /// The whole buffer.
    pub fn space(&mut self) -> &mut [u8] {
        debug_assert!(self.head == self.tail, "buffer has unused bytes");
        self.head = 0;
        self.tail = 0;
        &mut self.data
    }

    /// Record how many bytes a read into space() put in the buffer.
    ///
    /// # Arguments
    ///
    /// * `len` - The number of bytes read
    pub fn filled(&mut self, len: usize) {
        self.head = 0;
        self.tail = len.min(self.data.len());
    }
}
