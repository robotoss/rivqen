// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! The registry of the byte channel: one [`HandleTable`] of
//! [`DocumentStream`]s behind one lock (WP-09 S1 T-06; DL-243, DL-250).
//!
//! Rust code makes the registry and owns it; in S2 the engine object holds
//! it. The C exports of [`super`] get it as an opaque pointer. This module
//! is safe Rust.
//!
//! Lock rules (DL-243):
//!
//! - One `Mutex` serializes every call on the table and its streams.
//! - Under the lock the code calls only this crate, `rivqen-stream` and the
//!   standard library: no foreign function and no callback. The `read` and
//!   `write` exports copy between the stream and the foreign buffer under
//!   the lock; that copy is a plain memory copy in this process, not a call
//!   out of the crate.
//! - Fail closed: after a panic at an export or under the lock (a poisoned
//!   lock), the registry is broken for ever. Every later call gives
//!   [`RegistryError::Broken`] and every export gives `PANIC`. The lock is
//!   never taken over.

use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, TryLockError};

use rivqen_model::error::ErrorCode;
use rivqen_stream::{DocumentStream, StreamLimits};

use crate::handle::{Handle, HandleTable};

/// Why a call of the registry failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegistryError {
    /// `open`: the table has `capacity` live streams, or no slot can give a
    /// new handle, or the memory for a slot cannot be reserved.
    Full,
    /// The handle names no live stream of this registry (closed, never
    /// given, or of an older generation).
    UnknownHandle,
    /// A panic was caught before (fail closed): the registry takes no call.
    Broken,
}

/// The places where a unit test can make a call panic (the test hook of the
/// panic guard, review L-4). Without `cfg(test)` a fault point is empty.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum FaultPoint {
    /// In an export, before it takes the lock.
    BeforeLock = 1,
    /// Under the lock, before the call reads the table.
    InLock = 2,
}

/// The streams of one engine, behind one lock.
///
/// `Send` and `Sync`: many threads can call it; the lock makes the calls
/// serial. `Debug` writes the broken flag and the counts of the table,
/// never a document byte.
pub struct StreamRegistry {
    table: Mutex<HandleTable<DocumentStream>>,
    /// Set by the panic guard of the exports and when the lock is found
    /// poisoned. Never cleared.
    broken: AtomicBool,
    /// The test hook: the [`FaultPoint`] that panics next, as its number
    /// (0: none). One per registry, so the parallel tests of one binary do
    /// not see each other's hook.
    #[cfg(test)]
    fault: std::sync::atomic::AtomicU8,
}

impl StreamRegistry {
    /// An empty registry for at most `capacity` live streams (the capacity
    /// of [`HandleTable::new`], at most `MAX_CAPACITY`). Reserves no
    /// memory.
    #[must_use]
    pub fn new(capacity: usize) -> Self {
        Self {
            table: Mutex::new(HandleTable::new(capacity)),
            broken: AtomicBool::new(false),
            #[cfg(test)]
            fault: std::sync::atomic::AtomicU8::new(0),
        }
    }

    /// Transfers a size-checked document without copying its bytes.
    ///
    /// # Errors
    /// As for [`Self::open`].
    pub fn open_document(&self, bytes: Vec<u8>, chunk: usize) -> Result<Handle, RegistryError> {
        self.with_table(|table| table.insert(DocumentStream::from_document(bytes, chunk)))?
            .ok_or(RegistryError::Full)
    }

    /// Makes an open, empty stream with these limits and gives its handle.
    ///
    /// # Errors
    ///
    /// [`RegistryError::Full`] when the table takes no new stream;
    /// [`RegistryError::Broken`] after a caught panic.
    pub fn open(&self, limits: StreamLimits) -> Result<Handle, RegistryError> {
        self.with_table(|table| table.insert(DocumentStream::new(limits)))?
            .ok_or(RegistryError::Full)
    }

    /// Producer: the document of `handle` is complete
    /// ([`DocumentStream::finish`]; only an open stream changes).
    ///
    /// # Errors
    ///
    /// [`RegistryError::UnknownHandle`], [`RegistryError::Broken`].
    pub fn finish(&self, handle: Handle) -> Result<(), RegistryError> {
        self.with_stream(handle, DocumentStream::finish)
    }

    /// Producer: the document of `handle` failed with `code`
    /// ([`DocumentStream::fail`]; no effect after the reader got the end,
    /// DL-249).
    ///
    /// # Errors
    ///
    /// [`RegistryError::UnknownHandle`], [`RegistryError::Broken`].
    pub fn fail(&self, handle: Handle, code: ErrorCode) -> Result<(), RegistryError> {
        self.with_stream(handle, |stream| stream.fail(code))
    }

    /// The bytes that the stream of `handle` copied in and out (the metric
    /// `ffi_copy_bytes`, [`DocumentStream::copied_bytes`]).
    ///
    /// # Errors
    ///
    /// [`RegistryError::UnknownHandle`], [`RegistryError::Broken`].
    pub fn copied_bytes(&self, handle: Handle) -> Result<u64, RegistryError> {
        self.with_stream(handle, |stream| stream.copied_bytes())
    }

    /// The number of live streams (the leak counter of FFI boundary §5).
    ///
    /// # Errors
    ///
    /// [`RegistryError::Broken`].
    pub fn live_streams(&self) -> Result<usize, RegistryError> {
        self.with_table(|table| table.len())
    }

    /// `true` after a caught panic or with a poisoned lock. It never
    /// changes back.
    #[must_use]
    pub fn is_broken(&self) -> bool {
        self.broken.load(Ordering::Acquire) || self.table.is_poisoned()
    }

    /// Permanently retire all handles, including detached documents.
    pub(crate) fn close_all(&self) {
        // A poisoned table already rejects every call with PANIC. Never
        // take over its lock. Otherwise zero capacity prevents handle reuse.
        if let Ok(mut table) = self.table.lock() {
            let retired = std::mem::replace(&mut *table, HandleTable::new(0));
            drop(table);
            drop(retired);
        }
    }

    /// Closes the registry for ever (the panic guard of the exports).
    pub(crate) fn mark_broken(&self) {
        self.broken.store(true, Ordering::Release);
    }

    /// Runs `f` on the table under the lock. `f` is code of this crate
    /// only (DL-243).
    ///
    /// # Errors
    ///
    /// [`RegistryError::Broken`] when the registry is broken or the lock is
    /// poisoned (then the registry is marked broken).
    pub(crate) fn with_table<R>(
        &self,
        f: impl FnOnce(&mut HandleTable<DocumentStream>) -> R,
    ) -> Result<R, RegistryError> {
        if self.is_broken() {
            return Err(RegistryError::Broken);
        }
        let Ok(mut table) = self.table.lock() else {
            // A panic under the lock: fail closed, never take it over.
            self.mark_broken();
            return Err(RegistryError::Broken);
        };
        self.fault_point(FaultPoint::InLock);
        Ok(f(&mut table))
    }

    /// Runs `f` on the stream of `handle` under the lock.
    ///
    /// # Errors
    ///
    /// [`RegistryError::UnknownHandle`], [`RegistryError::Broken`].
    pub(crate) fn with_stream<R>(
        &self,
        handle: Handle,
        f: impl FnOnce(&mut DocumentStream) -> R,
    ) -> Result<R, RegistryError> {
        self.with_table(|table| table.get_mut(handle).map(f))?
            .ok_or(RegistryError::UnknownHandle)
    }

    /// A place where a unit test can inject a panic. Empty without
    /// `cfg(test)`.
    #[inline]
    #[cfg_attr(not(test), allow(clippy::unused_self, unused_variables))]
    pub(crate) fn fault_point(&self, at: FaultPoint) {
        #[cfg(test)]
        {
            let armed = self
                .fault
                .compare_exchange(at as u8, 0, Ordering::AcqRel, Ordering::Acquire)
                .is_ok();
            assert!(!armed, "injected panic (test hook)");
        }
    }

    /// Test hook: the next call that reaches `at` on this registry panics.
    #[cfg(test)]
    pub(crate) fn inject_panic(&self, at: FaultPoint) {
        self.fault.store(at as u8, Ordering::Release);
    }

    /// Test access to the lock (the `Debug` text while the lock is held).
    #[cfg(test)]
    pub(crate) fn table(&self) -> &Mutex<HandleTable<DocumentStream>> {
        &self.table
    }
}

/// Writes the broken flag and the counts of the table (never a stream or a
/// document byte). It does not wait for the lock: a held lock writes
/// `<busy>`, a poisoned lock writes `<poisoned>`. The test hook (a field
/// only under `cfg(test)`) is not written.
#[cfg_attr(test, allow(clippy::missing_fields_in_debug))]
impl fmt::Debug for StreamRegistry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut out = f.debug_struct("StreamRegistry");
        out.field("broken", &self.is_broken());
        match self.table.try_lock() {
            Ok(table) => out.field("table", &*table),
            Err(TryLockError::WouldBlock) => out.field("table", &format_args!("<busy>")),
            Err(TryLockError::Poisoned(_)) => out.field("table", &format_args!("<poisoned>")),
        };
        out.finish()
    }
}
