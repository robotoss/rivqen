// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! The core facade `rivqen_core::Engine` with arbitrary event sequences
//! over both protocols (WP-08 S4, T-04; core API sections 2 and 5;
//! session FSM section 2).
//!
//! One engine serves an RQP origin, a legacy origin and an origin with no
//! session. The adapter of the target answers each `CacheLookup` from the
//! fake store of the test kit and applies each `CommitCache` at once, so a
//! later navigation sees the entry of an earlier one. The responses are
//! those of RQP and legacy client fixtures (read once at start) or raw
//! responses from the input.
//!
//! # Input
//!
//! The first byte sets the engine: bit 0 the `public` partition, bit 1
//! the legacy presentation Standard, bit 2 at most 2 sessions (else 8),
//! bit 3 authenticated caching. Then steps, at most [`MAX_STEPS`]: one
//! byte selects the step (modulo 16), the next bytes are its arguments
//! (a missing byte is 0). A handle, a request and a response are picked
//! modulo the number of items. The raw response step reads a status, at
//! most [`MAX_FIELDS`] field lines of at most [`MAX_NAME`] and
//! [`MAX_VALUE`] bytes, and a body of at most [`MAX_BODY`] bytes; an open
//! with a URL of the input reads at most [`MAX_URL`] bytes. So one input
//! makes at most a few MiB of events.
//!
//! | Step | Arguments | Call |
//! |---|---|---|
//! | 0 | target (RQP, RQP, legacy, none, URL of the input), flags (other partition, nonce, no network) | `open` |
//! | 1 | handle, shift (none, request epoch, site epoch, `public` epoch, disabled; bit 7: the read failed) | the lookup answer from the store, or `CacheFailed` (H-179) |
//! | 2 | handle, cookie bit | `Cookie` |
//! | 3 | handle, request, response, flags (credentials, redirect, fields not seen) | `HttpResponseHead` |
//! | 4 | handle, request, response, start (u16), length (u16) | `HttpBodyChunk` of a part of the body |
//! | 5 | handle, request | `HttpCompleted` |
//! | 6 | handle, request, response, pieces, flags | the head, the body in pieces, the end |
//! | 7 | handle, request, kind | `HttpFailed` |
//! | 8 | handle, seconds | `Tick` after the time moves |
//! | 9 | handle, which | a web view event or `Intercept` |
//! | 10 | handle, how | `cancel`, `NavigationCancelled`, `PartitionChanged` |
//! | 11 | other partition bit | `on_partition_changed` |
//! | 12 | — | `on_memory_pressure` (`Moderate`, then `Critical`) |
//! | 13 | status (u16), field count, fields, body (u16 length) | a raw response for later steps |
//! | 14 | flags (legacy, other partition, nonce, cancel at the end), response, pieces, ready | a whole navigation |
//! | 15 | handle, flags (nonce, no network) | `reload` (FSM-01, H-177) |
//!
//! The responses: the RQP full document of `page-a`, the delta to
//! `page-b`, a `304` with the etag of `page-a`, a `public` document, a
//! document that the markup check refuses, a normal page, a `500`; the
//! legacy first load, `304`, data update, template change and
//! `cache-offline: http`; then the raw responses. The seeds are in
//! `fuzz/seeds/session_events/`.
//!
//! # Invariants beyond "no panic"
//!
//! - No action names a session after its `SessionClosed`; `SessionClosed`
//!   is the last action of its list. A close for another reason than
//!   `cancel` comes after a delivery (a document, a normal load, an
//!   intercept answer; FSM-06). `cancel` and `NavigationCancelled` give
//!   no normal load, end an open session with `SessionClosed`, and a
//!   second `cancel` gives nothing (FSM-04). `PartitionChanged` of a
//!   handle stops its session as a partition change does (FSM-06 holds)
//!   and gives no cache write (DL-238 L-1).
//! - An origin with no protocol gets one `LoadNormally` and no other
//!   action. Every `LoadNormally` names the URL of its navigation.
//! - An RQP navigation sends at most two requests, the second one the
//!   fallback load, and gives the web view one page. A legacy navigation
//!   sends at most one request.
//! - Every `CommitCache` of a session names the request writer of its
//!   partition with the epoch of its opening lookup (DL-220); the store
//!   gives no error. A partition change gives first the one revoke of the
//!   partition under the handle id 0 (a maintenance write), then only
//!   sessions of that partition, in handle order, each closed.
//! - `reload` keeps the id and gives a later generation, never an old one;
//!   a closed handle gives itself back with no action, and so does the
//!   handle before a reload (its events and `cancel` give no action). An
//!   RQP reload is a new navigation (two requests and one page again); a
//!   legacy reload allows one more request.
//! - `on_memory_pressure`: `Moderate` gives no group; `Critical` gives one
//!   group per stopped session, in handle order, each of an open session
//!   that it closes, each with a result that names
//!   `MEMORY_BUDGET_EXCEEDED`, and no cache write.
//! - `CacheFailed` (H-179, DL-266 to DL-268): an RQP session that waits
//!   for its lookup goes on as a miss (`SendHttpRequest` with no fallback,
//!   then `ScheduleTimer`), else gives no action. A legacy opening closes:
//!   only `LoadNormally` or `Intercept(Null)`, then `SessionClosed`; at
//!   most one normal load, never with a `null` answer. A legacy refresh
//!   gives no request, no write and no close at once. After it the
//!   session can only remove or disable (H-185, RQP until a reload). The handle
//!   before a reload gives no action for it.
//! - No `Debug` text of an action holds the host or the path.
//! - After the steps, a drain answers the lookups and cookie reads, gives
//!   a `Tick` after every deadline and `WebViewReady`: then every RQP
//!   session is closed and every open legacy session has delivered.

#![no_main]

use std::collections::VecDeque;
use std::sync::OnceLock;

use libfuzzer_sys::fuzz_target;
use rivqen_cache::driver::StorageDriver;
use rivqen_cache::key::Partition;
use rivqen_cache::partition::Credentials;
use rivqen_cache::txn::{Epoch, TxnOp, Writer};
use rivqen_core::action::{Action, InterceptAnswer, LookupSpec};
use rivqen_core::config::{Engine, EngineConfig};
use rivqen_core::event::{
    BodyChunk, Event, HttpFailure, HttpFailureKind, InterceptId, LookupResult, PressureLevel,
    ResponseMeta, Snapshot,
};
use rivqen_core::session::{Now, OpenRequest, Presentation, SessionHandle};
use rivqen_model::error::ErrorCode;
use rivqen_model::http::FieldLine;
use rivqen_model::ids::{PartitionId, RequestId};
use rivqen_model::safe::Secret;
use rivqen_model::time::{Instant, UnixTime};
use rivqen_testkit::exchange;
use rivqen_testkit::rqp_client;
use rivqen_testkit::store::FakeStore;

const RQP_ORIGIN: &str = "https://shop.example.com";
const RQP_URL: &str = "https://shop.example.com/catalog";
const LEGACY_ORIGIN: &str = "https://legacy.example.com";
const LEGACY_URL: &str = "https://legacy.example.com/catalog";
const NONE_URL: &str = "https://other.example.com/catalog";
const P: PartitionId = PartitionId::from_bytes([7; 32]);
const Q: PartitionId = PartitionId::from_bytes([8; 32]);
const WALL: u64 = 1_800_000_000;
/// Later than every deadline of the default limits.
const PAST_EVERY_DEADLINE: u64 = 200_000;
const DRAIN_ROUNDS: usize = 4;

/// The most steps of one input.
const MAX_STEPS: usize = 64;
/// The most raw responses of one input.
const MAX_RAW: usize = 4;
/// The most field lines of a raw response.
const MAX_FIELDS: usize = 8;
/// The most bytes of a field name and of a field value.
const MAX_NAME: usize = 32;
const MAX_VALUE: usize = 128;
/// The most bytes of a raw body.
const MAX_BODY: usize = 4096;
/// The most bytes of a URL of the input.
const MAX_URL: usize = 255;
/// The most pieces of a body.
const MAX_PIECES: usize = 8;
/// The most handles of one input (an open over it is skipped).
const MAX_HANDLES: usize = 32;

/// Markers that no `Debug` text of an action may hold.
const MARKERS: [&str; 2] = ["example.com", "catalog"];

#[derive(Clone)]
struct Canned {
    status: u16,
    fields: Vec<FieldLine>,
    body: Vec<u8>,
}

struct Fixtures {
    responses: Vec<Canned>,
    nonce: [u8; 16],
}

fn rqp(id: &str) -> Canned {
    let fixture = rqp_client::client_fixture(id).expect("an RQP client fixture");
    let response = fixture.client_response().expect("a response");
    Canned {
        status: response.status,
        fields: response.headers,
        body: fixture.response_body.clone().unwrap_or_default(),
    }
}

fn legacy(id: &str, index: usize) -> Canned {
    let root = rivqen_testkit::fixtures_root().join("legacy");
    let exchanges = exchange::load_dir(&root.join(id), &root.join("pages"))
        .expect("a legacy client fixture")
        .exchanges;
    let response = exchanges[index].response.clone().expect("a response");
    Canned {
        status: response.status,
        fields: response.fields,
        body: response
            .body
            .map(|b| b.bytes().to_vec())
            .unwrap_or_default(),
    }
}

fn fixtures() -> &'static Fixtures {
    static FIXTURES: OnceLock<Fixtures> = OnceLock::new();
    FIXTURES.get_or_init(|| {
        let full = rqp("FX-RQ-C05-TYPE-UPPERCASE");
        let etag = full
            .fields
            .iter()
            .find(|f| f.is("etag"))
            .map(|f| f.value.clone())
            .expect("an etag");
        let nonce = rqp_client::client_fixture("FX-RQ-C32-NONCE-ACCEPTED")
            .expect("an RQP client fixture")
            .client_context_data()
            .expect("a context")
            .nonce
            .expect("a nonce");
        let html = vec![FieldLine::new("content-type", "text/html; charset=utf-8")];
        let responses = vec![
            full,
            rqp("FX-RQ-C32-NONCE-ACCEPTED"),
            Canned {
                status: 304,
                fields: vec![FieldLine::new("etag", etag)],
                body: Vec::new(),
            },
            rqp("FX-RQ-C24-PUBLIC-NO-CREDENTIALS"),
            rqp("FX-RQ-C08-SCRIPT"),
            Canned {
                status: 200,
                fields: html,
                body: b"<p>plain</p>".to_vec(),
            },
            Canned {
                status: 500,
                fields: Vec::new(),
                body: b"error".to_vec(),
            },
            legacy("FX-LEG-CL-CS03-Q", 0),
            legacy("FX-LEG-CL-CS03-Q", 1),
            legacy("FX-LEG-CL-CS04-Q", 1),
            legacy("FX-LEG-CL-CS06-Q", 1),
            legacy("FX-LEG-CL-CS08-Q", 1),
        ];
        Fixtures {
            responses,
            nonce: rqp_client::nonce(&nonce).expect("a nonce").0,
        }
    })
}

/// The bytes of the input; a byte after the end is 0.
struct Reader<'a> {
    data: &'a [u8],
    at: usize,
}

impl Reader<'_> {
    fn byte(&mut self) -> u8 {
        let byte = self.data.get(self.at).copied().unwrap_or(0);
        self.at = self.at.saturating_add(1);
        byte
    }

    fn done(&self) -> bool {
        self.at >= self.data.len()
    }

    fn u16(&mut self) -> u16 {
        u16::from_be_bytes([self.byte(), self.byte()])
    }

    /// At most `max` bytes, the length first (one byte, or two when `max`
    /// is over 255).
    fn bytes(&mut self, max: usize) -> Vec<u8> {
        let len = if max > 255 {
            usize::from(self.u16())
        } else {
            usize::from(self.byte())
        };
        let len = len.min(max);
        let start = self.at.min(self.data.len());
        let end = start.saturating_add(len).min(self.data.len());
        self.at = self.at.saturating_add(len);
        self.data[start..end].to_vec()
    }

    fn text(&mut self, max: usize) -> String {
        String::from_utf8_lossy(&self.bytes(max)).into_owned()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Proto {
    Rqp,
    Legacy,
    None,
}

#[derive(Debug)]
struct Track {
    handle: SessionHandle,
    proto: Proto,
    url: String,
    partition: PartitionId,
    closed: bool,
    delivered: bool,
    sends: Vec<RequestId>,
    lookups: VecDeque<LookupSpec>,
    cookie: bool,
    opening: Option<Epoch>,
    /// The reloads of a legacy session (one request each).
    reloads: usize,
    /// A cache read of the session failed (H-179): only removal or disable can pass.
    write_off: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Cause {
    Cancel,
    Other,
}

const fn delivers(action: &Action) -> bool {
    matches!(
        action,
        Action::LoadNormally(_)
            | Action::LoadDocument(_)
            | Action::ShowCachedDocument(_)
            | Action::Intercept(InterceptAnswer::Null(_) | InterceptAnswer::Head { .. })
    )
}

fn check(track: &mut Track, actions: &[Action], cause: Cause) {
    if track.closed {
        assert!(actions.is_empty(), "an action after SessionClosed");
        return;
    }
    assert!(track.proto != Proto::None || actions.is_empty());
    for (i, action) in actions.iter().enumerate() {
        let text = format!("{action:?}");
        for marker in MARKERS {
            assert!(!text.contains(marker), "Debug holds {marker}");
        }
        if delivers(action) {
            assert!(
                !(track.delivered && track.proto == Proto::Rqp),
                "a second RQP delivery"
            );
            track.delivered = true;
        }
        match action {
            Action::SessionClosed => {
                assert_eq!(i + 1, actions.len(), "SessionClosed is the last action");
                if cause == Cause::Other {
                    assert!(track.delivered, "FSM-06");
                }
                track.closed = true;
            }
            Action::LoadNormally(load) => {
                assert_eq!(load.url, track.url);
                assert!(cause != Cause::Cancel, "a normal load at cancel");
            }
            Action::SendHttpRequest(spec) => {
                assert!(!track.sends.contains(&spec.request));
                track.sends.push(spec.request);
                match track.proto {
                    Proto::Rqp => {
                        assert!(track.sends.len() <= 2, "a third RQP request");
                        assert_eq!(spec.fallback, track.sends.len() == 2);
                    }
                    Proto::Legacy => {
                        assert!(
                            track.sends.len() <= 1 + track.reloads,
                            "a second legacy request in a generation"
                        );
                        assert!(!spec.fallback);
                    }
                    Proto::None => panic!("a request with no session"),
                }
            }
            Action::CommitCache(txn) => {
                assert!(
                    !track.write_off
                        || matches!(
                            txn.transaction().op,
                            TxnOp::Remove { .. } | TxnOp::DisableKey { .. }
                        ),
                    "a data write after CacheFailed"
                );
                let opening = track.opening.expect("a write after the lookup answer");
                assert_eq!(
                    txn.transaction().pre.writer,
                    Writer::request(track.partition, opening)
                );
            }
            Action::CacheLookup(spec) => {
                assert_eq!(spec.request.partition, Partition::Scoped(track.partition));
                track.lookups.push_back(*spec);
            }
            Action::ReadCookie => {
                assert_eq!(track.proto, Proto::Legacy);
                track.cookie = true;
            }
            _ => {}
        }
    }
}

struct Run {
    engine: Engine,
    store: FakeStore,
    mono: u64,
    tracks: Vec<Track>,
    raw: Vec<Canned>,
}

impl Run {
    const fn now(&self) -> Now {
        Now {
            mono: Instant(self.mono),
            wall: UnixTime(WALL + self.mono / 1000),
        }
    }

    fn response(&self, pick: u8) -> &Canned {
        let fixed = &fixtures().responses;
        let index = usize::from(pick) % (fixed.len() + self.raw.len());
        fixed
            .get(index)
            .or_else(|| self.raw.get(index - fixed.len()))
            .expect("an index in range")
    }

    fn record(&mut self, index: usize, actions: &[Action], cause: Cause) {
        check(&mut self.tracks[index], actions, cause);
        for action in actions {
            if let Action::CommitCache(txn) = action {
                self.store
                    .apply(txn.clone().into_transaction())
                    .expect("the store takes every transaction");
            }
        }
    }

    fn event(&mut self, index: usize, event: Event) {
        let cause = if matches!(event, Event::NavigationCancelled) {
            Cause::Cancel
        } else {
            Cause::Other
        };
        let stop = matches!(event, Event::PartitionChanged);
        let handle = self.tracks[index].handle;
        let actions = self.engine.handle(self.now(), handle, event);
        if stop {
            assert!(
                !actions.iter().any(|a| matches!(a, Action::CommitCache(_))),
                "a write at the partition event of a handle"
            );
        }
        self.record(index, &actions, cause);
    }

    fn cancel(&mut self, index: usize) {
        let handle = self.tracks[index].handle;
        let open = !self.tracks[index].closed;
        let actions = self.engine.cancel(self.now(), handle);
        if open {
            assert_eq!(actions.last(), Some(&Action::SessionClosed));
        }
        self.record(index, &actions, Cause::Cancel);
        assert!(self.engine.cancel(self.now(), handle).is_empty());
    }

    fn open(&mut self, url: String, proto: Proto, other: bool, nonce: bool, network: bool) {
        if self.tracks.len() >= MAX_HANDLES {
            return;
        }
        let partition = if other { Q } else { P };
        let mut request = OpenRequest::new(url.clone(), partition, Secret::new([3; 32]));
        request.network_valid = network;
        if nonce {
            request.nonce = Some(fixtures().nonce);
        }
        let (handle, actions) = self.engine.open(self.now(), request);
        assert_ne!(handle.id(), 0);
        assert!(self.tracks.iter().all(|t| t.handle != handle));
        // A URL of the input can name a protocol origin.
        let proto = match proto {
            Proto::None => match rivqen_url::parse(&url) {
                Ok(parsed) if parsed.origin() == RQP_ORIGIN => Proto::Rqp,
                Ok(parsed) if parsed.origin() == LEGACY_ORIGIN => Proto::Legacy,
                _ => Proto::None,
            },
            known => known,
        };
        self.tracks.push(Track {
            handle,
            proto,
            url: url.clone(),
            partition,
            closed: proto == Proto::None,
            delivered: false,
            sends: Vec::new(),
            lookups: VecDeque::new(),
            cookie: false,
            opening: None,
            reloads: 0,
            write_off: false,
        });
        if proto == Proto::None {
            assert!(
                matches!(actions.as_slice(), [Action::LoadNormally(l)] if l.url == url),
                "no session: one normal load"
            );
            return;
        }
        let index = self.tracks.len() - 1;
        self.record(index, &actions, Cause::Other);
    }

    fn answer(&mut self, index: usize, shift: u8) {
        let wall = self.now().wall;
        let due = self.tracks[index].lookups.pop_front();
        if shift & 0x80 != 0 {
            self.failed(index, due.is_some());
            return;
        }
        let mut answer = match due {
            Some(spec) => {
                let key = spec.request;
                let entry = self
                    .store
                    .read(key.partition, &key.key, wall)
                    .ok()
                    .flatten();
                let mut answer = LookupResult::new(
                    entry.map(Snapshot::new),
                    self.store.partition_epoch(key.partition).expect("an epoch"),
                    self.store.site_epoch().expect("an epoch"),
                );
                answer.disabled = self
                    .store
                    .key_disabled(key.partition, &key.key, wall)
                    .expect("a disabled state");
                if let Some(public) = spec.public {
                    answer.public = self
                        .store
                        .read(public.partition, &public.key, wall)
                        .ok()
                        .flatten()
                        .map(Snapshot::new);
                    answer.public_epoch = self
                        .store
                        .partition_epoch(public.partition)
                        .expect("an epoch");
                }
                answer
            }
            None => LookupResult::new(None, Epoch(0), Epoch(0)),
        };
        match shift % 6 {
            1 => answer.request_epoch = Epoch(answer.request_epoch.0.wrapping_add(1)),
            2 => answer.site_epoch = Epoch(answer.site_epoch.0.wrapping_add(1)),
            3 => answer.public_epoch = Epoch(answer.public_epoch.0.wrapping_add(1)),
            4 => answer.disabled = true,
            _ => {}
        }
        let track = &mut self.tracks[index];
        if !track.closed && track.opening.is_none() {
            track.opening = Some(answer.request_epoch);
        }
        self.event(index, Event::CacheResult(answer));
    }

    /// `CacheFailed` for the track `index`; `due`: a lookup of the track
    /// had no answer yet.
    fn failed(&mut self, index: usize, due: bool) {
        let track = &self.tracks[index];
        let (open, proto, handle) = (!track.closed, track.proto, track.handle);
        let actions = self.engine.handle(self.now(), handle, Event::CacheFailed);
        if open && proto == Proto::Rqp && !actions.is_empty() {
            assert!(
                matches!(
                    actions.as_slice(),
                    [Action::SendHttpRequest(spec), Action::ScheduleTimer(_)] if !spec.fallback
                ),
                "an RQP failed lookup goes on as a miss"
            );
            // RQP has no lookup epochs. A removal uses the zero epoch.
            self.tracks[index].opening = Some(Epoch(0));
            self.tracks[index].write_off = true;
        }
        if open && proto == Proto::Legacy {
            if let Some((Action::SessionClosed, body)) = actions.split_last() {
                let loads = body
                    .iter()
                    .filter(|a| matches!(a, Action::LoadNormally(_)))
                    .count();
                let nulls = body
                    .iter()
                    .filter(|a| matches!(a, Action::Intercept(InterceptAnswer::Null(_))))
                    .count();
                assert_eq!(loads + nulls, body.len(), "a failed opening only answers");
                assert!(loads <= 1, "one normal load");
                assert!(loads == 0 || nulls == 0, "a normal load and null answers");
            } else {
                assert!(
                    !actions.iter().any(|a| matches!(
                        a,
                        Action::SendHttpRequest(_) | Action::CommitCache(_) | Action::SessionClosed
                    )),
                    "a failed refresh read gives no request, write or close"
                );
                if due {
                    self.tracks[index].write_off = true;
                }
            }
        }
        self.record(index, &actions, Cause::Other);
    }

    fn request(&self, index: usize, req: u8) -> RequestId {
        let sends = &self.tracks[index].sends;
        match (req % 4, sends.first(), sends.last()) {
            (0 | 1, _, Some(last)) => *last,
            (2, Some(first), _) => *first,
            _ => RequestId::new(u64::from(req)),
        }
    }

    fn head(&mut self, index: usize, id: RequestId, pick: u8, flags: u8) {
        let canned = self.response(pick).clone();
        let mut head = ResponseMeta::new(
            id,
            canned.status,
            canned.fields,
            self.tracks[index].url.clone(),
        );
        head.credentials = match flags % 3 {
            0 => Credentials::Absent,
            1 => Credentials::Present,
            _ => Credentials::Unknown,
        };
        head.redirected = flags & 0x10 != 0;
        head.fields_visible = flags & 0x20 == 0;
        self.event(index, Event::HttpResponseHead(head));
    }

    fn respond(
        &mut self,
        index: usize,
        id: RequestId,
        pick: u8,
        pieces: u8,
        flags: u8,
        ready: Option<u8>,
    ) {
        self.head(index, id, pick, flags);
        let body = self.response(pick).body.clone();
        let pieces = usize::from(pieces).clamp(1, MAX_PIECES);
        let size = body.len().div_ceil(pieces).max(1);
        for (position, part) in body.chunks(size).enumerate() {
            if ready == Some(u8::try_from(position).unwrap_or(u8::MAX)) {
                self.event(index, Event::WebViewReady);
            }
            self.mono = self.mono.saturating_add(1);
            self.event(
                index,
                Event::HttpBodyChunk(BodyChunk::new(id, part.to_vec())),
            );
        }
        self.event(index, Event::HttpCompleted(id));
    }

    fn pick(&self, h: u8) -> Option<usize> {
        (!self.tracks.is_empty()).then(|| usize::from(h) % self.tracks.len())
    }

    fn partition_changed(&mut self, partition: PartitionId) {
        let groups = self.engine.on_partition_changed(self.now(), partition);
        let ((engine_handle, revoke), rest) = groups.split_first().expect("the revoke");
        assert_eq!(engine_handle.id(), 0);
        let [Action::CommitCache(txn)] = revoke.as_slice() else {
            panic!("one revoke");
        };
        assert_eq!(
            txn.transaction().op,
            TxnOp::RevokePartition {
                partition: Partition::Scoped(partition)
            }
        );
        assert_eq!(txn.transaction().pre.writer, Writer::Maintenance);
        self.store
            .apply(txn.clone().into_transaction())
            .expect("the store takes the revoke");
        let mut previous = 0;
        for (handle, actions) in rest {
            assert!(handle.id() > previous, "groups in handle order");
            previous = handle.id();
            let index = self
                .tracks
                .iter()
                .position(|t| t.handle == *handle)
                .expect("a known handle");
            assert_eq!(self.tracks[index].partition, partition);
            assert!(!self.tracks[index].closed);
            self.record(index, actions, Cause::Other);
            assert!(self.tracks[index].closed, "the session stops");
        }
    }

    fn reload(&mut self, index: usize, nonce: bool, network: bool) {
        let old = self.tracks[index].handle;
        let nonce = nonce.then(|| fixtures().nonce);
        let (handle, actions) = self.engine.reload(self.now(), old, nonce, network);
        if self.tracks[index].closed {
            assert_eq!(handle, old, "a closed handle gives itself back");
            assert!(actions.is_empty(), "a closed handle: no action");
            return;
        }
        assert_eq!(handle.id(), old.id(), "reload keeps the id");
        assert!(
            handle.generation() > old.generation(),
            "reload never gives back an old generation"
        );
        let track = &mut self.tracks[index];
        track.handle = handle;
        match track.proto {
            Proto::Rqp => {
                track.sends.clear();
                track.lookups.clear();
                track.delivered = false;
                track.opening = None;
                track.write_off = false;
            }
            Proto::Legacy => track.reloads += 1,
            Proto::None => panic!("an open track has a protocol"),
        }
        self.record(index, &actions, Cause::Other);
        let now = self.now();
        assert!(
            self.engine
                .handle(now, old, Event::Tick(Instant(u64::MAX)))
                .is_empty()
        );
        assert!(self.engine.handle(now, old, Event::CacheFailed).is_empty());
        assert_eq!(self.engine.reload(now, old, None, true), (old, Vec::new()));
        assert!(self.engine.cancel(now, old).is_empty());
    }

    fn pressure(&mut self) {
        let moderate = self
            .engine
            .on_memory_pressure(self.now(), PressureLevel::Moderate);
        assert!(moderate.is_empty(), "Moderate stops nothing");
        let groups = self
            .engine
            .on_memory_pressure(self.now(), PressureLevel::Critical);
        let mut previous = 0;
        for (handle, actions) in groups {
            assert!(handle.id() > previous, "groups in handle order");
            previous = handle.id();
            let index = self
                .tracks
                .iter()
                .position(|t| t.handle == handle)
                .expect("a known handle");
            assert!(!self.tracks[index].closed, "a group of a closed session");
            assert!(
                !actions.iter().any(|a| matches!(a, Action::CommitCache(_))),
                "a write at memory pressure"
            );
            assert!(
                actions.iter().any(|a| matches!(
                    a,
                    Action::Result(r) if r.error == Some(ErrorCode::MemoryBudgetExceeded)
                )),
                "the result names MEMORY_BUDGET_EXCEEDED"
            );
            self.record(index, &actions, Cause::Other);
            assert!(self.tracks[index].closed, "the session stops");
        }
    }

    fn step(&mut self, input: &mut Reader<'_>) {
        self.mono = self.mono.saturating_add(1);
        let code = input.byte() % 16;
        match code {
            0 => {
                let target = input.byte();
                let flags = input.byte();
                let (url, proto) = match target % 5 {
                    0 | 1 => (RQP_URL.to_owned(), Proto::Rqp),
                    2 => (LEGACY_URL.to_owned(), Proto::Legacy),
                    3 => (NONE_URL.to_owned(), Proto::None),
                    _ => (input.text(MAX_URL), Proto::None),
                };
                self.open(url, proto, flags & 1 != 0, flags & 2 != 0, flags & 4 == 0);
            }
            11 => {
                let other = input.byte() & 1 != 0;
                self.partition_changed(if other { Q } else { P });
            }
            12 => self.pressure(),
            13 => {
                let status = input.u16();
                let count = usize::from(input.byte()) % (MAX_FIELDS + 1);
                let fields = (0..count)
                    .map(|_| FieldLine::new(input.text(MAX_NAME), input.text(MAX_VALUE)))
                    .collect();
                let body = input.bytes(MAX_BODY);
                if self.raw.len() < MAX_RAW {
                    self.raw.push(Canned {
                        status,
                        fields,
                        body,
                    });
                }
            }
            14 => {
                // A whole navigation.
                let flags = input.byte();
                let pick = input.byte();
                let pieces = input.byte();
                let ready = input.byte();
                let legacy = flags & 1 != 0;
                let (url, proto) = if legacy {
                    (LEGACY_URL, Proto::Legacy)
                } else {
                    (RQP_URL, Proto::Rqp)
                };
                let before = self.tracks.len();
                self.open(url.to_owned(), proto, flags & 2 != 0, flags & 4 != 0, true);
                if self.tracks.len() == before {
                    return;
                }
                let index = before;
                while !self.tracks[index].lookups.is_empty() {
                    self.answer(index, 0);
                }
                if self.tracks[index].cookie {
                    self.tracks[index].cookie = false;
                    self.event(index, Event::Cookie(None));
                }
                let id = self.request(index, 0);
                self.respond(index, id, pick, pieces, 0x00, legacy.then_some(ready % 4));
                if legacy {
                    self.event(index, Event::WebViewReady);
                }
                if flags & 8 != 0 {
                    self.cancel(index);
                }
            }
            _ => {
                let h = input.byte();
                let Some(index) = self.pick(h) else {
                    return;
                };
                match code {
                    1 => {
                        let shift = input.byte();
                        self.answer(index, shift);
                    }
                    2 => {
                        self.tracks[index].cookie = false;
                        let value =
                            (input.byte() & 1 != 0).then(|| Secret::new("sid=1".to_owned()));
                        self.event(index, Event::Cookie(value));
                    }
                    3 => {
                        let id = self.request(index, input.byte());
                        let pick = input.byte();
                        let flags = input.byte();
                        self.head(index, id, pick, flags);
                    }
                    4 => {
                        let id = self.request(index, input.byte());
                        let body = self.response(input.byte()).body.clone();
                        let start = usize::from(input.u16()).min(body.len());
                        let len = usize::from(input.u16());
                        let end = start.saturating_add(len).min(body.len());
                        self.event(
                            index,
                            Event::HttpBodyChunk(BodyChunk::new(id, body[start..end].to_vec())),
                        );
                    }
                    5 => {
                        let id = self.request(index, input.byte());
                        self.event(index, Event::HttpCompleted(id));
                    }
                    6 => {
                        let id = self.request(index, input.byte());
                        let pick = input.byte();
                        let pieces = input.byte();
                        let flags = input.byte();
                        self.respond(index, id, pick, pieces, flags, None);
                    }
                    7 => {
                        let id = self.request(index, input.byte());
                        let kind = match input.byte() % 4 {
                            0 => HttpFailureKind::Refused,
                            1 => HttpFailureKind::Connection,
                            2 => HttpFailureKind::Tls,
                            _ => HttpFailureKind::Read,
                        };
                        self.event(index, Event::HttpFailed(HttpFailure::new(id, kind)));
                    }
                    8 => {
                        let advance = u64::from(input.byte()).saturating_mul(1_000);
                        self.mono = self.mono.saturating_add(advance);
                        let at = Instant(self.mono);
                        self.event(index, Event::Tick(at));
                    }
                    9 => {
                        let which = input.byte();
                        let event = match which % 7 {
                            0 => Event::WebViewReady,
                            1 => Event::BridgeReady,
                            2 => Event::PageRendered,
                            3 => Event::PageMessageRequest,
                            4 => Event::MemoryPressure(PressureLevel::Critical),
                            _ => Event::Intercept(InterceptId(u64::from(which))),
                        };
                        self.event(index, event);
                    }
                    15 => {
                        let flags = input.byte();
                        self.reload(index, flags & 1 != 0, flags & 2 == 0);
                    }
                    _ => match input.byte() % 3 {
                        0 => self.cancel(index),
                        1 => self.event(index, Event::NavigationCancelled),
                        _ => self.event(index, Event::PartitionChanged),
                    },
                }
            }
        }
    }

    fn drain(&mut self) {
        for _ in 0..DRAIN_ROUNDS {
            for index in 0..self.tracks.len() {
                if self.tracks[index].closed {
                    continue;
                }
                while !self.tracks[index].lookups.is_empty() {
                    self.answer(index, 0);
                }
                if self.tracks[index].cookie {
                    self.tracks[index].cookie = false;
                    self.event(index, Event::Cookie(None));
                }
            }
            self.mono = self.mono.saturating_add(PAST_EVERY_DEADLINE);
            for index in 0..self.tracks.len() {
                if self.tracks[index].closed {
                    continue;
                }
                let at = Instant(self.mono);
                self.event(index, Event::Tick(at));
                if self.tracks[index].proto == Proto::Legacy {
                    self.event(index, Event::WebViewReady);
                }
            }
        }
        for track in &self.tracks {
            match track.proto {
                Proto::Rqp => assert!(track.closed, "an RQP session ends"),
                Proto::Legacy => {
                    assert!(track.closed || track.delivered, "a legacy session delivers")
                }
                Proto::None => {}
            }
        }
    }
}

fn engine(flags: u8) -> Engine {
    let mut config = EngineConfig::default();
    config.limits.max_active_sessions = if flags & 4 != 0 { 2 } else { 8 };
    config.protocols.rqp_allowlist = vec![RQP_ORIGIN.to_owned()];
    config.protocols.legacy_origins = vec![LEGACY_ORIGIN.to_owned()];
    config.protocols.authenticated_cache = flags & 8 != 0;
    if flags & 1 != 0 {
        config.protocols.public_enabled = true;
        config.protocols.public_origins = vec![RQP_ORIGIN.to_owned()];
    }
    if flags & 2 != 0 {
        config.protocols.legacy.presentation = Presentation::Standard;
    }
    Engine::new(config).expect("a valid configuration")
}

fuzz_target!(|data: &[u8]| {
    let mut input = Reader { data, at: 0 };
    let flags = input.byte();
    let mut store = FakeStore::new();
    store
        .recover(UnixTime(WALL))
        .expect("an empty store recovers");
    let mut run = Run {
        engine: engine(flags),
        store,
        mono: 0,
        tracks: Vec::new(),
        raw: Vec::new(),
    };
    for _ in 0..MAX_STEPS {
        if input.done() {
            break;
        }
        run.step(&mut input);
    }
    run.drain();
});
