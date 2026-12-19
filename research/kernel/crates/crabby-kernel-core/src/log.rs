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
        // Account first: a zero-capacity log drops every byte,
        // and dropped() must say so instead of reporting a
        // complete log that retained nothing.
        self.written = self.written.saturating_add(1);
        if N == 0 {
            return;
        }
        self.buf[self.head] = b;
        self.head = (self.head + 1) % N;
    }

    pub fn write_str(&mut self, s: &str) {
        let bytes = s.as_bytes();
        // Only the last N bytes can be retained; skip the rest
        // in O(1) (accounting for them) instead of doing a
        // modulo write per byte of a hostile huge string.
        if bytes.len() > N {
            let skip = bytes.len() - N;
            self.written = self.written.saturating_add(skip as u64);
            if N > 0 {
                self.head = (self.head + skip % N) % N;
            }
            for &b in &bytes[skip..] {
                self.write_byte(b);
            }
            return;
        }
        for &b in bytes {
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

    /// Copy retained bytes, oldest first, into `out`; returns
    /// count. A short `out` gets the *newest* bytes (the end of
    /// the log is what a hang investigation needs), still in
    /// oldest-first order within that window.
    pub fn read_into(&self, out: &mut [u8]) -> usize {
        let len = self.len().min(out.len());
        if len == 0 {
            return 0;
        }
        let start = (self.head + N - len) % N;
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

#[cfg(test)]
mod hostile_round4_tests {
    extern crate std;
    use super::*;

    #[test]
    fn zero_capacity_log_counts_dropped_bytes() {
        // RingLog<0> used to return early without accounting, so
        // dropped() reported 0 for a log that retained nothing —
        // a truncated log pretending to be complete.
        let mut log = RingLog::<0>::new();
        log.write_str("hello");
        log.write_byte(b'!');
        assert_eq!(log.len(), 0);
        assert!(log.is_empty());
        assert_eq!(log.dropped(), 6);
        let mut out = [0u8; 4];
        assert_eq!(log.read_into(&mut out), 0);
    }

    #[test]
    fn seeded_ring_model_matches() {
        // Model: retained = last N bytes written, dropped = rest.
        let mut state = 0x1234_5678_9ABC_DEF0u64;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        let mut log = RingLog::<16>::new();
        let mut model: std::vec::Vec<u8> = std::vec::Vec::new();
        for _ in 0..2000 {
            let n = (next() % 40) as usize;
            let chunk: std::vec::Vec<u8> = (0..n).map(|_| next() as u8).collect();
            // write_str takes &str; feed bytes via write_byte and
            // an ASCII chunk via write_str alternately.
            if next() % 2 == 0 {
                for &b in &chunk {
                    log.write_byte(b);
                }
                model.extend_from_slice(&chunk);
            } else {
                let s: std::string::String =
                    chunk.iter().map(|b| (b'a' + b % 26) as char).collect();
                log.write_str(&s);
                model.extend_from_slice(s.as_bytes());
            }
            let keep = model.len().min(16);
            let mut out = [0u8; 16];
            let got = log.read_into(&mut out);
            assert_eq!(got, keep);
            assert_eq!(&out[..got], &model[model.len() - keep..]);
            assert_eq!(log.dropped(), (model.len() - keep) as u64);
            assert_eq!(log.len(), keep);
        }
    }
}
