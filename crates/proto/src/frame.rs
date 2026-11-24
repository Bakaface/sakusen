//! JSON-lines framing shared by the daemon and its clients.
//!
//! The buffer is fed whatever a socket read returned, so callers can read
//! with a cancel-safe `read` inside `select!`: a cancelled read loses no
//! bytes.

/// The longest line either side accepts, newline excluded.
pub const MAX_LINE: usize = 10 * 1024 * 1024;

/// A line grew past [`MAX_LINE`]; the connection must end.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("message line exceeds {MAX_LINE} bytes")]
pub struct FrameTooLong;

/// Accumulates bytes and splits them into newline-terminated lines.
#[derive(Debug, Default)]
pub struct LineBuffer {
    buf: Vec<u8>,
    /// Bytes at the front of `buf` already known to hold no newline.
    scanned: usize,
}

impl LineBuffer {
    pub fn new() -> LineBuffer {
        LineBuffer::default()
    }

    /// Appends bytes read from the socket.
    pub fn push(&mut self, bytes: &[u8]) {
        self.buf.extend_from_slice(bytes);
    }

    /// Takes the next complete line without its newline, if one is buffered.
    pub fn next_line(&mut self) -> Result<Option<Vec<u8>>, FrameTooLong> {
        let unscanned = self.buf.get(self.scanned..).unwrap_or_default();
        match unscanned.iter().position(|&b| b == b'\n') {
            Some(offset) => {
                let end = self.scanned + offset;
                if end > MAX_LINE {
                    return Err(FrameTooLong);
                }
                let mut line: Vec<u8> = self.buf.drain(..=end).collect();
                line.pop();
                self.scanned = 0;
                Ok(Some(line))
            }
            None => {
                self.scanned = self.buf.len();
                if self.buf.len() > MAX_LINE {
                    return Err(FrameTooLong);
                }
                Ok(None)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_lines_across_pushes() {
        let mut b = LineBuffer::new();
        b.push(b"ab");
        assert_eq!(b.next_line().unwrap(), None);
        b.push(b"c\nde\nf");
        assert_eq!(b.next_line().unwrap(), Some(b"abc".to_vec()));
        assert_eq!(b.next_line().unwrap(), Some(b"de".to_vec()));
        assert_eq!(b.next_line().unwrap(), None);
        b.push(b"\n");
        assert_eq!(b.next_line().unwrap(), Some(b"f".to_vec()));
    }

    #[test]
    fn rejects_overlong_lines() {
        let mut b = LineBuffer::new();
        b.push(&vec![b'x'; MAX_LINE]);
        assert_eq!(b.next_line().unwrap(), None);
        b.push(b"x");
        assert_eq!(b.next_line(), Err(FrameTooLong));

        let mut b = LineBuffer::new();
        let mut line = vec![b'x'; MAX_LINE];
        line.push(b'\n');
        b.push(&line);
        assert_eq!(b.next_line().unwrap().map(|l| l.len()), Some(MAX_LINE));
    }
}
