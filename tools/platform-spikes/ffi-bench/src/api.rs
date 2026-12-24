// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! UniFFI path of CONTRACT.md section 10: `open_stream` and `DocStream::next_chunk` (read
//! direction); `open_sink` and `DocSink::write_chunk` with a `&[u8]` argument (write direction,
//! WP-09 S1).
//!
//! No unsafe code here (the crate denies it outside `abi`; the UniFFI macros pass that lint).

use std::num::NonZeroUsize;
use std::sync::{Arc, Mutex, PoisonError};

use crate::doc::sink::Sink;
use crate::doc::{Cursor, Stream};

/// One document stream for the UniFFI path. The foreign side owns it through an `Arc`.
#[derive(Debug, uniffi::Object)]
pub struct DocStream {
    /// `None` when the open failed: such a stream gives no chunk.
    inner: Mutex<Option<Stream>>,
}

/// Opens the document of `size` bytes in chunks of `chunk` bytes.
///
/// The contract signature has no error. A bad `size` or `chunk` (see [`crate::doc::Cursor::new`])
/// gives a stream that is already at its end; the SHA-256 check of the harness then fails.
#[uniffi::export]
#[must_use]
pub fn open_stream(size: u64, chunk: u32) -> Arc<DocStream> {
    Arc::new(DocStream {
        inner: Mutex::new(Cursor::new(size, chunk).ok().map(Stream::new)),
    })
}

/// SHA-256 of the document of `size` bytes; `None` when `size` is above the limit.
#[uniffi::export]
#[must_use]
pub fn doc_sha256(size: u64) -> Option<Vec<u8>> {
    crate::doc_sha256(size).map(|d| d.to_vec())
}

#[uniffi::export]
impl DocStream {
    /// The next chunk, copied into a new `Vec` (UniFFI then copies it again into a
    /// `RustBuffer`); `None` at the end.
    #[must_use]
    pub fn next_chunk(&self) -> Option<Vec<u8>> {
        let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let stream = guard.as_mut()?;
        let mut out = None;
        // The cap is the chunk size, so only `chunk` limits the slice.
        let cap = NonZeroUsize::MAX;
        let read: Result<Option<usize>, ()> = stream.read_with(cap, |slice| {
            out = Some(slice.to_vec());
            Ok(())
        });
        match read {
            Ok(Some(_)) => out,
            Ok(None) | Err(()) => None,
        }
    }

    /// Bytes that the Rust code of this stream copied (the `Vec` of each chunk).
    #[must_use]
    pub fn copied_bytes(&self) -> u64 {
        let guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        guard.as_ref().map_or(0, Stream::copied)
    }
}

/// One document sink for the UniFFI path (write direction). The foreign side owns it through
/// an `Arc`.
#[derive(Debug, uniffi::Object)]
pub struct DocSink {
    /// `None` when the open failed: such a sink refuses every write.
    inner: Mutex<Option<Sink>>,
}

/// Opens a sink for the document of `size` bytes in writes of at most `chunk` bytes.
///
/// As [`open_stream`], a bad `size` or `chunk` gives no error: the sink refuses every write.
#[uniffi::export]
#[must_use]
pub fn open_sink(size: u64, chunk: u32) -> Arc<DocSink> {
    Arc::new(DocSink {
        inner: Mutex::new(Sink::new(size, chunk).ok()),
    })
}

impl DocSink {
    fn locked<R>(&self, f: impl FnOnce(&mut Sink) -> R) -> Option<R> {
        let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        guard.as_mut().map(f)
    }
}

#[uniffi::export]
impl DocSink {
    /// Copies `bytes` into the buffer of the sink (one copy). `true` when the sink took all of
    /// them; `false` for 0 bytes, more than the free space, after a failed check, or for a
    /// sink whose open failed. UniFFI 0.32.2 passes a `&[u8]` argument as a pointer and a
    /// length into the foreign memory (`ForeignBytes`), with no copy in the binding.
    #[must_use]
    pub fn write_chunk(&self, bytes: &[u8]) -> bool {
        self.locked(|sink| {
            sink.write_with(bytes.len(), |dst| {
                dst.copy_from_slice(bytes);
                Ok::<(), ()>(())
            })
            .is_ok()
        })
        .unwrap_or(false)
    }

    /// Checks the pending bytes against the document rule (see [`Sink::check`]); `false` on a
    /// wrong byte or for a sink whose open failed.
    #[must_use]
    pub fn check(&self) -> bool {
        self.locked(|sink| sink.check().is_ok()).unwrap_or(false)
    }

    /// The SHA-256 of the received document, when it is complete and checked; else `None`.
    #[must_use]
    pub fn finish(&self) -> Option<Vec<u8>> {
        self.locked(|sink| sink.finish().ok().map(|d| d.to_vec()))
            .flatten()
    }

    /// Bytes that the Rust code of this sink copied (into its buffer).
    #[must_use]
    pub fn copied_bytes(&self) -> u64 {
        self.locked(|sink| sink.copied()).unwrap_or(0)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use crate::doc::byte_at;

    #[test]
    fn uniffi_stream_gives_the_document() {
        let s = open_stream(40_000, 16_384);
        let mut doc = Vec::new();
        let mut lens = Vec::new();
        while let Some(c) = s.next_chunk() {
            lens.push(c.len());
            doc.extend_from_slice(&c);
        }
        assert_eq!(lens, vec![16_384, 16_384, 7_232]);
        assert_eq!(doc, (0..40_000_u64).map(byte_at).collect::<Vec<_>>());
        assert_eq!(s.copied_bytes(), 40_000);
        assert_eq!(s.next_chunk(), None);
        assert_eq!(s.copied_bytes(), 40_000);
    }

    #[test]
    fn uniffi_bad_open_is_an_empty_stream() {
        for (size, chunk) in [(10, 0), (10, 65_537), (u64::MAX, 1)] {
            let s = open_stream(size, chunk);
            assert_eq!(s.next_chunk(), None);
            assert_eq!(s.copied_bytes(), 0);
        }
    }

    #[test]
    fn uniffi_sink_takes_the_document() {
        let s = open_sink(40_000, 16_384);
        let doc: Vec<u8> = (0..40_000_u64).map(byte_at).collect();
        for c in doc.chunks(16_384) {
            assert!(s.write_chunk(c));
            assert!(!s.write_chunk(&[]), "0 bytes");
            assert!(s.check());
        }
        assert_eq!(s.copied_bytes(), 40_000);
        assert_eq!(s.finish(), crate::doc_sha256(40_000).map(|d| d.to_vec()));
        assert!(!s.write_chunk(&[7]), "after the end");
    }

    #[test]
    fn uniffi_sink_refuses_bad_input() {
        let s = open_sink(10, 4);
        assert!(!s.write_chunk(&[7, 38, 69, 100, 131]), "over the chunk");
        assert_eq!(s.finish(), None, "incomplete");
        assert!(s.write_chunk(&[7, 38, 69, 0]));
        assert!(!s.check(), "wrong byte");
        assert!(!s.write_chunk(&[131]), "after a failed check");
        assert_eq!(s.finish(), None);
        assert_eq!(s.copied_bytes(), 4);
        for (size, chunk) in [(10, 0), (10, 65_537), (u64::MAX, 1)] {
            let bad = open_sink(size, chunk);
            assert!(!bad.write_chunk(&[7]));
            assert!(!bad.check());
            assert_eq!(bad.finish(), None);
            assert_eq!(bad.copied_bytes(), 0);
        }
    }

    #[test]
    fn uniffi_sha() {
        assert_eq!(doc_sha256(0).unwrap(), crate::sha256::digest(b"").to_vec());
        assert_eq!(doc_sha256(u64::MAX), None);
    }
}
