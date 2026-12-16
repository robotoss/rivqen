// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! The store object of the FFI library: the `UniFFI` object `FfiStore` and the
//! key port callback `FfiKeyProvider` (WP-09 S2 T-06; H-172, H-180,
//! ADR-011).
//!
//! FACT (H-172, H-180). Open on the I/O thread. Give the engine the same
//! store. Call lookup once for a lookup token, then send the token back
//! to the engine even on a read failure. Retry a commit only if the error
//! says the token was kept. Supply wall time in Unix seconds.
//!
//! The store and engine locks are independent. Each can take the token
//! lock last. No token operation calls a driver, callback or engine.
//!
//! FACT (`UniFFI` 0.32.2, JVM probe). A JVM `Error` in a byte callback can
//! panic in the Rust decoder. The call returns `INTERNAL_ERROR` and closes
//! the store and table. A boolean callback can instead give false, so
//! only true confirms key deletion.

mod keys;
mod object;
mod tokens;

pub use keys::{FfiKeyError, FfiKeyProvider};
pub use object::{FfiCommitOutcome, FfiStore, FfiStoreError};
pub use tokens::{LookupOutcome, TokenTable};
