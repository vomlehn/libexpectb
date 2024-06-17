// Definitions for buffer management

pub struct Buffer {
    max_buffer: Option<usize>,
    buffer:     Vec<u8>,
}

impl Buffer {
    pub fn new(max_buffer: Option<usize>)->Buffer {
        let mut buffer = Vec::<u8>::new();

        if let Some(len) = max_buffer {
            // FIXME: Can do better than this
            for _i in 0..len {
                buffer.push(0);
            }
        };

        Buffer {
            max_buffer: max_buffer,
            buffer:     buffer,
        }
    }

    // If a maximum buffer size was not specified, grow the buffer to the
    // given size
    pub fn resize(&mut self, new_len: usize) {
        if self.max_buffer.is_none() || self.buffer.len() >= new_len {
            return;
        }

        // FIXME: there is a better way to do this
        for _i in self.buffer.len()..new_len {
            self.buffer.push(0);
        }
    }
}
