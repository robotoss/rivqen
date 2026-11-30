// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! The handle table (FFI-01, FFI-02; ADR-002 notes L-2 and "one handle table
//! per engine"). Contract stub of the architect: the lane T-02 owns this
//! file and writes the calls of its brief. This module is safe Rust (the check
//! script enforces it, DL-242): a handle is a key of the table, never a
//! pointer.

/// An opaque 64-bit handle. The value 0 is never a valid handle.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Handle(u64);

impl Handle {
    /// The handle with this raw value, as a foreign caller gives it. Any
    /// value is allowed: the table refuses a value that it did not give.
    #[must_use]
    pub const fn from_raw(raw: u64) -> Self {
        Self(raw)
    }

    /// The raw value that crosses the boundary.
    #[must_use]
    pub const fn raw(self) -> u64 {
        self.0
    }
}
