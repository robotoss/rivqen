// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! Rivqen FFI layer (WP-09 S1 contract; ADR-002, ADR-009, FFI boundary).
//!
//! The one crate of the core workspace with `unsafe` code (DL-143). The
//! rules of DL-242:
//!
//! - the crate root denies `unsafe_code`; only the modules under `abi`
//!   (the C ABI exports; WP-09 S1 T-06) allow it;
//! - every `unsafe` block has a `SAFETY:` comment, and every export has a
//!   `# Safety` section with its pointer contract;
//! - no export lets a panic cross the boundary (FFI-05, DL-244).
//!
//! S1 has the handle table ([`handle`], lane T-02) and the byte channel
//! (`abi`, lane T-06). The control plane comes with S2 after the ABI record
//! (Q-A of the kickoff).

#![deny(unsafe_code)]

#[allow(unsafe_code)]
pub mod abi;
pub mod handle;
