// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! The session calls of the core facade (WP-08 S4 contract; core API
//! section 1, H-161, H-162).
//!
//! Owner of the bodies and of the private items: lane L3 (T-03). The public
//! items are the contract; a lane asks the architect for a change.
//!
//! One [`Engine`] serves both protocols. [`Engine::open`] chooses the
//! protocol of a navigation from [`ProtocolConfig`]: RQP when the origin of
//! the URL is in the RQP allowlist (negotiation section 6.1), legacy (feature
//! `legacy`) when it is in the legacy origins, else no session (a normal
//! load). The methods take `&mut self` (H-161): the platform calls the engine
//! from one logical thread (core API section 4). Every call takes the time
//! of the adapter (H-162); the engine reads no clock.
//!
//! An event of a closed session or of an older generation gives no action
//! (core API section 2, rules 4 and 5).

use core::fmt;

use rivqen_model::http::FieldLine;
use rivqen_model::ids::PartitionId;
use rivqen_model::safe::Secret;
pub use rivqen_session::common::Now;
pub use rivqen_session::rqp::types::Build;

use crate::action::Action;
use crate::config::Engine;
use crate::event::{Event, PressureLevel};

/// The protocol settings of an app (the configuration of the SDK).
#[derive(Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ProtocolConfig {
    /// The RQP allowlist: serialized origins (negotiation section 6.1, rule
    /// 1; H-69, H-70). Empty: no RQP.
    pub rqp_allowlist: Vec<String>,
    /// The kind of build (H-49); `None` is a release build.
    pub build: Option<Build>,
    /// The app flag of a debug build for `http` origins (H-49).
    pub allow_http: bool,
    /// The setting of the `public` partition (H-81; default off).
    pub public_enabled: bool,
    /// The origins that the app declares public (H-61).
    pub public_origins: Vec<String>,
    /// The app allows authenticated caching (H-150; default off).
    pub authenticated_cache: bool,
    /// The origins in legacy mode (serialized origins). Empty: no legacy
    /// session. An origin in both lists is RQP.
    #[cfg(feature = "legacy")]
    pub legacy_origins: Vec<String>,
}

impl fmt::Debug for ProtocolConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut s = f.debug_struct("ProtocolConfig");
        s.field("rqp_allowlist", &self.rqp_allowlist.len())
            .field("build", &self.build)
            .field("allow_http", &self.allow_http)
            .field("public_enabled", &self.public_enabled)
            .field("public_origins", &self.public_origins.len())
            .field("authenticated_cache", &self.authenticated_cache);
        #[cfg(feature = "legacy")]
        s.field("legacy_origins", &self.legacy_origins.len());
        s.finish()
    }
}

/// What the adapter knows when the web view starts a navigation.
#[derive(Clone)]
#[non_exhaustive]
pub struct OpenRequest {
    /// The URL of the navigation as the web view gives it.
    pub url: String,
    /// The partition of the account (cache identity section 1).
    pub partition: PartitionId,
    /// The account is the anonymous account (legacy CL-05).
    pub anonymous: bool,
    /// The platform reports a network (legacy CL-10).
    pub network_valid: bool,
    /// The request field lines that the platform adds (the `Vary` values,
    /// H-160).
    pub platform_fields: Vec<FieldLine>,
    /// The key of the `Vary` digests (key port of the adapter, H-147).
    pub vary_key: Secret<[u8; 32]>,
    /// A nonce from the CSPRNG of the platform for the first network attempt
    /// (DL-063); `None` when the CSPRNG failed.
    pub nonce: Option<[u8; 16]>,
}

impl OpenRequest {
    /// A request with no platform field, a network and no nonce.
    #[must_use]
    pub const fn new(url: String, partition: PartitionId, vary_key: Secret<[u8; 32]>) -> Self {
        Self {
            url,
            partition,
            anonymous: false,
            network_valid: true,
            platform_fields: Vec::new(),
            vary_key,
            nonce: None,
        }
    }
}

impl fmt::Debug for OpenRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OpenRequest")
            .field("url_len", &self.url.len())
            .field("partition", &self.partition)
            .field("anonymous", &self.anonymous)
            .field("network_valid", &self.network_valid)
            .field("platform_fields", &self.platform_fields.len())
            .field("nonce", &self.nonce.is_some())
            .finish_non_exhaustive()
    }
}

/// The handle of one session: an opaque id and the generation (FSM-01,
/// FSM-02). `Debug` writes the id and the generation only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SessionHandle {
    id: u64,
    generation: u32,
}

impl SessionHandle {
    /// A handle (the bodies of lane L3 make them).
    #[must_use]
    pub(crate) const fn new(id: u64, generation: u32) -> Self {
        Self { id, generation }
    }

    /// The id of the session.
    #[must_use]
    pub const fn id(&self) -> u64 {
        self.id
    }

    /// The generation of the session.
    #[must_use]
    pub const fn generation(&self) -> u32 {
        self.generation
    }
}

impl Engine {
    /// A new session for the navigation of `request` (core API section 1).
    /// A navigation that no protocol serves gives a handle with the
    /// action `LoadNormally` only; its later events give no action.
    ///
    /// Stub (contract): no session; no action.
    pub fn open(&mut self, now: Now, request: OpenRequest) -> (SessionHandle, Vec<Action>) {
        let _ = (now, request);
        (SessionHandle::new(0, 0), Vec::new())
    }

    /// One event of the session `session`.
    ///
    /// Stub (contract): no action.
    pub fn handle(&mut self, now: Now, session: SessionHandle, event: Event) -> Vec<Action> {
        let _ = (now, session, event);
        Vec::new()
    }

    /// The user or the app left the page (FSM-04). Idempotent: a second
    /// call gives no action.
    ///
    /// Stub (contract): no action.
    pub fn cancel(&mut self, now: Now, session: SessionHandle) -> Vec<Action> {
        let _ = (now, session);
        Vec::new()
    }

    /// The account of `partition` changed (cache identity rule 4): the
    /// actions of each session that stops.
    ///
    /// Stub (contract): no session.
    pub fn on_partition_changed(
        &mut self,
        now: Now,
        partition: PartitionId,
    ) -> Vec<(SessionHandle, Vec<Action>)> {
        let _ = (now, partition);
        Vec::new()
    }

    /// The OS asked to reduce memory (storage section 4).
    ///
    /// Stub (contract): no action.
    pub fn on_memory_pressure(&mut self, now: Now, level: PressureLevel) -> Vec<Action> {
        let _ = (now, level);
        Vec::new()
    }
}
