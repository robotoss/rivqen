// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! The write direction (WP-09 S1): a sink that takes the document from the foreign side.
//!
//! The foreign side writes the document of CONTRACT.md section 10 in chunks. Each write copies
//! the bytes into a buffer that the sink owns (`chunk` bytes, reused); this is the one copy
//! across the boundary, and [`Sink::copied`] counts it. A separate [`Sink::check`] compares the
//! pending bytes with the document rule and adds them to a SHA-256, then empties the buffer.
//! The harnesses call `check` between two timed segments, so the time of a write is the copy.
//!
//! Invariants (every public call keeps them):
//! - `pending <= buf.len() == chunk` and `checked + pending == received <= size`;
//! - `copied == received` (saturating; a write that fails copies nothing);
//! - after a mismatch, every later `write_with`, `check` and `finish` fails with `Data`.
//!
//! Memory: one buffer of `chunk <= MAX_CHUNK` bytes per sink, made by [`Sink::new`].

use std::fmt;

use super::{MAX_CHUNK, MAX_SIZE, OpenError, expected};
use crate::sha256::Sha256;

/// Why a write was refused. The sink does not change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteError<E> {
    /// `len` is 0 or above [`Sink::free`].
    Limit,
    /// An earlier check found a wrong byte.
    Data,
    /// The copy callback failed.
    Copy(E),
}

/// Why a check or the finish failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SinkError {
    /// A byte differs from the document rule (now or in an earlier check).
    Data,
    /// The document is not complete or not checked yet.
    Incomplete,
}

/// A bounded sink for one document of `size` bytes, written in chunks of at most `chunk` bytes.
pub struct Sink {
    size: u64,
    buf: Box<[u8]>,
    pending: usize,
    received: u64,
    checked: u64,
    copied: u64,
    hasher: Sha256,
    bad: bool,
}

impl fmt::Debug for Sink {
    /// Counts only; never a document byte.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Sink")
            .field("size", &self.size)
            .field("chunk", &self.buf.len())
            .field("pending", &self.pending)
            .field("received", &self.received)
            .field("checked", &self.checked)
            .field("copied", &self.copied)
            .field("bad", &self.bad)
            .finish_non_exhaustive()
    }
}

/// `n` as `u64` (a `usize` is at most 64 bits on every target of the benchmark).
fn as_u64(n: usize) -> u64 {
    u64::try_from(n).unwrap_or(u64::MAX)
}

impl Sink {
    /// An empty sink with a buffer of `chunk` bytes.
    ///
    /// # Errors
    ///
    /// [`OpenError::Chunk`] when `chunk` is not in `1 ..= MAX_CHUNK`; [`OpenError::Size`] when
    /// `size > MAX_SIZE`. The same bounds as [`super::Cursor::new`].
    pub fn new(size: u64, chunk: u32) -> Result<Self, OpenError> {
        if chunk == 0 || chunk > MAX_CHUNK {
            return Err(OpenError::Chunk);
        }
        if size > MAX_SIZE {
            return Err(OpenError::Size);
        }
        // chunk <= 65 536, so it fits in usize on every target.
        let len = usize::try_from(chunk).map_err(|_| OpenError::Chunk)?;
        Ok(Self {
            size,
            buf: vec![0_u8; len].into_boxed_slice(),
            pending: 0,
            received: 0,
            checked: 0,
            copied: 0,
            hasher: Sha256::new(),
            bad: false,
        })
    }

    /// Bytes that the next write can take: the free part of the buffer, and at most the rest of
    /// the document.
    #[must_use]
    pub fn free(&self) -> usize {
        let room = self.buf.len().saturating_sub(self.pending);
        let rest = self.size.saturating_sub(self.received);
        // When `rest` does not fit in usize it is larger than `room`.
        usize::try_from(rest).map_or(room, |rest| rest.min(room))
    }

    /// Bytes that write callbacks copied into the sink (saturating).
    #[must_use]
    pub fn copied(&self) -> u64 {
        self.copied
    }

    /// Bytes taken by writes so far.
    #[must_use]
    pub fn received(&self) -> u64 {
        self.received
    }

    /// Gives `copy` the next `len` bytes of the buffer to fill. When `copy` returns `Ok`, the
    /// bytes are pending and count as copied. `copy` is called only when `1 <= len <= free()`,
    /// and its slice has exactly `len` bytes.
    ///
    /// # Errors
    ///
    /// [`WriteError::Limit`] when `len` is 0 or above [`Sink::free`]; [`WriteError::Data`] after
    /// a failed check; [`WriteError::Copy`] with the error of `copy`. On an error the sink does
    /// not change.
    pub fn write_with<E>(
        &mut self,
        len: usize,
        copy: impl FnOnce(&mut [u8]) -> Result<(), E>,
    ) -> Result<(), WriteError<E>> {
        if self.bad {
            return Err(WriteError::Data);
        }
        if len == 0 || len > self.free() {
            return Err(WriteError::Limit);
        }
        // pending + len <= buf.len() (len <= free()), so the range is inside the buffer; the
        // `get_mut` cannot fail, and `Limit` is its fail-closed answer.
        let end = self.pending.checked_add(len).ok_or(WriteError::Limit)?;
        let dst = self
            .buf
            .get_mut(self.pending..end)
            .ok_or(WriteError::Limit)?;
        copy(dst).map_err(WriteError::Copy)?;
        self.pending = end;
        self.received = self.received.saturating_add(as_u64(len));
        self.copied = self.copied.saturating_add(as_u64(len));
        Ok(())
    }

    /// Compares the pending bytes with the document bytes at their position, adds them to the
    /// SHA-256 and empties the buffer. With no pending byte it does nothing.
    ///
    /// # Errors
    ///
    /// [`SinkError::Data`] when a byte differs, now or in an earlier check (fail closed).
    pub fn check(&mut self) -> Result<(), SinkError> {
        if self.bad {
            return Err(SinkError::Data);
        }
        let got = self.buf.get(..self.pending).ok_or(SinkError::Data)?;
        if expected(self.checked, self.pending) != Some(got) {
            self.bad = true;
            return Err(SinkError::Data);
        }
        self.hasher.update(got);
        self.checked = self.checked.saturating_add(as_u64(self.pending));
        self.pending = 0;
        Ok(())
    }

    /// The SHA-256 of the received document, when all `size` bytes are written and checked.
    /// The sink does not change, so a second call gives the same digest.
    ///
    /// # Errors
    ///
    /// [`SinkError::Data`] after a failed check; [`SinkError::Incomplete`] before the last
    /// byte is written and checked.
    pub fn finish(&self) -> Result<[u8; 32], SinkError> {
        if self.bad {
            return Err(SinkError::Data);
        }
        if self.checked != self.size {
            return Err(SinkError::Incomplete);
        }
        Ok(self.hasher.clone().finalize())
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation
)]
mod tests {
    use super::*;
    use crate::doc::byte_at;
    use proptest::prelude::*;

    fn put(s: &mut Sink, bytes: &[u8]) -> Result<(), WriteError<()>> {
        s.write_with(bytes.len(), |dst| {
            assert_eq!(dst.len(), bytes.len());
            dst.copy_from_slice(bytes);
            Ok(())
        })
    }

    fn doc(from: u64, n: usize) -> Vec<u8> {
        (from..from + n as u64).map(byte_at).collect()
    }

    #[test]
    fn sink_takes_the_document_in_chunks() {
        let mut s = Sink::new(40_000, 16_384).unwrap();
        let mut at = 0_u64;
        for n in [16_384, 16_384, 7_232] {
            assert_eq!(s.free(), n);
            put(&mut s, &doc(at, n)).unwrap();
            assert_eq!(s.free(), if n == 7_232 { 0 } else { 16_384 - n });
            s.check().unwrap();
            at += n as u64;
        }
        assert_eq!(s.received(), 40_000);
        assert_eq!(s.copied(), 40_000);
        assert_eq!(s.finish(), Ok(crate::doc_sha256(40_000).unwrap()));
        assert_eq!(
            s.finish(),
            Ok(crate::doc_sha256(40_000).unwrap()),
            "finish twice"
        );
    }

    #[test]
    fn sink_small_writes_fill_the_buffer() {
        let mut s = Sink::new(10, 4).unwrap();
        put(&mut s, &doc(0, 1)).unwrap();
        put(&mut s, &doc(1, 3)).unwrap();
        assert_eq!(s.free(), 0, "buffer full");
        assert_eq!(put(&mut s, &doc(4, 1)), Err(WriteError::Limit));
        s.check().unwrap();
        put(&mut s, &doc(4, 4)).unwrap();
        s.check().unwrap();
        // Two bytes are left: the rest of the document limits the write.
        assert_eq!(s.free(), 2);
        assert_eq!(put(&mut s, &doc(8, 3)), Err(WriteError::Limit));
        put(&mut s, &doc(8, 2)).unwrap();
        assert_eq!(s.free(), 0);
        assert_eq!(s.finish(), Err(SinkError::Incomplete), "not checked yet");
        s.check().unwrap();
        assert_eq!(s.finish(), Ok(crate::doc_sha256(10).unwrap()));
        assert_eq!(put(&mut s, &[0]), Err(WriteError::Limit), "after the end");
        assert_eq!(s.copied(), 10);
    }

    #[test]
    fn sink_refuses_zero_and_over_limit_without_a_copy() {
        let mut s = Sink::new(100, 8).unwrap();
        let mut called = false;
        for len in [0, 9, usize::MAX] {
            let r = s.write_with(len, |_| {
                called = true;
                Ok::<(), ()>(())
            });
            assert_eq!(r, Err(WriteError::Limit), "len {len}");
        }
        assert!(!called, "no copy for a refused length");
        assert_eq!((s.received(), s.copied(), s.free()), (0, 0, 8));
    }

    #[test]
    fn sink_failed_copy_changes_nothing() {
        let mut s = Sink::new(10, 4).unwrap();
        let r = s.write_with(4, |dst| {
            dst.fill(0xee);
            Err("jni")
        });
        assert_eq!(r, Err(WriteError::Copy("jni")));
        assert_eq!((s.received(), s.copied(), s.free()), (0, 0, 4));
        // The partly written buffer is not pending: the next write starts at byte 0.
        put(&mut s, &doc(0, 4)).unwrap();
        s.check().unwrap();
    }

    #[test]
    fn sink_wrong_byte_fails_closed() {
        let mut s = Sink::new(8, 4).unwrap();
        let mut bytes = doc(0, 4);
        bytes[3] ^= 1;
        put(&mut s, &bytes).unwrap();
        assert_eq!(s.check(), Err(SinkError::Data));
        assert_eq!(s.check(), Err(SinkError::Data), "check again");
        assert_eq!(put(&mut s, &doc(4, 1)), Err(WriteError::Data));
        assert_eq!(s.finish(), Err(SinkError::Data));
        // A byte in the right place but from the wrong position is wrong too.
        let mut s = Sink::new(8, 4).unwrap();
        put(&mut s, &doc(1, 4)).unwrap();
        assert_eq!(s.check(), Err(SinkError::Data));
    }

    #[test]
    fn sink_empty_document() {
        let mut s = Sink::new(0, 4).unwrap();
        assert_eq!(s.free(), 0);
        assert_eq!(put(&mut s, &[7]), Err(WriteError::Limit));
        assert_eq!(s.check(), Ok(()));
        assert_eq!(s.finish(), Ok(crate::sha256::digest(b"")));
    }

    #[test]
    fn sink_open_limits() {
        assert_eq!(Sink::new(1, 0).map(|_| ()), Err(OpenError::Chunk));
        assert_eq!(
            Sink::new(1, MAX_CHUNK + 1).map(|_| ()),
            Err(OpenError::Chunk)
        );
        assert_eq!(Sink::new(MAX_SIZE + 1, 1).map(|_| ()), Err(OpenError::Size));
        let s = Sink::new(MAX_SIZE, MAX_CHUNK).unwrap();
        assert_eq!(s.free(), 65_536);
    }

    #[test]
    fn sink_debug_exact_text() {
        let mut s = Sink::new(10, 4).unwrap();
        put(&mut s, &doc(0, 3)).unwrap();
        assert_eq!(
            format!("{s:?}"),
            "Sink { size: 10, chunk: 4, pending: 3, received: 3, checked: 0, copied: 3, bad: false, .. }"
        );
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(64))]

        /// Any split of the document into writes (each at most `free()`), with a check after
        /// any of them: the sink accepts it, counts one copy per byte and gives the digest.
        #[test]
        fn sink_prop_any_split(
            size in 0_u64..=200_000,
            chunk in 1_u32..=65_536,
            cuts in proptest::collection::vec((1_usize..=70_000, any::<bool>()), 1..64),
        ) {
            let mut s = Sink::new(size, chunk).unwrap();
            let mut at = 0_u64;
            let mut i = 0;
            while at < size {
                let (want, check_now) = cuts[i % cuts.len()];
                i += 1;
                let n = want.min(s.free());
                if n == 0 {
                    s.check().unwrap();
                    continue;
                }
                prop_assert!(s.pending + n <= chunk as usize);
                put(&mut s, &doc(at, n)).unwrap();
                at += n as u64;
                if check_now {
                    s.check().unwrap();
                }
                prop_assert_eq!(s.checked + s.pending as u64, s.received);
            }
            s.check().unwrap();
            prop_assert_eq!(s.copied(), size);
            prop_assert_eq!(s.finish(), Ok(crate::doc_sha256(size).unwrap()));
        }
    }
}
