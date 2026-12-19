//! Fixed-capacity ring log for early boot.
//!
//! Early boot has no heap and possibly no working console yet, but
//! "what did it print before it died" is the first question after
//! every hang. A ring buffer in BSS captures the boot log; once the
//! serial port / framebuffer console are up, the log is replayed.
//! Overflow drops the oldest bytes and counts them, so a truncated
//! log says so instead of silently pretending to be complete.

pub struct RingLog<const N: usize> {
    buf: [u8; N],
    /// Index of the next byte to write.
    head: usize,
    /// Total bytes ever written (may exceed N).
    written: u64,
}

impl<const N: usize> RingLog<N> {
    pub const fn new() -> Self {
        RingLog {
            buf: [0; N],
            head: 0,
            written: 0,
        }
    }

    pub fn write_byte(&mut self, b: u8) {
        if N == 0 {
            return;
        }
        self.buf[self.head] = b;
        self.head = (self.head + 1) % N;
        self.written = self.written.saturating_add(1);
    }

    pub fn write_str(&mut self, s: &str) {
        for &b in s.as_bytes() {
            self.write_byte(b);
        }
    }

    /// Bytes currently retained.
    pub fn len(&self) -> usize {
        core::cmp::min(self.written, N as u64) as usize
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Bytes lost to overflow.
    pub fn dropped(&self) -> u64 {
        self.written.saturating_sub(N as u64)
    }

    /// Copy retained bytes, oldest first, into `out`; returns count.
    pub fn read_into(&self, out: &mut [u8]) -> usize {
        let len = self.len().min(out.len());
        if len == 0 {
            return 0;
        }
        // Oldest retained byte sits at head-len (mod N); when the
        // buffer never wrapped, that is simply 0.
        let start = (self.head + N - self.len()) % N;
        for i in 0..len {
            out[i] = self.buf[(start + i) % N];
        }
        len
    }
}

impl<const N: usize> Default for RingLog<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> core::fmt::Write for RingLog<N> {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        RingLog::write_str(self, s);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::fmt::Write as _;

    #[test]
    fn retains_in_order_until_full() {
        let mut log = RingLog::<8>::new();
        log.write_str("hello");
        let mut out = [0u8; 8];
        let n = log.read_into(&mut out);
        assert_eq!(&out[..n], b"hello");
        assert_eq!(log.dropped(), 0);
    }

    #[test]
    fn overflow_drops_oldest_and_counts() {
        let mut log = RingLog::<8>::new();
        write!(log, "0123456789ABC").unwrap();
        let mut out = [0u8; 8];
        let n = log.read_into(&mut out);
        assert_eq!(&out[..n], b"56789ABC");
        assert_eq!(log.dropped(), 5);
    }
}
