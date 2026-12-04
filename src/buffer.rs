//! The input buffer: room for one read, allocated once.
//!
//! The matcher looks at each byte as it arrives, so the buffer only holds
//! the bytes of the latest read that no command has looked at yet. A new
//! read is only made once every buffered byte has been used.

/// A buffer holding the unused bytes of the latest read.
pub struct Buffer {
    /// Room for one read, or more, once bytes a command peeked at have
    /// been put back
    data: Box<[u8]>,
    /// The size of a read
    read_size: usize,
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
            read_size: size.max(1),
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
        self.read_size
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

    /// Mark every unused byte as used, dropping them: the rest of a
    /// datagram a command failed to match.
    pub fn discard(&mut self) {
        self.head = self.tail;
    }

    /// Give back bytes that were advanced over, so that they are looked at
    /// again: the bytes after the end of a match, which the next command
    /// should see.
    ///
    /// # Arguments
    ///
    /// * `len` - The number of bytes to give back
    ///
    /// # Panics
    ///
    /// Panics if more bytes are given back than are in the buffer before
    /// its head.
    pub fn rewind(&mut self, len: usize) {
        assert!(len <= self.head, "rewound past the start of the buffer");
        self.head -= len;
    }

    /// Put bytes back in front of the unused ones, so that they are looked
    /// at again: what a command that peeks matched. Bytes still in the
    /// buffer before its head are reused; others, from earlier reads, are
    /// put in the room past a read that reserve() made, and only if there
    /// isn't enough does the buffer grow, as an unbounded capture grows.
    ///
    /// # Arguments
    ///
    /// * `bytes` - The bytes, which must end where the unused bytes begin
    pub fn unread(&mut self, bytes: &[u8]) {
        if bytes.len() <= self.head {
            self.head -= bytes.len();
            return;
        }
        let unused = self.tail - self.head;
        let needed = bytes.len() + unused;
        if needed > self.data.len() {
            let mut data =
                vec![0u8; needed.max(self.read_size)].into_boxed_slice();
            data[bytes.len()..needed]
                .copy_from_slice(&self.data[self.head..self.tail]);
            self.data = data;
        } else {
            self.data.copy_within(self.head..self.tail, bytes.len());
        }
        self.data[..bytes.len()].copy_from_slice(bytes);
        self.head = 0;
        self.tail = needed;
    }

    /// Make room past a read for bytes given back by unread(), so that
    /// giving back this many, with a read's worth unused, allocates nothing.
    ///
    /// # Arguments
    ///
    /// * `extra` - The most bytes given back at once
    pub fn reserve(&mut self, extra: usize) {
        let want = self.read_size + extra;
        if want > self.data.len() {
            let mut data = vec![0u8; want].into_boxed_slice();
            data[self.head..self.tail]
                .copy_from_slice(&self.data[self.head..self.tail]);
            self.data = data;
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
        &mut self.data[..self.read_size]
    }

    /// Record how many bytes a read into space() put in the buffer.
    ///
    /// # Arguments
    ///
    /// * `len` - The number of bytes read
    pub fn filled(&mut self, len: usize) {
        self.head = 0;
        self.tail = len.min(self.read_size);
    }
}
