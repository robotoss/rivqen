// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! Rivqen session state machine (WP-08; docs/engineering/core/session-fsm.md).
//!
//! The crate is sans-I/O (ADR-001): the adapter gives inputs, the session
//! returns effects, and the adapter executes them in order and reports their
//! results as new inputs. It starts no thread, reads no clock and holds no
//! global state; the same inputs in the same order give the same effects.
//!
//! - [`legacy`] (feature `legacy`): the legacy session of the Rivqen
//!   canonical client (legacy client section 9, CL rules), with the
//!   presentations Quick and Standard (WP-08 S2).
//!
//! - [`rqp`]: the RQP navigation: the request fields, the decision for a
//!   response and the cache record of a snapshot (WP-08 S3).
//!
//! - [`common`]: the time of a call (H-162) and the ids that both sessions
//!   use.
//!
//! The facade of `rivqen-core` maps its public events and actions to these
//! types (WP-08 S4, H-161).

#![forbid(unsafe_code)]

pub mod common;
#[cfg(feature = "legacy")]
pub mod legacy;
pub mod rqp;
mod vary;
