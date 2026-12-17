// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! The event loop of the RQP session (WP-08 S4 contract; DL-230, DL-234).
//!
//! Owner of the bodies and of the private items: lane L1 (T-01). The public
//! items are the contract; a lane asks the architect for a change.
//!
//! One session is one navigation of the web view to an allowlisted URL: the
//! cache lookup of S (the entry of the request partition and, with the
//! setting on, the `public` entry; DL-039), the request of
//! [`super::navigation::plan_request`], the response, the decision of
//! [`super::navigation::decide`], at most one fallback load (negotiation
//! section 6.3 item 5), the delivery to the web view (H-66) and the cache
//! write of [`super::record`]. The engine is sans-I/O (ADR-001): it reads no
//! clock (the time comes in each call, H-162), makes no nonce (the adapter
//! gives one per network attempt, DL-063) and holds no global state.
//!
//! # Delivery (DL-234)
//!
//! The engine gives the web view a complete document as UTF-8 bytes
//! ([`RqpEffect::Show`]): the full document F, the patched snapshot P or the
//! stored snapshot S after a `304`, each with its page fields (H-169,
//! [`super::fields`]): F the filtered fields of its response, P the fields
//! of S, S its stored fields updated by name with the `304`. The cache
//! entry stores the same fields. A normal page (no RQP for this navigation)
//! is [`RqpEffect::LoadUrl`]: the web view loads the URL itself. The engine
//! buffers the body up to the F limit of H-158 (DL-253); streaming is
//! WP-09. The bridge patch to a page that already shows S is not in S4.
//!
//! # Reload and memory (WP-09 S2)
//!
//! [`RqpEngine::reload`] ends a session with no effect and opens a new one
//! for the same navigation with the nonce of the reload (H-177; DL-063: the
//! nonce of the old session is never used again).
//! [`RqpEngine::is_buffering`] tells the facade which sessions hold a body
//! buffer, for the stop at memory pressure (DL-238 L-3).
//!
//! # Deadlines (FSM-05)
//!
//! Every state that waits for the network has a deadline from
//! [`Deadlines`]; the engine gives [`RqpEffect::ScheduleTimer`] for it, and
//! a [`RqpInput::Tick`] at or after the deadline ends the wait as a
//! transport failure of that exchange. The lookup has a deadline too
//! (DL-238 L-2): the time of the open plus `head_ms`; a `Tick` at or after
//! it ends the session with `STORAGE_UNAVAILABLE`.
//!
//! # Effects of a session (session FSM section 6)
//!
//! - The open: `Lookup` and `ScheduleTimer` of the lookup deadline.
//! - A failed lookup (`LookupFailed`, H-179, DL-266) while the session
//!   waits for it: `Send` of the request as a miss (no S, no delta offer)
//!   and `ScheduleTimer`. From then on the session gives no `Cache` effect,
//!   and a later lookup answer gives no effect. In the network state a
//!   failed lookup gives no effect.
//! - The lookup answer: `Send` of the request (also for a fresh S,
//!   DL-234 (b)) and `ScheduleTimer` of its head deadline.
//! - The first head of the current exchange: `ScheduleTimer` of its total
//!   deadline. An input of another exchange gives no effect.
//! - The end of the body: `Show` or `LoadUrl`, then at most one `Cache`,
//!   `Metric` when the decision counts, `Result`, `Closed`. A delta that
//!   fails on the request gives `Metric` (when it counts), `Result` of the
//!   rejected delta, then `Send` of the fallback load and its deadline.
//! - A full document F is shown only when the final URL of its head
//!   parses to the U of the request and of the session and the response
//!   did not come through a redirect (DL-238 M-1); else `LoadUrl`, and the
//!   web view follows the redirect itself. The result does not change.
//! - The page fields of a shown document over the head gate (only the merge
//!   of a `304` can be; `rqp::fields::within_head_limits`): `LoadUrl` in
//!   place of `Show`, and the write of the decision is the removal of S
//!   (H-169, fail closed). The result does not change.
//! - A failure (transport, deadline, the F limit, the lookup
//!   deadline): `LoadUrl`,
//!   `Result` with the code, `Closed`. A stop (a partition change, a later
//!   lookup with other epochs, DL-229 (a), or [`RqpEngine::stop`]):
//!   `LoadUrl` when nothing was shown, `Result` with
//!   `AUTH_PARTITION_CHANGED` (or the code of the stop call), `Closed`, no
//!   write.
//! - `Result` has `replaced` true only for the outcome `Stored` when the
//!   opening lookup gave an S that reads back (DL-238 CR-3).
//! - `Destroy`: `Result` (outcome `Normal`, no code) when the session gave
//!   none, then `Closed`.
//!
//! The last `Result` before `Closed` is the result of the navigation.
//!
//! # Bounds
//!
//! At most `max_sessions` open sessions; a closed session is dropped at
//! once. A session holds its URL, its platform fields, S (at most the size
//! that the store gives) and the metadata of its stored entry (the page of
//! S once, DL-238 L-3), the head of its current exchange and its body, at
//! most `TemplateLimits::max_full_bytes` of the navigation limits (the F
//! limit of H-158, DL-253; the check is before the copy, with checked
//! arithmetic). The page fields of a `Show` are at most the head gate (64
//! KiB for one line, 256 KiB for all lines). At most two exchanges per session. The document of `Show`
//! moves out of the session (the body of F, P of the decision, the page of
//! S): no copy. The refresh after a `304` copies the page of S once into
//! its `NewSnapshot` (`record::commit` copies it once more into the
//! transaction).
//! Every walk is over a `BTreeMap` in id order, so the effects are
//! deterministic.

mod session;
mod write;

use core::fmt;
use std::collections::BTreeMap;

use rivqen_cache::key::Partition;
use rivqen_cache::partition::Credentials;
use rivqen_cache::txn::{CacheTransaction, Epoch, StoredEntry};
use rivqen_model::error::ErrorCode;
use rivqen_model::http::FieldLine;
use rivqen_model::ids::{CacheKey, PartitionId};
use rivqen_model::time::Instant;
use rivqen_proto::types::Nonce;
use rivqen_url::ParsedUrl;

use super::navigation::plan_request;
use super::record::{VaryKey, entry_key};
use super::types::{RqpConfig, RqpOutcome};
use crate::common::{Deadlines, ExchangeId, Now, SessionId, TransportError};
use session::{Fate, NewSession, Session};

/// The configuration of the RQP engine of one app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RqpEngineConfig {
    /// The configuration of the navigation (allowlist, build, `public`,
    /// consent, limits).
    ///
    /// The engine buffers a body up to the F limit of H-158,
    /// `navigation.limits.template().max_full_bytes()` (`maxDocumentBytes`,
    /// capped at the M-01 input limit, plus the largest manifest element;
    /// DL-253); a larger body ends the navigation with a web view load and
    /// `DOCUMENT_TOO_LARGE`.
    pub navigation: RqpConfig,
    /// The largest number of open sessions (`maxActiveSessions`); an open
    /// over it gives a web view load and no session.
    pub max_sessions: usize,
    /// The deadlines (FSM-05).
    pub deadlines: Deadlines,
}

/// What the adapter knows when the web view starts a navigation that the
/// RQP session may serve.
#[derive(Clone)]
pub struct RqpOpen {
    /// The URL of the navigation, parsed by `rivqen_url::parse`.
    pub url: ParsedUrl,
    /// The partition of the account.
    pub partition: PartitionId,
    /// The nonce of the first network attempt (CSPRNG of the adapter,
    /// DL-063); `None` when the CSPRNG failed (no delta offer, section 3.9).
    pub nonce: Option<Nonce>,
    /// The request field lines that the platform adds (the `Vary` values,
    /// H-160).
    pub platform_fields: Vec<FieldLine>,
    /// The key of the `Vary` digests.
    pub vary_key: VaryKey,
}

impl fmt::Debug for RqpOpen {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RqpOpen")
            .field("url", &self.url)
            .field("partition", &self.partition)
            .field("nonce", &self.nonce.is_some())
            .field("platform_fields", &self.platform_fields.len())
            .finish_non_exhaustive()
    }
}

/// The answer of the adapter to [`RqpEffect::Lookup`].
#[derive(Clone, PartialEq, Eq)]
pub struct RqpLookup {
    /// The entry under the key of the request partition, if one exists.
    pub request: Option<StoredEntry>,
    /// The entry under the key of the `public` partition, if the effect
    /// asked for it and one exists.
    pub public: Option<StoredEntry>,
    /// The epoch of the request partition at this read (DL-220).
    pub request_epoch: Epoch,
    /// The epoch of the `public` partition at this read.
    pub public_epoch: Epoch,
    /// The epoch of the site clear at this read (cache identity rule 5).
    pub site_epoch: Epoch,
}

impl fmt::Debug for RqpLookup {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RqpLookup")
            .field("request", &self.request.as_ref().map(|e| e.version))
            .field("public", &self.public.as_ref().map(|e| e.version))
            .field("request_epoch", &self.request_epoch)
            .field("public_epoch", &self.public_epoch)
            .field("site_epoch", &self.site_epoch)
            .finish()
    }
}

/// The head of a response as the network stack gave it.
#[derive(Clone, PartialEq, Eq)]
pub struct RqpResponseHead {
    /// The exchange of the response.
    pub exchange: ExchangeId,
    /// The status.
    pub status: u16,
    /// The response field lines in order (decoded body: no content coding).
    pub fields: Vec<FieldLine>,
    /// The final URL after every redirect, from the URL object of the
    /// network stack (DL-040).
    pub final_url: String,
    /// The response came through one or more redirects (H-67).
    pub redirected: bool,
    /// The native SDK saw every response field (H-64).
    pub fields_visible: bool,
    /// What the client knows of the credentials of the final request
    /// (H-62).
    pub credentials: Credentials,
}

impl fmt::Debug for RqpResponseHead {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RqpResponseHead")
            .field("exchange", &self.exchange)
            .field("status", &self.status)
            .field("fields", &self.fields.len())
            .field("redirected", &self.redirected)
            .field("fields_visible", &self.fields_visible)
            .field("credentials", &self.credentials)
            .finish_non_exhaustive()
    }
}

/// One input of an RQP session.
#[derive(Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum RqpInput {
    /// The answer to [`RqpEffect::Lookup`].
    Lookup(Box<RqpLookup>),
    /// The read of [`RqpEffect::Lookup`] failed (H-179): the storage gave
    /// an error, not an answer. A session that waits for its lookup sends
    /// its request at once as a miss and blocks data writes (DL-266, H-185).
    LookupFailed,
    /// The status and the field lines of a response.
    ResponseHead(Box<RqpResponseHead>),
    /// Body bytes of a response, in order.
    BodyChunk {
        /// The exchange of the response.
        exchange: ExchangeId,
        /// The bytes.
        bytes: Vec<u8>,
    },
    /// The body ended without an error.
    BodyEnd {
        /// The exchange of the response.
        exchange: ExchangeId,
    },
    /// The request failed, before or after its head.
    TransportFailed {
        /// The exchange of the request.
        exchange: ExchangeId,
        /// The kind of failure.
        error: TransportError,
    },
    /// A deadline of an [`RqpEffect::ScheduleTimer`] passed (FSM-05).
    Tick,
    /// The app or the user left the page (FSM-04).
    Destroy,
}

impl fmt::Debug for RqpInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Lookup(lookup) => f.debug_tuple("Lookup").field(lookup).finish(),
            Self::LookupFailed => f.write_str("LookupFailed"),
            Self::ResponseHead(head) => f.debug_tuple("ResponseHead").field(head).finish(),
            Self::BodyChunk { exchange, bytes } => f
                .debug_struct("BodyChunk")
                .field("exchange", exchange)
                .field("len", &bytes.len())
                .finish(),
            Self::BodyEnd { exchange } => f
                .debug_struct("BodyEnd")
                .field("exchange", exchange)
                .finish(),
            Self::TransportFailed { exchange, error } => f
                .debug_struct("TransportFailed")
                .field("exchange", exchange)
                .field("error", error)
                .finish(),
            Self::Tick => f.write_str("Tick"),
            Self::Destroy => f.write_str("Destroy"),
        }
    }
}

/// A request of an RQP session.
#[derive(Clone, PartialEq, Eq)]
pub struct RqpRequest {
    /// The id that the answers name.
    pub exchange: ExchangeId,
    /// The RQP field lines of `plan_request`, in order; the adapter adds
    /// its platform and transport fields.
    pub fields: Vec<FieldLine>,
    /// This is the fallback load (section 6.3 item 5).
    pub fallback: bool,
}

impl fmt::Debug for RqpRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RqpRequest")
            .field("exchange", &self.exchange)
            .field("fields", &self.fields.len())
            .field("fallback", &self.fallback)
            .finish()
    }
}

/// One effect of an RQP session. The adapter executes the effects of one
/// call in order.
#[derive(Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum RqpEffect {
    /// Read the entries under these keys and the epochs; answer with
    /// [`RqpInput::Lookup`].
    Lookup {
        /// The key of the request partition.
        request: (Partition, CacheKey),
        /// The key of the `public` partition (only with the setting on).
        public: Option<(Partition, CacheKey)>,
    },
    /// Send the request and report the response.
    Send(RqpRequest),
    /// Give this complete document to the web view as `text/html` with the
    /// encoding `utf-8` and the URL of the session as its base URL (H-66,
    /// DL-040), with the response fields `fields` (H-169).
    Show {
        /// The document bytes (a leading UTF-8 byte order mark stays).
        document: Vec<u8>,
        /// The page fields of the document (`rqp::fields`: the filter of
        /// legacy CL-21 without `Content-Type`, names in lower case, in a
        /// stable order by name): of the response of F, of S updated by
        /// name with the delta for P (DL-256), of S updated by name with
        /// the `304` for S. The cache entry of the decision stores the same
        /// lines (`record::entry_fields`). A response or stored line that
        /// is not a valid field line gives `LoadUrl` in place of `Show`
        /// (DL-257).
        fields: Vec<FieldLine>,
    },
    /// The web view loads the URL of the session itself (a normal load,
    /// FSM-06).
    LoadUrl,
    /// Execute this cache transaction. A transaction that the store
    /// refuses changes nothing; the session does not wait for the outcome.
    Cache(Box<CacheTransaction>),
    /// The response counts for the metric of the per-origin kill switch
    /// (`Decision::metric`).
    Metric(ErrorCode),
    /// Send [`RqpInput::Tick`] at this time unless a later effect of the
    /// session replaces it (FSM-05).
    ScheduleTimer(Instant),
    /// The result of the navigation.
    Result {
        /// The outcome.
        outcome: RqpOutcome,
        /// The catalog code of a rejected response or a failure.
        error: Option<ErrorCode>,
        /// The new document replaces a usable S (DL-238 CR-3): true only
        /// when `outcome` is [`RqpOutcome::Stored`] and the opening lookup
        /// gave an S that `record::stored_snapshot` read back. False for
        /// every other outcome, and for `Stored` without such an S (no
        /// entry, or an entry that does not read back).
        replaced: bool,
    },
    /// The session is closed: no later effect names it.
    Closed,
}

impl fmt::Debug for RqpEffect {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Lookup { request, public } => f
                .debug_struct("Lookup")
                .field("request", request)
                .field("public", public)
                .finish(),
            Self::Send(request) => f.debug_tuple("Send").field(request).finish(),
            Self::Show { document, fields } => f
                .debug_struct("Show")
                .field("len", &document.len())
                .field("fields", &fields.len())
                .finish(),
            Self::LoadUrl => f.write_str("LoadUrl"),
            Self::Cache(_) => f.write_str("Cache(..)"),
            Self::Metric(code) => f.debug_tuple("Metric").field(code).finish(),
            Self::ScheduleTimer(at) => f.debug_tuple("ScheduleTimer").field(at).finish(),
            Self::Result {
                outcome,
                error,
                replaced,
            } => f
                .debug_struct("Result")
                .field("outcome", outcome)
                .field("error", error)
                .field("replaced", replaced)
                .finish(),
            Self::Closed => f.write_str("Closed"),
        }
    }
}

/// The RQP sessions of one engine.
#[derive(Debug)]
pub struct RqpEngine {
    config: RqpEngineConfig,
    next_id: u64,
    /// The open sessions, in id order (the walks are deterministic).
    sessions: BTreeMap<SessionId, Session>,
}

impl RqpEngine {
    /// An engine with no session.
    #[must_use]
    pub const fn new(config: RqpEngineConfig) -> Self {
        Self {
            config,
            next_id: 0,
            sessions: BTreeMap::new(),
        }
    }

    /// The configuration.
    #[must_use]
    pub const fn config(&self) -> &RqpEngineConfig {
        &self.config
    }

    /// A new session for the navigation of `open`. The id is new even when
    /// the session does not open; then the effects end with
    /// [`RqpEffect::Closed`].
    ///
    /// No session opens (the effects are [`RqpEffect::LoadUrl`] and
    /// [`RqpEffect::Closed`], no lookup) when `plan_request` would send no
    /// RQP field to the URL (the allowlist, the scheme of the build),
    /// when the engine has `max_sessions` open sessions, or when the ids
    /// are used up. Else the effects are [`RqpEffect::Lookup`] of the
    /// request key and, with `public_enabled`, of the `public` key, then
    /// [`RqpEffect::ScheduleTimer`] of the lookup deadline: `now` plus
    /// `Deadlines::head_ms` (DL-238 L-2). A [`RqpInput::Tick`] at or after
    /// it while the session waits for the lookup ends the session with
    /// [`RqpEffect::LoadUrl`], [`RqpEffect::Result`] (`Rejected`,
    /// `STORAGE_UNAVAILABLE`) and [`RqpEffect::Closed`].
    pub fn open(&mut self, now: Now, open: RqpOpen) -> (SessionId, Vec<RqpEffect>) {
        let id = SessionId(self.next_id);
        // Ids are never used again: the last id opens no session.
        let Some(next) = self.next_id.checked_add(1) else {
            return (id, vec![RqpEffect::LoadUrl, RqpEffect::Closed]);
        };
        self.next_id = next;
        let navigation = &self.config.navigation;
        let rqp = plan_request(navigation, &open.url, open.partition, None, None, false).rqp;
        if !rqp || self.sessions.len() >= self.config.max_sessions {
            return (id, vec![RqpEffect::LoadUrl, RqpEffect::Closed]);
        }
        let request = Partition::Scoped(open.partition);
        let public_asked = navigation.public_enabled;
        let lookup = RqpEffect::Lookup {
            request: (request, entry_key(request, &open.url)),
            public: public_asked
                .then(|| (Partition::Public, entry_key(Partition::Public, &open.url))),
        };
        let (session, deadline) = Session::new(
            &self.config,
            NewSession {
                url: open.url,
                partition: open.partition,
                nonce: open.nonce,
                platform_fields: open.platform_fields,
                vary_key: open.vary_key,
                public_asked,
                opened: now,
            },
        );
        self.sessions.insert(id, session);
        (id, vec![lookup, deadline])
    }

    /// One input of the session `session`. An input of a closed or unknown
    /// session gives no effect.
    pub fn handle(&mut self, now: Now, session: SessionId, input: RqpInput) -> Vec<RqpEffect> {
        let Some(state) = self.sessions.get_mut(&session) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        if state.handle(&self.config, now, input, &mut out) == Fate::Ends {
            self.sessions.remove(&session);
        }
        out
    }

    /// Stops the session `session` with the catalog code `code` (DL-238,
    /// DL-246: the public stop of one session).
    ///
    /// The effects are [`RqpEffect::LoadUrl`] when the session showed no
    /// document, [`RqpEffect::Result`] (`Rejected`, `code`, not replaced)
    /// and [`RqpEffect::Closed`]. The stop gives no cache effect (FSM-07)
    /// and no `Show`; the session is dropped. An unknown or closed session
    /// gives no effect, so a second stop gives an empty list.
    pub fn stop(&mut self, now: Now, session: SessionId, code: ErrorCode) -> Vec<RqpEffect> {
        let _ = now; // the stop reads no time
        let Some(state) = self.sessions.get_mut(&session) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        // Invariant: `Session::stop` always ends the session (it ends with
        // `Session::end`, which gives `Closed` and `Fate::Ends`), so the
        // session is dropped without a look at the fate.
        let _fate = state.stop(code, &mut out);
        self.sessions.remove(&session);
        out
    }

    /// Reloads the session `session` (FSM-01, H-177): a new navigation to
    /// the same URL, with the same partition, platform fields and `Vary`
    /// key, and the nonce `nonce` for its first network attempt.
    ///
    /// The old session ends without an effect: it gives no write (a
    /// session writes only at its decision, which ends it), and its result
    /// and close belong to a generation that the caller replaces. The new
    /// session opens as [`Self::open`] opens one: a new id, the lookup and
    /// its deadline, or `LoadUrl` and `Closed` when it does not open (the
    /// ids are used up). DL-063: the nonce of an opening is never used
    /// again, so a `nonce` equal to the nonce of the old session is no
    /// nonce (no delta offer, section 3.9).
    ///
    /// `None` for an unknown or closed session: nothing changes.
    pub fn reload(
        &mut self,
        now: Now,
        session: SessionId,
        nonce: Option<Nonce>,
    ) -> Option<(SessionId, Vec<RqpEffect>)> {
        let old = self.sessions.remove(&session)?;
        let used = old.nonce;
        let open = RqpOpen {
            url: old.url,
            partition: old.partition,
            nonce: nonce.filter(|nonce| used != Some(*nonce)),
            platform_fields: old.platform_fields,
            vary_key: old.vary_key,
        };
        Some(self.open(now, open))
    }

    /// The session `session` buffers a body (DL-238 L-3): it waits for the
    /// network, so it holds the buffer of its exchange (up to the F limit)
    /// and the S of its opening lookup. False for a session that waits for
    /// its lookup, and for an unknown or closed session.
    #[must_use]
    pub fn is_buffering(&self, session: SessionId) -> bool {
        self.sessions.get(&session).is_some_and(Session::buffers)
    }

    /// The account of `partition` changed (cache identity rule 4): every
    /// session of the partition stops as [`Self::stop`] stops it, with
    /// `AUTH_PARTITION_CHANGED`. Gives the effects per session, in id order.
    pub fn partition_changed(
        &mut self,
        now: Now,
        partition: PartitionId,
    ) -> Vec<(SessionId, Vec<RqpEffect>)> {
        // At most `max_sessions` ids.
        let ids: Vec<SessionId> = self
            .sessions
            .iter()
            .filter(|(_, session)| session.partition == partition)
            .map(|(id, _)| *id)
            .collect();
        ids.into_iter()
            .map(|id| (id, self.stop(now, id, ErrorCode::AuthPartitionChanged)))
            .collect()
    }
}
