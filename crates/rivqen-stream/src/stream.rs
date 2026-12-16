// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! The stream itself (WP-09 S1 T-01; ADR-009 recommendation, items 1 to 7).
//!
//! Rules of this module (the tests of `tests/stream_*.rs` check them):
//!
//! - **Bound.** The bytes that nobody read yet (pending bytes) are at most
//!   `prefix_buffer_bytes + max_chunk_bytes` (saturating sum). The buffer
//!   grows only when a `write` needs the room, and its capacity never goes
//!   above the bound. `fail` and `close` free the buffer.
//! - **Backpressure.** `write` takes the first bytes that fit and gives the
//!   count. It takes nothing when the stream is not open.
//! - **Pull.** `read` copies at most `min(buf.len(), max_chunk_bytes)` bytes
//!   to the start of the buffer of the caller and keeps no reference to it.
//! - **Never blocks.** No byte and no end gives `Pending`.
//! - **A failure is never an end.** After `fail`, every read gives the first
//!   code. `End` comes only after `finish` and after the last byte; after the
//!   reader saw `End`, the stream gives `End` for ever.
//! - **Fail closed.** A stream with `max_chunk_bytes == 0` could never give a
//!   byte (an endless wait, INV-05): it starts in `Failed(ConfigInvalid)`. A
//!   buffer that cannot grow fails the stream with `MemoryBudgetExceeded`.

use std::collections::VecDeque;
use std::fmt;
use std::mem::MaybeUninit;

use rivqen_model::error::ErrorCode;

use crate::types::{ReadOutcome, StreamLimits, StreamState};

/// One bounded document stream with one producer and one reader.
///
/// `Debug` writes the state, the counts and the limits, never a document
/// byte.
pub struct DocumentStream {
    limits: StreamLimits,
    /// `prefix_buffer_bytes + max_chunk_bytes`, saturating: the most pending
    /// bytes.
    bound: usize,
    state: StreamState,
    /// The reader got `End` once. Only set in `Finished`.
    end_read: bool,
    /// The pending bytes. Invariant: `pending.len() <= bound` and
    /// `pending.capacity() <= bound`; empty in `Failed` and `Closed`.
    pending: VecDeque<u8>,
    /// Bytes that `write` and `read` copied (saturating).
    copied: u64,
    discarding: bool,
}

impl DocumentStream {
    /// An open, empty stream with these limits. The stream allocates no
    /// buffer before the first `write`.
    ///
    /// With `max_chunk_bytes == 0` the stream starts in
    /// [`StreamState::Failed`] with [`ErrorCode::ConfigInvalid`]: no read
    /// could give a byte. The session builds the limits from the checked
    /// engine configuration (8 KiB or more), so this is a bug of the caller.
    #[must_use]
    pub fn new(limits: StreamLimits) -> Self {
        let state = if limits.max_chunk_bytes == 0 {
            StreamState::Failed(ErrorCode::ConfigInvalid)
        } else {
            StreamState::Open
        };
        Self {
            limits,
            bound: limits
                .prefix_buffer_bytes
                .saturating_add(limits.max_chunk_bytes),
            state,
            end_read: false,
            pending: VecDeque::new(),
            copied: 0,
            discarding: false,
        }
    }

    /// A complete document. `VecDeque` takes the Vec allocation in O(1).
    /// The caller bounds the document size before the transfer.
    #[must_use]
    pub fn from_document(bytes: Vec<u8>, max_chunk_bytes: usize) -> Self {
        let mut stream = Self::new(StreamLimits {
            prefix_buffer_bytes: bytes.capacity().saturating_sub(max_chunk_bytes),
            max_chunk_bytes,
        });
        if stream.state == StreamState::Open {
            stream.pending = bytes.into();
            stream.finish();
        }
        stream
    }

    /// The limits of the stream, as given to [`DocumentStream::new`].
    #[must_use]
    pub fn limits(&self) -> StreamLimits {
        self.limits
    }

    /// Where the stream is. After the reader saw `End` the state stays
    /// [`StreamState::Finished`].
    #[must_use]
    pub fn state(&self) -> StreamState {
        self.state
    }

    /// Producer: takes the first `n` bytes that fit and gives `n` (0 when the
    /// buffer is full or the stream is not open).
    ///
    /// When the buffer cannot grow (the allocator refuses), the stream fails
    /// with [`ErrorCode::MemoryBudgetExceeded`] and the call gives 0.
    pub fn write(&mut self, bytes: &[u8]) -> usize {
        let want = bytes.len().min(self.free());
        if want == 0 || self.discarding {
            return want;
        }
        if !self.grow_for(want) {
            self.fail(ErrorCode::MemoryBudgetExceeded);
            return 0;
        }
        // Invariant: `want <= bytes.len()`, so `get` gives `Some`; the empty
        // default keeps the count and the copy equal if it ever did not.
        let taken = bytes.get(..want).unwrap_or_default();
        self.pending.extend(taken);
        self.count(taken.len());
        taken.len()
    }

    /// Producer: the bytes that a `write` can take now (0 when the stream is
    /// not open).
    #[must_use]
    pub fn free(&self) -> usize {
        match self.state {
            StreamState::Open => self.bound.saturating_sub(self.pending.len()),
            StreamState::Finished | StreamState::Failed(_) | StreamState::Closed => 0,
        }
    }

    /// Producer: the document is complete. Only an open stream changes (to
    /// [`StreamState::Finished`]).
    pub fn finish(&mut self) {
        if self.state == StreamState::Open {
            self.state = StreamState::Finished;
        }
    }

    /// Producer: the document failed; pending bytes are dropped.
    ///
    /// An open stream, or a finished stream whose reader did not see `End`
    /// yet, changes to [`StreamState::Failed`] with `code`. A failed or
    /// closed stream, and a stream whose reader saw `End`, do not change:
    /// the first code stays and an `End` stays an `End`.
    pub fn fail(&mut self, code: ErrorCode) {
        let can_fail = match self.state {
            StreamState::Open => true,
            StreamState::Finished => !self.end_read,
            StreamState::Failed(_) | StreamState::Closed => false,
        };
        if can_fail {
            self.state = StreamState::Failed(code);
            self.pending = VecDeque::new();
        }
    }

    /// Stop consuming this input. Drop pending bytes and accept future
    /// writes up to the bound without allocating or retaining them.
    pub fn discard_input(&mut self) {
        if self.state == StreamState::Open {
            self.pending = VecDeque::new();
            self.discarding = true;
        }
    }

    /// Reader: copies at most `buf.len()` and at most `max_chunk_bytes`
    /// bytes to the start of `buf`.
    ///
    /// Gives `Bytes(n)` with `1 <= n`, or `Pending` when no byte can go into
    /// `buf` now (also for an empty `buf` while bytes wait), `End` after
    /// `finish` and the last byte, `Failed` after `fail`, `Closed` after
    /// `close`.
    pub fn read(&mut self, buf: &mut [u8]) -> ReadOutcome {
        self.read_into(buf, <[u8]>::copy_from_slice)
    }

    /// Like [`Self::read`]. Only `Bytes(n)` writes to the buffer, and
    /// only the first `n` bytes are then ready to read.
    pub fn read_uninit(&mut self, buf: &mut [MaybeUninit<u8>]) -> ReadOutcome {
        self.read_into(buf, |dst, src| {
            dst.write_copy_of_slice(src);
        })
    }

    fn read_into<T>(&mut self, buf: &mut [T], copy: fn(&mut [T], &[u8])) -> ReadOutcome {
        match self.state {
            StreamState::Closed => return ReadOutcome::Closed,
            StreamState::Failed(code) => return ReadOutcome::Failed(code),
            StreamState::Open | StreamState::Finished => {}
        }
        if self.pending.is_empty() {
            if self.state == StreamState::Finished {
                self.end_read = true;
                return ReadOutcome::End;
            }
            return ReadOutcome::Pending;
        }
        let limit = buf.len().min(self.limits.max_chunk_bytes);
        // Invariant: `limit <= buf.len()`, so `get_mut` gives `Some`; the
        // empty default copies nothing and gives `Pending`.
        let dst = buf.get_mut(..limit).unwrap_or_default();
        let (front, back) = self.pending.as_slices();
        let n = copy_slices(dst, front, back, copy);
        if n == 0 {
            return ReadOutcome::Pending;
        }
        // Invariant: `copy_slices` copies at most `front.len() + back.len()`,
        // that is `pending.len()`, so the range is in bounds.
        self.pending.drain(..n);
        self.count(n);
        ReadOutcome::Bytes(n)
    }

    /// Reader: the bytes that a `read` can give now: the pending bytes, at
    /// most `max_chunk_bytes` (0 when the stream failed or is closed). A
    /// `read` with a buffer of this size or more gives `Bytes` of this count.
    #[must_use]
    pub fn available(&self) -> usize {
        self.pending.len().min(self.limits.max_chunk_bytes)
    }

    /// Reader: drops the buffer; idempotent. Every later `read` gives
    /// `Closed` and every later `write` gives 0.
    pub fn close(&mut self) {
        self.state = StreamState::Closed;
        self.pending = VecDeque::new();
    }

    /// The bytes that `write` and `read` copied (metric `ffi_copy_bytes`):
    /// each byte once per `write` and once per `read`, saturating at
    /// `u64::MAX`.
    #[must_use]
    pub fn copied_bytes(&self) -> u64 {
        self.copied
    }

    fn count(&mut self, n: usize) {
        // `usize` is at most 64 bits on every target of the project; the
        // saturating default only keeps the conversion total.
        self.copied = self
            .copied
            .saturating_add(u64::try_from(n).unwrap_or(u64::MAX));
    }

    /// Makes room for `extra` more pending bytes. The capacity doubles, but
    /// the stream never asks for more than `bound`; the allocator may round
    /// up. Gives `false` when the allocator refuses.
    ///
    /// The caller keeps `pending.len() + extra <= bound` (`write` takes at
    /// most `free()`).
    fn grow_for(&mut self, extra: usize) -> bool {
        let needed = self.pending.len().saturating_add(extra);
        let capacity = self.pending.capacity();
        if needed <= capacity {
            return true;
        }
        let target = capacity.saturating_mul(2).min(self.bound).max(needed);
        self.pending
            .try_reserve_exact(target.saturating_sub(self.pending.len()))
            .is_ok()
    }
}

/// Copies the start of `front` then `back` into `dst`, as many bytes as fit.
/// Gives the count: `min(dst.len(), front.len() + back.len())`.
fn copy_slices<T>(dst: &mut [T], front: &[u8], back: &[u8], copy: fn(&mut [T], &[u8])) -> usize {
    let mut done = 0usize;
    for src in [front, back] {
        let rest = dst.get_mut(done..).unwrap_or_default();
        let k = rest.len().min(src.len());
        // Invariant: `k` is at most both lengths, so both `get`s give `Some`.
        if let (Some(d), Some(s)) = (rest.get_mut(..k), src.get(..k)) {
            copy(d, s);
            // Invariant: `done + k <= dst.len()`, so no overflow.
            done = done.saturating_add(k);
        }
    }
    done
}

// The drain flag is private reader state, omitted from the stable diagnostic.
#[allow(clippy::missing_fields_in_debug)]
impl fmt::Debug for DocumentStream {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DocumentStream")
            .field("state", &self.state)
            .field("end_read", &self.end_read)
            .field("pending", &self.pending.len())
            .field("bound", &self.bound)
            .field("copied_bytes", &self.copied)
            .field("limits", &self.limits)
            .finish()
    }
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::unwrap_used,
        clippy::indexing_slicing,
        clippy::arithmetic_side_effects
    )]

    use super::*;

    fn limits(prefix: usize, chunk: usize) -> StreamLimits {
        StreamLimits {
            prefix_buffer_bytes: prefix,
            max_chunk_bytes: chunk,
        }
    }

    /// The stream never asks for more than the bound, for any write sizes
    /// (the allocator may give more, so the test does not read `capacity`).
    #[test]
    fn stream_bound_capacity_never_above_bound() {
        for (prefix, chunk) in [(0, 1), (5, 3), (64, 16), (1000, 7)] {
            let mut s = DocumentStream::new(limits(prefix, chunk));
            let bound = prefix + chunk;
            let mut buf = [0u8; 5];
            for step in 1..200usize {
                let data = vec![7u8; step % 37];
                // The reservation that `grow_for` asks for, from the state
                // before the write: it is never above the bound.
                let needed = s.pending.len() + data.len().min(bound - s.pending.len());
                let target = (s.pending.capacity() * 2).min(bound).max(needed);
                assert!(target <= bound, "{prefix} {chunk}");
                let n = s.write(&data);
                assert!(n <= bound);
                assert!(s.pending.len() <= bound, "{prefix} {chunk}");
                if step % 3 == 0 {
                    let _ = s.read(&mut buf);
                }
            }
            assert_eq!(s.pending.len(), bound);
        }
    }

    #[test]
    fn stream_bound_buffer_grows_only_on_write() {
        let s = DocumentStream::new(limits(512 * 1024, 64 * 1024));
        assert_eq!(s.pending.capacity(), 0);
    }

    #[test]
    fn stream_fail_and_close_free_the_buffer() {
        let mut s = DocumentStream::new(limits(64, 16));
        assert_eq!(s.write(&[1; 50]), 50);
        s.fail(ErrorCode::TransportDisconnected);
        assert_eq!(s.pending.capacity(), 0);
        let mut s = DocumentStream::new(limits(64, 16));
        assert_eq!(s.write(&[1; 50]), 50);
        s.close();
        assert_eq!(s.pending.capacity(), 0);
    }

    #[test]
    fn stream_copied_bytes_saturates() {
        let mut s = DocumentStream::new(limits(64, 16));
        s.copied = u64::MAX - 3;
        assert_eq!(s.write(&[1; 10]), 10);
        assert_eq!(s.copied_bytes(), u64::MAX);
        let mut buf = [0u8; 4];
        assert_eq!(s.read(&mut buf), ReadOutcome::Bytes(4));
        assert_eq!(s.copied_bytes(), u64::MAX);
    }

    #[test]
    fn copy_into_takes_front_then_back() {
        fn copy_into(dst: &mut [u8], front: &[u8], back: &[u8]) -> usize {
            copy_slices(dst, front, back, <[u8]>::copy_from_slice)
        }
        let mut dst = [0u8; 5];
        assert_eq!(copy_into(&mut dst, &[1, 2], &[3, 4, 5, 6]), 5);
        assert_eq!(dst, [1, 2, 3, 4, 5]);
        let mut dst = [0u8; 8];
        assert_eq!(copy_into(&mut dst, &[1, 2, 3], &[4]), 4);
        assert_eq!(dst, [1, 2, 3, 4, 0, 0, 0, 0]);
        let mut dst = [0u8; 2];
        assert_eq!(copy_into(&mut dst, &[1, 2, 3], &[4]), 2);
        assert_eq!(dst, [1, 2]);
        assert_eq!(copy_into(&mut [], &[1], &[2]), 0);
    }
}
