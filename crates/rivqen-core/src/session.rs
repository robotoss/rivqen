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
//!
//! # Rules of the facade (WP-08 S4, T-03; DL-234)
//!
//! - Every call returns a list of actions, never an error (DL-234 (c)):
//!   every failure is a normal load.
//! - Each effect of a session engine maps to one action, in order. The
//!   private modules `rqp` and `legacy` hold the maps of the events and of
//!   the effects.
//! - FSM-06: a session that closes without a delivery to the web view (a
//!   document, a normal load or an intercept answer) gets
//!   [`Action::LoadNormally`] before [`Action::SessionClosed`], except
//!   after [`Engine::cancel`] (the user left the page).
//! - After [`Action::SessionClosed`] no action names the session. An RQP
//!   session is dropped at its close. A legacy session keeps its handle
//!   until [`Engine::cancel`], because the legacy engine keeps the key of a
//!   stopped session until its destroy (CL-07); the adapter calls `cancel`
//!   after `SessionClosed` to free it. This holds also for a legacy
//!   session that `Event::PartitionChanged` stops (the stop call of the
//!   legacy engine, DL-246).
//! - An effect that the facade does not know (a variant that a later
//!   version of a session engine adds) is a defect: the facade gives
//!   [`Action::LoadNormally`] and destroys the session (fail closed).
//! - Request ids (data model section 1, DL-238 M-2): the facade gives each
//!   request of a session (each `Send` effect) a [`RequestId`] from one
//!   checked counter of the engine, so no two requests of one engine have
//!   the same id, and no id is used again. Each handle keeps the map from
//!   its ids to the exchanges of its session (at most
//!   [`MAX_REQUESTS_PER_SESSION`]); an HTTP event with an id that is not in
//!   the map of its handle (an id of another session, or of no request)
//!   gives no action. When the counter or the map is used up, the session
//!   gets a normal load and is destroyed (fail closed, as a defect).
//! - Bounds: at most [`MAX_HANDLES`] handles with a session. When the table
//!   is full, [`Engine::open`] first destroys the closed legacy sessions,
//!   oldest handle first (their CL-07 keys, DL-238 CR-1); when no closed
//!   slot remains, it gives a normal load and no session. The facade copies
//!   no body: it moves the bytes of the event into the session input and of
//!   the effect into the action. It keeps the URL of the navigation per
//!   session (at most `rivqen_url::MAX_URL_BYTES`).
//! - The handle id 0 names no session: [`Engine::on_partition_changed`]
//!   gives the revoke of the partition (R-CACHE-04) under it, and an event
//!   with it gives no action.
//! - Generations (FSM-01, H-177): only [`Engine::reload`] gives a handle
//!   the next generation; the id stays. An event, a `cancel` or a `reload`
//!   with another generation than the current one gives no action. A
//!   legacy reload is the refresh of CL-35 (a new generation of the same
//!   session); an RQP reload is a new navigation of the same URL with the
//!   nonce of the reload (the old RQP session ends without an action).
//! - Memory pressure (DL-238 L-3, H-173): [`Engine::on_memory_pressure`]
//!   with `Critical` stops each session that buffers a body, in handle
//!   order, with `MEMORY_BUDGET_EXCEEDED` and a normal load.

#[cfg(feature = "legacy")]
mod legacy;
mod rqp;

use core::fmt;
use std::collections::BTreeMap;

use rivqen_cache::key::Partition;
use rivqen_cache::txn::{CacheTransaction, Epoch, Expect, Preconditions, TxnOp, Writer};
use rivqen_model::error::ErrorCode;
use rivqen_model::http::FieldLine;
use rivqen_model::ids::{PartitionId, RequestId};
use rivqen_model::safe::Secret;
use rivqen_proto::types::Nonce;
pub use rivqen_session::common::Now;
use rivqen_session::common::{ExchangeId, SessionId};
#[cfg(feature = "legacy")]
pub use rivqen_session::legacy::types::Presentation;
#[cfg(feature = "legacy")]
use rivqen_session::legacy::types::{Input as LegacyInput, OpenContext};
use rivqen_session::rqp::engine::{RqpInput, RqpOpen};
use rivqen_session::rqp::record::VaryKey;
pub use rivqen_session::rqp::types::Build;

use crate::action::{Action, CacheTxn, LoadUrl};
use crate::config::Engine;
use crate::event::{Event, PressureLevel};

/// The most handles with a session that one engine keeps. The RQP engine
/// keeps at most `maxActiveSessions` (16) sessions and the legacy engine at
/// most 256 open sessions and 1024 stopped ones; the bound is above their
/// sum, so it only stops an adapter that never cancels.
pub(crate) const MAX_HANDLES: usize = 2048;

/// The most requests that one handle maps to the exchanges of its session.
/// An RQP session sends at most two requests (the request and the one
/// fallback load); an RQP reload starts a new session with an empty map.
/// A legacy session sends one request per generation (CL-35), so a legacy
/// map that is full drops its oldest entry for a new request: the legacy
/// session keeps at most four exchanges (`MAX_EXCHANGES` of the legacy
/// FSM), so an entry that goes names an exchange that the session no
/// longer reads, or one whose late events only end a wait that has its own
/// deadline (FSM-05). The bound leaves room and keeps the map small.
pub(crate) const MAX_REQUESTS_PER_SESSION: usize = 8;

/// The handle id that names no session.
const ENGINE_ID: u64 = 0;

/// The generation of a new handle; only [`Engine::reload`] increments it
/// (FSM-01).
const FIRST_GENERATION: u32 = 0;

/// The session engine of a handle and the id of the session in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Rqp(SessionId),
    #[cfg(feature = "legacy")]
    Legacy(SessionId),
}

impl Kind {
    /// The session is a legacy session.
    const fn is_legacy(self) -> bool {
        match self {
            Self::Rqp(_) => false,
            #[cfg(feature = "legacy")]
            Self::Legacy(_) => true,
        }
    }
}

/// The state of one handle.
struct Slot {
    generation: u32,
    kind: Kind,
    /// The URL of the navigation, for [`Action::LoadNormally`].
    url: String,
    /// The web view got a document, a normal load or an intercept answer.
    delivered: bool,
    /// The session gave [`Action::SessionClosed`].
    closed: bool,
    /// The request ids of this handle and the exchanges of its session, in
    /// the order of the sends (at most [`MAX_REQUESTS_PER_SESSION`]).
    requests: Vec<(RequestId, ExchangeId)>,
}

impl Slot {
    const fn new(kind: Kind, url: String) -> Self {
        Self {
            generation: FIRST_GENERATION,
            kind,
            url,
            delivered: false,
            closed: false,
            requests: Vec::new(),
        }
    }

    /// The exchange of the request `request` of this handle, or `None` when
    /// the handle gave no request with that id.
    fn exchange(&self, request: RequestId) -> Option<ExchangeId> {
        self.requests
            .iter()
            .find(|(id, _)| *id == request)
            .map(|(_, exchange)| *exchange)
    }
}

impl fmt::Debug for Slot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Slot")
            .field("generation", &self.generation)
            .field("kind", &self.kind)
            .field("url_len", &self.url.len())
            .field("delivered", &self.delivered)
            .field("closed", &self.closed)
            .field("requests", &self.requests.len())
            .finish()
    }
}

/// The request ids of one engine (data model section 1: monotonic per
/// engine). Each id is given once; after the last id, none.
#[derive(Debug)]
pub(crate) struct RequestIds {
    /// The next id; `None` when every id was given.
    next: Option<RequestId>,
}

impl RequestIds {
    const fn new() -> Self {
        Self {
            next: Some(RequestId::FIRST),
        }
    }

    /// A new request id, or `None` when the ids are used up.
    fn allocate(&mut self) -> Option<RequestId> {
        let id = self.next?;
        self.next = id.next();
        Some(id)
    }
}

/// The handles of one engine. A `BTreeMap`, so every walk is in id order
/// and the actions are deterministic.
#[derive(Debug)]
pub(crate) struct Sessions {
    slots: BTreeMap<u64, Slot>,
    /// The id of the next handle; ids are never used again.
    next_id: u64,
    /// The request ids of the engine (DL-238 M-2).
    requests: RequestIds,
    /// The most handles with a session ([`MAX_HANDLES`]; a unit test sets a
    /// smaller table).
    max_handles: usize,
}

impl Sessions {
    pub(crate) const fn new() -> Self {
        Self {
            slots: BTreeMap::new(),
            next_id: ENGINE_ID.saturating_add(1),
            requests: RequestIds::new(),
            max_handles: MAX_HANDLES,
        }
    }

    /// The number of handles with a session.
    pub(crate) fn len(&self) -> usize {
        self.slots.len()
    }

    /// A new handle id, or `None` when the ids are used up.
    fn allocate(&mut self) -> Option<u64> {
        let id = self.next_id;
        self.next_id = id.checked_add(1)?;
        Some(id)
    }

    /// The slot of `handle` when its generation is the current one.
    fn get_mut(&mut self, handle: SessionHandle) -> Option<&mut Slot> {
        self.slots
            .get_mut(&handle.id)
            .filter(|slot| slot.generation == handle.generation)
    }

    /// The slot of `handle` (as [`Self::get_mut`]) and the request ids of
    /// the engine.
    fn slot_and_requests(&mut self, handle: SessionHandle) -> Option<(&mut Slot, &mut RequestIds)> {
        let slot = self
            .slots
            .get_mut(&handle.id)
            .filter(|slot| slot.generation == handle.generation)?;
        Some((slot, &mut self.requests))
    }

    /// The handle id of the session `id` of the engine of `kind`.
    fn find(&self, kind: Kind) -> Option<u64> {
        self.slots
            .iter()
            .find(|(_, slot)| slot.kind == kind)
            .map(|(id, _)| *id)
    }
}

/// The actions of one call for one session.
pub(crate) struct Out<'a> {
    slot: &'a mut Slot,
    /// The request ids of the engine.
    requests: &'a mut RequestIds,
    actions: Vec<Action>,
    /// The call is `cancel`: no normal load at the close (FSM-04).
    cancelling: bool,
    /// An effect that the facade does not know or cannot map (no request
    /// id left).
    defect: bool,
}

impl<'a> Out<'a> {
    const fn new(slot: &'a mut Slot, requests: &'a mut RequestIds, cancelling: bool) -> Self {
        Self {
            slot,
            requests,
            actions: Vec::new(),
            cancelling,
            defect: false,
        }
    }

    /// A new request id for the exchange `exchange` of the session, kept in
    /// the map of the handle. `None` after the close, when the map of an
    /// RQP handle is full, or when the ids of the engine are used up. A
    /// full legacy map drops its oldest entry ([`MAX_REQUESTS_PER_SESSION`]).
    fn request(&mut self, exchange: ExchangeId) -> Option<RequestId> {
        if self.slot.closed {
            return None;
        }
        let full = self.slot.requests.len() >= MAX_REQUESTS_PER_SESSION;
        if full && !self.slot.kind.is_legacy() {
            return None;
        }
        let id = self.requests.allocate()?;
        if full {
            self.slot.requests.remove(0);
        }
        self.slot.requests.push((id, exchange));
        Some(id)
    }

    /// One action. After the close, no action.
    fn push(&mut self, action: Action) {
        if self.slot.closed {
            return;
        }
        if delivers(&action) {
            self.slot.delivered = true;
        }
        self.actions.push(action);
    }

    /// A normal load of the URL of the session.
    fn load_normally(&mut self) {
        let url = self.slot.url.clone();
        self.push(Action::LoadNormally(LoadUrl { url }));
    }

    /// The close: the normal load of FSM-06 when nothing was delivered,
    /// then [`Action::SessionClosed`]. A second close gives nothing.
    fn close(&mut self) {
        if self.slot.closed {
            return;
        }
        if !self.slot.delivered && !self.cancelling {
            self.load_normally();
        }
        self.push(Action::SessionClosed);
        self.slot.closed = true;
    }

    /// An effect that the facade does not map (or a request with no id).
    fn defect(&mut self) {
        self.defect = true;
    }

    /// After a defect: true when the session must be destroyed; then the
    /// normal load is given and the destroy effects close without a second
    /// one.
    fn take_defect(&mut self) -> bool {
        if !self.defect || self.slot.closed {
            return false;
        }
        self.defect = false;
        if !self.cancelling {
            self.load_normally();
            self.cancelling = true;
        }
        true
    }
}

/// The action gives the web view its page: a document, a normal load or an
/// intercept answer.
const fn delivers(action: &Action) -> bool {
    match action {
        Action::LoadNormally(_) | Action::LoadDocument(_) | Action::ShowCachedDocument(_) => true,
        #[cfg(feature = "legacy")]
        Action::Intercept(answer) => matches!(
            answer,
            crate::action::InterceptAnswer::Null(_) | crate::action::InterceptAnswer::Head { .. }
        ),
        _ => false,
    }
}

/// The revoke of a partition (R-CACHE-04): a maintenance write (DL-220),
/// never refused, so its preconditions are not read.
const fn revoke(partition: PartitionId) -> CacheTransaction {
    CacheTransaction {
        op: TxnOp::RevokePartition {
            partition: Partition::Scoped(partition),
        },
        pre: Preconditions {
            entry: Expect::Any,
            writer: Writer::Maintenance,
            partition_epoch: Epoch(0),
            site_epoch: Epoch(0),
        },
    }
}

/// The actions of a normal load of `url` with no session.
fn load_only(url: String) -> Vec<Action> {
    vec![Action::LoadNormally(LoadUrl { url })]
}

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
    /// The settings of the legacy session (CL-03, CL-37).
    #[cfg(feature = "legacy")]
    pub legacy: LegacyOptions,
}

/// The settings of the legacy session of an app (legacy client section 9,
/// CL-03, CL-37; feature `legacy`).
#[cfg(feature = "legacy")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct LegacyOptions {
    /// Quick or Standard (default Quick).
    pub presentation: Presentation,
    /// The request sends `accept-diff: true` (default true).
    pub accept_diff: bool,
    /// The `http` period of CL-19 in milliseconds (default 6 h).
    pub unavailable_time_ms: u64,
    /// The CL-37 switch (default off; no rule reads it, DL-235 (b)).
    pub support_local_server: bool,
}

#[cfg(feature = "legacy")]
impl Default for LegacyOptions {
    fn default() -> Self {
        Self {
            presentation: Presentation::Quick,
            accept_diff: true,
            unavailable_time_ms: rivqen_session::legacy::types::DEFAULT_UNAVAILABLE_TIME_MS,
            support_local_server: false,
        }
    }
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
        s.field("legacy_origins", &self.legacy_origins.len())
            .field("legacy", &self.legacy);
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

/// The protocol of a navigation (DL-234 (f)).
enum Protocol {
    Rqp,
    #[cfg(feature = "legacy")]
    Legacy,
    None,
}

impl Sessions {
    /// Takes the slot of `handle` out when its generation is the current
    /// one.
    fn take(&mut self, handle: SessionHandle) -> Option<Slot> {
        self.get_mut(handle)?;
        self.slots.remove(&handle.id)
    }

    /// Keeps `slot` under `id` unless it is closed. A legacy slot stays
    /// after its close until `cancel` (CL-07); an RQP slot goes.
    fn keep(&mut self, id: u64, slot: Slot) {
        if slot.closed && matches!(slot.kind, Kind::Rqp(_)) {
            return;
        }
        self.slots.insert(id, slot);
    }
}

impl Engine {
    /// The protocol of a navigation to `origin`: RQP when the origin is in
    /// the RQP allowlist, else legacy when it is in the legacy origins and
    /// the legacy engine exists, else none.
    fn protocol_of(&self, origin: &str) -> Protocol {
        let protocols = &self.config.protocols;
        if protocols.rqp_allowlist.iter().any(|entry| entry == origin) {
            return Protocol::Rqp;
        }
        #[cfg(feature = "legacy")]
        if self.legacy.is_some() && protocols.legacy_origins.iter().any(|entry| entry == origin) {
            return Protocol::Legacy;
        }
        Protocol::None
    }

    /// A new session for the navigation of `request` (core API section 1).
    /// A navigation that no protocol serves gives a handle with the
    /// action `LoadNormally` only; its later events give no action.
    ///
    /// The URL goes through `rivqen_url::parse`; a URL that does not parse
    /// gets no protocol (a normal load). When [`MAX_HANDLES`] handles have a
    /// session, the closed legacy sessions are destroyed first, oldest
    /// handle first (DL-238 CR-1); with no closed one left, a normal load
    /// and no session.
    pub fn open(&mut self, now: Now, request: OpenRequest) -> (SessionHandle, Vec<Action>) {
        let Some(id) = self.sessions.allocate() else {
            return (
                SessionHandle::new(ENGINE_ID, FIRST_GENERATION),
                load_only(request.url),
            );
        };
        let handle = SessionHandle::new(id, FIRST_GENERATION);
        let Ok(url) = rivqen_url::parse(&request.url) else {
            return (handle, load_only(request.url));
        };
        if !self.make_room(now) {
            return (handle, load_only(request.url));
        }
        match self.protocol_of(url.origin()) {
            Protocol::Rqp => {
                let open = RqpOpen {
                    url,
                    partition: request.partition,
                    nonce: request.nonce.map(Nonce),
                    platform_fields: request.platform_fields,
                    vary_key: VaryKey(request.vary_key),
                };
                let (session, effects) = self.rqp.open(now, open);
                let mut slot = Slot::new(Kind::Rqp(session), request.url);
                let mut out = Out::new(&mut slot, &mut self.sessions.requests, false);
                let rqp_engine = &mut self.rqp;
                rqp::apply(&mut out, effects, || {
                    rqp_engine.handle(now, session, RqpInput::Destroy)
                });
                let actions = out.actions;
                self.sessions.keep(id, slot);
                (handle, actions)
            }
            #[cfg(feature = "legacy")]
            Protocol::Legacy => {
                let Some(engine) = self.legacy.as_mut() else {
                    return (handle, load_only(request.url));
                };
                let context = OpenContext {
                    url,
                    partition: request.partition,
                    anonymous: request.anonymous,
                    network_valid: request.network_valid,
                    platform_fields: request.platform_fields,
                    vary_key: VaryKey(request.vary_key),
                };
                let (session, effects) = engine.open(now, context);
                let mut slot = Slot::new(Kind::Legacy(session), request.url);
                let mut out = Out::new(&mut slot, &mut self.sessions.requests, false);
                legacy::apply(&mut out, effects, || {
                    engine.handle(now, session, LegacyInput::Destroy)
                });
                let actions = out.actions;
                // A legacy session that closes at its open never opened
                // (CL-07, CL-08 bounds): the engine keeps no key of it.
                if !slot.closed {
                    self.sessions.keep(id, slot);
                }
                (handle, actions)
            }
            Protocol::None => (handle, load_only(request.url)),
        }
    }

    /// One event of the session `session`.
    ///
    /// The event maps to the input of the session engine of the handle and
    /// each effect to one action, in order. `NavigationCancelled` is
    /// [`Engine::cancel`]; `PartitionChanged` stops the session as a
    /// partition change does (see [`Event::PartitionChanged`]). An event
    /// that the session has no input for gives no action, and so does an
    /// HTTP event with a request id that this handle did not give. A
    /// handle of an older generation, of a closed session or of no session
    /// gives no action.
    pub fn handle(&mut self, now: Now, session: SessionHandle, event: Event) -> Vec<Action> {
        match event {
            Event::NavigationCancelled => return self.cancel(now, session),
            Event::PartitionChanged => return self.stop(now, session),
            _ => {}
        }
        let Some((slot, requests)) = self.sessions.slot_and_requests(session) else {
            return Vec::new();
        };
        if slot.closed {
            return Vec::new();
        }
        let actions = match slot.kind {
            Kind::Rqp(id) => {
                let Some(input) = rqp::input(event, slot) else {
                    return Vec::new();
                };
                let effects = self.rqp.handle(now, id, input);
                let mut out = Out::new(slot, requests, false);
                let rqp_engine = &mut self.rqp;
                rqp::apply(&mut out, effects, || {
                    rqp_engine.handle(now, id, RqpInput::Destroy)
                });
                out.actions
            }
            #[cfg(feature = "legacy")]
            Kind::Legacy(id) => {
                let Some(engine) = self.legacy.as_mut() else {
                    return Vec::new();
                };
                let mut effects = Vec::new();
                for input in legacy::inputs(event, slot) {
                    effects.extend(engine.handle(now, id, input));
                }
                let mut out = Out::new(slot, requests, false);
                legacy::apply(&mut out, effects, || {
                    engine.handle(now, id, LegacyInput::Destroy)
                });
                out.actions
            }
        };
        if let Some(slot) = self.sessions.take(session) {
            self.sessions.keep(session.id, slot);
        }
        actions
    }

    /// The user or the app left the page (FSM-04). Idempotent: a second
    /// call gives no action.
    ///
    /// The session gets its destroy input; its effects map to actions
    /// (the result, the end of the open intercept answers) and end with
    /// [`Action::SessionClosed`], with no normal load. A session that is
    /// already closed gives no action; a legacy one gets its destroy, which
    /// frees its key (CL-07).
    pub fn cancel(&mut self, now: Now, session: SessionHandle) -> Vec<Action> {
        let Some(mut slot) = self.sessions.take(session) else {
            return Vec::new();
        };
        match slot.kind {
            Kind::Rqp(id) => {
                if slot.closed {
                    return Vec::new();
                }
                let effects = self.rqp.handle(now, id, RqpInput::Destroy);
                let mut out = Out::new(&mut slot, &mut self.sessions.requests, true);
                rqp::apply(&mut out, effects, Vec::new);
                out.close();
                out.actions
            }
            #[cfg(feature = "legacy")]
            Kind::Legacy(id) => {
                let Some(engine) = self.legacy.as_mut() else {
                    return Vec::new();
                };
                let effects = engine.handle(now, id, LegacyInput::Destroy);
                if slot.closed {
                    // The destroy of a stopped session only frees its key
                    // (CL-07); the engine gives no effect for it, and no
                    // action names a closed session.
                    drop(effects);
                    return Vec::new();
                }
                let mut out = Out::new(&mut slot, &mut self.sessions.requests, true);
                legacy::apply(&mut out, effects, Vec::new);
                out.close();
                out.actions
            }
        }
    }

    /// `Event::PartitionChanged` of one handle (DL-238 L-1, CR-2): the
    /// session stops as [`Engine::on_partition_changed`] stops it, not as
    /// [`Engine::cancel`]: its result, a normal load when nothing was
    /// delivered (FSM-06), and [`Action::SessionClosed`]. The revoke of the
    /// partition and the stop of the other sessions stay with
    /// [`Engine::on_partition_changed`]. A closed session gives no action.
    ///
    /// The session gets the stop call of its engine (DL-246):
    ///
    /// - RQP: `RqpEngine::stop` with `AUTH_PARTITION_CHANGED`: the normal
    ///   load, the result `Rejected` with that code (a fallback), the
    ///   close. No write. The closed slot goes.
    /// - Legacy: `LegacyEngine::stop`, the stop of CL-06 (the result codes
    ///   of the session, the null answers of the waiting intercepts, the
    ///   end of the open streams). The engine keeps the key until the
    ///   destroy (CL-07), so the closed slot stays until [`Engine::cancel`],
    ///   as after [`Engine::on_partition_changed`].
    ///
    /// The stop effects end with the close of the session; the facade
    /// closes the slot also when an engine gives no effect (fail closed).
    /// The stop gives no request, so a defect needs no destroy.
    fn stop(&mut self, now: Now, handle: SessionHandle) -> Vec<Action> {
        let Some(mut slot) = self.sessions.take(handle) else {
            return Vec::new();
        };
        if slot.closed {
            self.sessions.keep(handle.id, slot);
            return Vec::new();
        }
        let requests = &mut self.sessions.requests;
        let actions = match slot.kind {
            Kind::Rqp(id) => {
                let effects = self.rqp.stop(now, id, ErrorCode::AuthPartitionChanged);
                let mut out = Out::new(&mut slot, requests, false);
                rqp::apply(&mut out, effects, Vec::new);
                out.close();
                out.actions
            }
            #[cfg(feature = "legacy")]
            Kind::Legacy(id) => {
                let effects = self
                    .legacy
                    .as_mut()
                    .map_or_else(Vec::new, |engine| engine.stop(now, id));
                let mut out = Out::new(&mut slot, requests, false);
                legacy::apply(&mut out, effects, Vec::new);
                out.close();
                out.actions
            }
        };
        self.sessions.keep(handle.id, slot);
        actions
    }

    /// Room for one more handle: true when the table has fewer than its
    /// bound of handles, after the closed legacy sessions are destroyed,
    /// oldest handle first (DL-238 CR-1).
    fn make_room(&mut self, now: Now) -> bool {
        while self.sessions.len() >= self.sessions.max_handles {
            if !self.free_oldest_closed(now) {
                return false;
            }
        }
        true
    }

    /// Destroys the closed legacy session with the oldest handle: its slot
    /// goes and the legacy engine frees its key (CL-07). The destroy of a
    /// closed session gives no effect that an action could name (no action
    /// names a closed session), so its effects are dropped. False when no
    /// closed legacy session has a handle.
    #[cfg(feature = "legacy")]
    fn free_oldest_closed(&mut self, now: Now) -> bool {
        let oldest = self
            .sessions
            .slots
            .iter()
            .find_map(|(id, slot)| match slot.kind {
                Kind::Legacy(session) if slot.closed => Some((*id, session)),
                Kind::Legacy(_) | Kind::Rqp(_) => None,
            });
        let Some((id, session)) = oldest else {
            return false;
        };
        self.sessions.slots.remove(&id);
        if let Some(engine) = self.legacy.as_mut() {
            drop(engine.handle(now, session, LegacyInput::Destroy));
        }
        true
    }

    /// Without the legacy engine no closed session keeps a handle (an RQP
    /// session is dropped at its close).
    #[cfg(not(feature = "legacy"))]
    const fn free_oldest_closed(&mut self, now: Now) -> bool {
        let _ = (self, now);
        false
    }

    /// The account of `partition` changed (cache identity rule 4): the
    /// actions of each session that stops.
    ///
    /// The first entry has the handle id 0 (no session) and holds the one
    /// revoke of the partition (R-CACHE-04, a maintenance write), also when
    /// no session is open. Then each stopped session of both engines, in
    /// handle order: its result, a normal load when nothing was delivered
    /// (FSM-06), and [`Action::SessionClosed`].
    pub fn on_partition_changed(
        &mut self,
        now: Now,
        partition: PartitionId,
    ) -> Vec<(SessionHandle, Vec<Action>)> {
        let mut groups: BTreeMap<u64, Vec<Action>> = BTreeMap::new();
        for (session, effects) in self.rqp.partition_changed(now, partition) {
            // A session without a handle gives no action: the facade never
            // made a handle for it.
            let Some(id) = self.sessions.find(Kind::Rqp(session)) else {
                continue;
            };
            let Sessions {
                slots, requests, ..
            } = &mut self.sessions;
            let Some(slot) = slots.get_mut(&id) else {
                continue;
            };
            let mut out = Out::new(slot, requests, false);
            let rqp_engine = &mut self.rqp;
            rqp::apply(&mut out, effects, || {
                rqp_engine.handle(now, session, RqpInput::Destroy)
            });
            groups.entry(id).or_default().extend(out.actions);
        }
        #[cfg(feature = "legacy")]
        if let Some(engine) = self.legacy.as_mut() {
            for (id, session, effects) in legacy::stopped(&self.sessions, engine, now, partition) {
                let Sessions {
                    slots, requests, ..
                } = &mut self.sessions;
                let Some(slot) = slots.get_mut(&id) else {
                    continue;
                };
                let mut out = Out::new(slot, requests, false);
                legacy::apply(&mut out, effects, || {
                    engine.handle(now, session, LegacyInput::Destroy)
                });
                groups.entry(id).or_default().extend(out.actions);
            }
        }
        let mut result = Vec::with_capacity(groups.len().saturating_add(1));
        result.push((
            SessionHandle::new(ENGINE_ID, FIRST_GENERATION),
            vec![Action::CommitCache(CacheTxn::new(revoke(partition)))],
        ));
        for (id, actions) in groups {
            let generation = self
                .sessions
                .slots
                .get(&id)
                .map_or(FIRST_GENERATION, |slot| slot.generation);
            let handle = SessionHandle::new(id, generation);
            if let Some(slot) = self.sessions.take(handle) {
                self.sessions.keep(id, slot);
            }
            result.push((handle, actions));
        }
        result
    }

    /// The OS asked to reduce memory (storage section 4; DL-238 L-3,
    /// H-173).
    ///
    /// `Moderate` stops no session: the facade holds no cache data, and a
    /// session keeps only what a later event needs. `Critical` stops each
    /// session that buffers a body (the RQP engine waits for the network;
    /// a legacy exchange buffers a body that did not end), in handle order,
    /// one group per session:
    ///
    /// - RQP: the stop of the engine with `MEMORY_BUDGET_EXCEEDED`: the
    ///   normal load, the result (a fallback with that code), the close.
    /// - Legacy: the stop of CL-06 (its result, the null answers of the
    ///   waiting intercepts, the incomplete end of the open streams), with
    ///   the result code `MEMORY_BUDGET_EXCEEDED` (DL-264). A normal load
    ///   comes before the close when the web view got nothing (FSM-06) or
    ///   when a stream to the web view ended incomplete (the page is cut).
    ///   The engine keeps the key until [`Engine::cancel`] (CL-07).
    ///
    /// The stop writes nothing (FSM-07). A session that does not buffer, a
    /// closed session and a handle with no session get no group.
    pub fn on_memory_pressure(
        &mut self,
        now: Now,
        level: PressureLevel,
    ) -> Vec<(SessionHandle, Vec<Action>)> {
        match level {
            PressureLevel::Moderate => return Vec::new(),
            PressureLevel::Critical => {}
        }
        // At most `MAX_HANDLES` ids, in handle order (a `BTreeMap` walk).
        let buffering: Vec<u64> = self
            .sessions
            .slots
            .iter()
            .filter(|(_, slot)| !slot.closed && self.buffers(slot.kind))
            .map(|(id, _)| *id)
            .collect();
        let mut groups = Vec::with_capacity(buffering.len());
        for id in buffering {
            // Invariant: `id` comes from the walk above and no slot went
            // since, so the slot is there; a missing one gives no group.
            let Some(mut slot) = self.sessions.slots.remove(&id) else {
                continue;
            };
            let handle = SessionHandle::new(id, slot.generation);
            let requests = &mut self.sessions.requests;
            let actions = match slot.kind {
                Kind::Rqp(session) => {
                    let effects = self.rqp.stop(now, session, ErrorCode::MemoryBudgetExceeded);
                    let mut out = Out::new(&mut slot, requests, false);
                    rqp::apply(&mut out, effects, Vec::new);
                    out.close();
                    out.actions
                }
                #[cfg(feature = "legacy")]
                Kind::Legacy(session) => {
                    let effects = self
                        .legacy
                        .as_mut()
                        .map_or_else(Vec::new, |engine| engine.stop(now, session));
                    let mut out = Out::new(&mut slot, requests, false);
                    legacy::stop_for_memory(&mut out, effects);
                    out.actions
                }
            };
            self.sessions.keep(id, slot);
            groups.push((handle, actions));
        }
        groups
    }

    /// The session of `kind` buffers a body (DL-238 L-3).
    fn buffers(&self, kind: Kind) -> bool {
        match kind {
            Kind::Rqp(session) => self.rqp.is_buffering(session),
            #[cfg(feature = "legacy")]
            Kind::Legacy(session) => self
                .legacy
                .as_ref()
                .is_some_and(|engine| engine.is_buffering(session)),
        }
    }

    /// Reloads the session `session` (FSM-01, H-177, DL-238 CR-5): the
    /// same id with the next generation, and the actions of the new
    /// generation. From now on only the new handle reaches the session; the
    /// old one gives no action.
    ///
    /// - Legacy: the refresh of CL-35 with `network_valid` (CL-10): a new
    ///   generation of the same session with a new lookup and cookie read
    ///   (the waiting intercepts get `null`; the document of the old
    ///   generation counts as delivered). The legacy request has no nonce,
    ///   so `nonce` is not read.
    /// - RQP: a new navigation of the same URL, partition, platform fields
    ///   and `Vary` key with `nonce` for its first network attempt (`None`:
    ///   no delta offer). The old RQP session ends without an action: it
    ///   gives no write, and its result belongs to the old generation.
    ///   DL-063: a `nonce` equal to the nonce of the old session is no
    ///   nonce. `network_valid` is not read: RQP has no offline rule.
    ///
    /// An old, closed or unknown handle gives the same handle back and no
    /// action. A handle at the last generation cannot get a next one: its
    /// session ends as a defect ends it (a normal load, the destroy, the
    /// close) and the same handle comes back.
    pub fn reload(
        &mut self,
        now: Now,
        session: SessionHandle,
        nonce: Option<[u8; 16]>,
        network_valid: bool,
    ) -> (SessionHandle, Vec<Action>) {
        let Some(mut slot) = self.sessions.take(session) else {
            return (session, Vec::new());
        };
        if slot.closed {
            self.sessions.keep(session.id, slot);
            return (session, Vec::new());
        }
        let Some(generation) = slot.generation.checked_add(1) else {
            return (session, self.fail_closed(now, slot));
        };
        let actions = match slot.kind {
            Kind::Rqp(old) => {
                let Some((id, effects)) = self.rqp.reload(now, old, nonce.map(Nonce)) else {
                    // Invariant: an open RQP slot names an open RQP session
                    // (the session ends only with `Closed`, which closes
                    // the slot, and a closed RQP slot goes). Fail closed.
                    return (session, self.fail_closed(now, slot));
                };
                slot = Slot::new(Kind::Rqp(id), slot.url);
                slot.generation = generation;
                let mut out = Out::new(&mut slot, &mut self.sessions.requests, false);
                let rqp_engine = &mut self.rqp;
                rqp::apply(&mut out, effects, || {
                    rqp_engine.handle(now, id, RqpInput::Destroy)
                });
                out.actions
            }
            #[cfg(feature = "legacy")]
            Kind::Legacy(id) => {
                let Some(engine) = self.legacy.as_mut() else {
                    // Invariant: a legacy slot exists only with the legacy
                    // engine (`open` makes one only then). Fail closed.
                    return (session, self.fail_closed(now, slot));
                };
                let effects = engine.handle(now, id, LegacyInput::Refresh { network_valid });
                slot.generation = generation;
                let mut out = Out::new(&mut slot, &mut self.sessions.requests, false);
                legacy::apply(&mut out, effects, || {
                    engine.handle(now, id, LegacyInput::Destroy)
                });
                out.actions
            }
        };
        #[cfg(not(feature = "legacy"))]
        let _ = network_valid; // only the legacy refresh reads it
        self.sessions.keep(session.id, slot);
        (SessionHandle::new(session.id, generation), actions)
    }

    /// Ends the open session of `slot` (taken out of the table) as a defect
    /// ends it: a normal load, the effects of its destroy, the close. The
    /// slot goes: the destroy frees the legacy key (CL-07).
    fn fail_closed(&mut self, now: Now, mut slot: Slot) -> Vec<Action> {
        let requests = &mut self.sessions.requests;
        match slot.kind {
            Kind::Rqp(id) => {
                let effects = self.rqp.handle(now, id, RqpInput::Destroy);
                let mut out = Out::new(&mut slot, requests, false);
                out.load_normally();
                rqp::apply(&mut out, effects, Vec::new);
                out.close();
                out.actions
            }
            #[cfg(feature = "legacy")]
            Kind::Legacy(id) => {
                let effects = self.legacy.as_mut().map_or_else(Vec::new, |engine| {
                    engine.handle(now, id, LegacyInput::Destroy)
                });
                let mut out = Out::new(&mut slot, requests, false);
                out.load_normally();
                legacy::apply(&mut out, effects, Vec::new);
                out.close();
                out.actions
            }
        }
    }
}

#[cfg(test)]
mod tests;
