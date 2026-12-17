// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! Properties of the facade `rivqen_core::Engine` for random event
//! sequences over both protocols (WP-08 S4, T-04; core API sections 2 and
//! 5; session FSM section 2).
//!
//! One engine serves an RQP origin, a legacy origin and an origin with no
//! session. An adapter with the fake store of the test kit answers every
//! `CacheLookup` from the store and applies every `CommitCache` at once, so
//! a later navigation finds the entry of an earlier one (a stored S, a
//! `304`, a delta, a legacy data update). The responses come from the RQP
//! client fixtures and the canonical legacy client fixtures; any response
//! can go to any session and to any request id, in parts, in any order.
//!
//! Properties of every call (`check`):
//!
//! - No call panics; the same events give the same actions.
//! - No action names a session after its `SessionClosed` (also after
//!   `cancel`, FSM-04, core API section 2 rule 5). An event of a handle
//!   of an earlier navigation, of a closed session, of no session or of
//!   the engine (id 0) gives no action (rule 4). The handle before a
//!   `reload` is such a handle: its events, `cancel` and `reload` give no
//!   action.
//! - `reload` (FSM-01, H-177) keeps the id and gives a later generation,
//!   never an old one; a closed handle gives itself back with no action.
//!   An RQP reload is a new navigation (its own two requests and one
//!   page); a legacy reload is a new generation of the same session (one
//!   more request at most).
//! - `on_memory_pressure` (DL-238 L-3): `Moderate` stops nothing;
//!   `Critical` gives one group per stopped session, in handle order, each
//!   of an open session, each closed by it (FSM-06 holds), each with a
//!   result that names `MEMORY_BUDGET_EXCEEDED`, and no cache write.
//! - `CacheFailed` (H-179, DL-266 to DL-268; `Answer` with shift 6): an
//!   RQP session that waits for its lookup sends its request at once as a
//!   miss (`SendHttpRequest` with no fallback, `ScheduleTimer`), else gives
//!   no action. A legacy opening that fails closes: only `LoadNormally` or
//!   `Intercept(Null)` answers, then `SessionClosed`; at most one normal
//!   load, never together with a `null` answer. A legacy refresh that
//!   fails gives no request, no write and no close at once. After it the
//!   session can only remove or disable (H-185, RQP until a reload).
//! - `SessionClosed` is the last action of its list. A session that closes
//!   for another reason than `cancel` has a delivery to the web view (a
//!   document, a normal load of the URL of the navigation, an intercept
//!   answer) before it (FSM-06). `cancel` and `NavigationCancelled` give
//!   no normal load and end an open session with `SessionClosed`; a second
//!   `cancel` gives nothing. `PartitionChanged` of a handle stops its
//!   session as a partition change does (FSM-06 holds) and gives no cache
//!   write: the revoke comes from `on_partition_changed` (DL-238 L-1).
//! - Every `SendHttpRequest` of the engine has a new request id: no two
//!   requests of one engine share an id (data model section 1, DL-238
//!   M-2).
//! - An RQP navigation sends at most two requests: the request, then at
//!   most one fallback load (`RequestSpec::fallback`). A legacy navigation
//!   sends at most one per generation. No session sends for an origin
//!   with no protocol.
//! - Every `CommitCache` of a session names the request writer of its
//!   partition with the epoch of its opening lookup (DL-220), and the store
//!   gives no error for it; the partition change gives the one revoke of
//!   the partition under the handle id 0, as a maintenance write.
//! - An RQP navigation gives the web view one page: one document or one
//!   normal load (DL-234 (a)).
//! - Every `LoadNormally` names the URL of its navigation; the `Debug` text
//!   of no action holds the host, the path or page bytes.
//!
//! After the random events, a drain answers every lookup and cookie read,
//! gives a `Tick` after every deadline and `WebViewReady`: then every RQP
//! session is closed and every legacy session has delivered (FSM-05,
//! FSM-06: the fallback is always reachable).
//!
//! The delivery properties (core API section 5): for any split of the body
//! into chunks and any position of the web view events among them, the
//! delivered document is the network bytes.
//!
//! The run needs both protocols, so the file needs the feature `legacy`
//! (`core_prop_delivery.rs` runs its RQP property without it).

#![cfg(feature = "legacy")]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::too_many_lines
)]

use std::collections::VecDeque;
use std::sync::OnceLock;

use proptest::prelude::*;
use proptest::test_runner::TestCaseResult;
use rivqen_cache::driver::StorageDriver;
use rivqen_cache::key::Partition;
use rivqen_cache::partition::Credentials;
use rivqen_cache::txn::{Epoch, TxnOp, Writer};
use rivqen_core::action::{Action, InterceptAnswer, LoadUrl, LookupSpec};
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
use rivqen_testkit::exchange::{self, Response};
use rivqen_testkit::rqp_client;
use rivqen_testkit::store::FakeStore;

const RQP_ORIGIN: &str = "https://shop.example.com";
const RQP_URL: &str = "https://shop.example.com/catalog";
const LEGACY_ORIGIN: &str = "https://legacy.example.com";
const LEGACY_URL: &str = "https://legacy.example.com/catalog";
const NONE_URL: &str = "https://other.example.com/catalog";
const BAD_URL: &str = "https://user:pass@shop.example.com/catalog";
const P: PartitionId = PartitionId::from_bytes([7; 32]);
const Q: PartitionId = PartitionId::from_bytes([8; 32]);
const WALL: u64 = 1_800_000_000;
/// Later than every deadline of the default limits (30 s).
const PAST_EVERY_DEADLINE: u64 = 200_000;
/// The drain runs at most this many rounds.
const DRAIN_ROUNDS: usize = 4;

/// The RQP fixture of a full document of `page-a` (stored, `etag` of its
/// revision).
const RQP_FULL: &str = "FX-RQ-C05-TYPE-UPPERCASE";
/// The RQP fixture of the delta `page-a` to `page-b` for its nonce.
const RQP_DELTA: &str = "FX-RQ-C32-NONCE-ACCEPTED";
/// An RQP full document in the `public` partition.
const RQP_PUBLIC: &str = "FX-RQ-C24-PUBLIC-NO-CREDENTIALS";
/// An RQP full document that the markup check refuses.
const RQP_SCRIPT: &str = "FX-RQ-C08-SCRIPT";

/// Markers that no `Debug` text of an action may hold.
const MARKERS: [&str; 6] = ["example.com", "catalog", "<html", "<!", "<p", "sid="];

/// One response of the menu.
#[derive(Clone)]
struct Canned {
    status: u16,
    fields: Vec<FieldLine>,
    body: Vec<u8>,
}

/// The responses of the RQP fixtures and of the legacy fixtures.
struct Menu {
    rqp: Vec<Canned>,
    legacy: Vec<Canned>,
    /// The nonce of [`RQP_DELTA`] (the delta is bound to it).
    delta_nonce: [u8; 16],
}

fn lines(pairs: &[(&str, &str)]) -> Vec<FieldLine> {
    pairs.iter().map(|(n, v)| FieldLine::new(*n, *v)).collect()
}

fn rqp(id: &str) -> Canned {
    let fixture = rqp_client::client_fixture(id).unwrap();
    let response = fixture.client_response().unwrap();
    Canned {
        status: response.status,
        fields: response.headers,
        body: fixture.response_body.clone().unwrap_or_default(),
    }
}

fn legacy_response(id: &str, exchange: usize) -> Canned {
    let root = rivqen_testkit::fixtures_root().join("legacy");
    let exchanges = exchange::load_dir(&root.join(id), &root.join("pages")).unwrap();
    let Response {
        status,
        fields,
        body,
    } = exchanges.exchanges[exchange].response.clone().unwrap();
    Canned {
        status,
        fields,
        body: body.map(|b| b.bytes().to_vec()).unwrap_or_default(),
    }
}

fn menu() -> &'static Menu {
    static MENU: OnceLock<Menu> = OnceLock::new();
    MENU.get_or_init(|| {
        let full = rqp(RQP_FULL);
        let etag = full
            .fields
            .iter()
            .find(|f| f.is("etag"))
            .map(|f| f.value.clone())
            .unwrap();
        let nonce = rqp_client::client_fixture(RQP_DELTA)
            .unwrap()
            .client_context_data()
            .unwrap()
            .nonce
            .unwrap();
        let rqp = vec![
            full,
            rqp(RQP_DELTA),
            Canned {
                status: 304,
                fields: lines(&[("etag", &etag)]),
                body: Vec::new(),
            },
            rqp(RQP_SCRIPT),
            rqp(RQP_PUBLIC),
            Canned {
                status: 200,
                fields: lines(&[("content-type", "text/html; charset=utf-8")]),
                body: b"<p>plain</p>".to_vec(),
            },
            Canned {
                status: 304,
                fields: lines(&[("cache-control", "no-store")]),
                body: Vec::new(),
            },
            Canned {
                status: 500,
                fields: Vec::new(),
                body: b"error".to_vec(),
            },
        ];
        let legacy = vec![
            // CS03: a first load, then a `304`.
            legacy_response("FX-LEG-CL-CS03-Q", 0),
            legacy_response("FX-LEG-CL-CS03-Q", 1),
            // CS04: a data update; CS06: a template change; CS08:
            // `cache-offline: http`.
            legacy_response("FX-LEG-CL-CS04-Q", 1),
            legacy_response("FX-LEG-CL-CS06-Q", 1),
            legacy_response("FX-LEG-CL-CS08-Q", 1),
            // A single http directive after a failed refresh lookup.
            legacy_response("FX-LEG-CL-KEY-DISABLED-Q", 0),
        ];
        Menu {
            rqp,
            legacy,
            delta_nonce: rqp_client::nonce(&nonce).unwrap().0,
        }
    })
}

/// The protocol that the engine gives the URL of an open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Proto {
    Rqp,
    Legacy,
    None,
}

/// The response `kind` for a session of `proto`: below
/// [`OWN_KINDS`] one of its own protocol, else one of the other protocol.
fn canned(proto: Proto, kind: u8) -> &'static Canned {
    let menu = menu();
    let (own, other) = match proto {
        Proto::Legacy => (&menu.legacy, &menu.rqp),
        Proto::Rqp | Proto::None => (&menu.rqp, &menu.legacy),
    };
    let list = if kind < OWN_KINDS { own } else { other };
    &list[usize::from(kind) % list.len()]
}

/// The kinds below this one are responses of the protocol of the session.
const OWN_KINDS: u8 = 12;

/// One step of a run. Indexes pick modulo the number of items.
#[derive(Debug, Clone)]
enum Op {
    Open {
        target: u8,
        other: bool,
        nonce: bool,
        network: bool,
    },
    Answer {
        h: usize,
        shift: u8,
    },
    Cookie {
        h: usize,
        some: bool,
    },
    Head {
        h: usize,
        req: u8,
        kind: u8,
        credentials: u8,
        redirected: bool,
    },
    Chunk {
        h: usize,
        req: u8,
        kind: u8,
        part: u8,
    },
    End {
        h: usize,
        req: u8,
    },
    Respond {
        h: usize,
        req: u8,
        kind: u8,
        credentials: u8,
        pieces: u8,
    },
    Fail {
        h: usize,
        req: u8,
        kind: u8,
    },
    Tick {
        h: usize,
        advance: u8,
    },
    View {
        h: usize,
        which: u8,
    },
    Cancel {
        h: usize,
        how: u8,
    },
    PartitionChanged {
        other: bool,
    },
    Pressure,
    /// `reload` of the handle `h` (FSM-01, H-177).
    Reload {
        h: usize,
        nonce: bool,
        network: bool,
    },
    /// A whole navigation: the open, the lookup answer, the cookie
    /// answer, the response in `pieces` chunks with `WebViewReady` at the
    /// position `ready`, then (with `leave`) the cancel.
    Flow {
        legacy: bool,
        other: bool,
        nonce: bool,
        kind: u8,
        pieces: u8,
        ready: u8,
        leave: bool,
    },
}

fn op() -> impl Strategy<Value = Op> {
    let h = 0_usize..6;
    let req = 0_u8..4;
    let kind = 0_u8..16;
    prop_oneof![
        3 => (0_u8..5, any::<bool>(), any::<bool>(), prop::bool::weighted(0.9)).prop_map(
            |(target, other, nonce, network)| Op::Open { target, other, nonce, network }
        ),
        3 => (h.clone(), 0_u8..7).prop_map(|(h, shift)| Op::Answer { h, shift }),
        2 => (h.clone(), any::<bool>()).prop_map(|(h, some)| Op::Cookie { h, some }),
        1 => (h.clone(), req.clone(), kind.clone(), 0_u8..3, prop::bool::weighted(0.1)).prop_map(
            |(h, req, kind, credentials, redirected)| Op::Head { h, req, kind, credentials, redirected }
        ),
        1 => (h.clone(), req.clone(), kind.clone(), 0_u8..3)
            .prop_map(|(h, req, kind, part)| Op::Chunk { h, req, kind, part }),
        1 => (h.clone(), req.clone()).prop_map(|(h, req)| Op::End { h, req }),
        4 => (h.clone(), req.clone(), kind, 0_u8..3, 1_u8..5).prop_map(
            |(h, req, kind, credentials, pieces)| Op::Respond { h, req, kind, credentials, pieces }
        ),
        1 => (h.clone(), req, 0_u8..4).prop_map(|(h, req, kind)| Op::Fail { h, req, kind }),
        2 => (h.clone(), 0_u8..7).prop_map(|(h, advance)| Op::Tick { h, advance }),
        3 => (h.clone(), 0_u8..7).prop_map(|(h, which)| Op::View { h, which }),
        2 => (h.clone(), any::<bool>(), prop::bool::weighted(0.9))
            .prop_map(|(h, nonce, network)| Op::Reload { h, nonce, network }),
        1 => (h, 0_u8..3).prop_map(|(h, how)| Op::Cancel { h, how }),
        1 => any::<bool>().prop_map(|other| Op::PartitionChanged { other }),
        1 => Just(Op::Pressure),
        4 => (
            any::<bool>(),
            any::<bool>(),
            any::<bool>(),
            0_u8..OWN_KINDS,
            1_u8..5,
            0_u8..7,
            prop::bool::weighted(0.7),
        )
            .prop_map(|(legacy, other, nonce, kind, pieces, ready, leave)| Op::Flow {
                legacy,
                other,
                nonce,
                kind,
                pieces,
                ready,
                leave,
            }),
    ]
}

/// The engine settings of one case.
#[derive(Debug, Clone, Copy)]
struct Settings {
    public: bool,
    standard: bool,
    max_sessions: u32,
}

fn settings() -> impl Strategy<Value = Settings> {
    (
        any::<bool>(),
        any::<bool>(),
        prop_oneof![Just(2_u32), Just(8)],
    )
        .prop_map(|(public, standard, max_sessions)| Settings {
            public,
            standard,
            max_sessions,
        })
}

fn engine(settings: Settings) -> Engine {
    let mut config = EngineConfig::default();
    config.limits.max_active_sessions = settings.max_sessions;
    config.protocols.rqp_allowlist = vec![RQP_ORIGIN.to_owned()];
    config.protocols.legacy_origins = vec![LEGACY_ORIGIN.to_owned()];
    if settings.public {
        config.protocols.public_enabled = true;
        config.protocols.public_origins = vec![RQP_ORIGIN.to_owned()];
    }
    if settings.standard {
        config.protocols.legacy.presentation = Presentation::Standard;
    }
    Engine::new(config).unwrap()
}

/// What the run knows of one handle.
#[derive(Debug)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "independent facts that the checks read one by one"
)]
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
    /// The epoch of the request partition of the opening lookup answer.
    opening: Option<Epoch>,
    /// The number of reloads of a legacy session (one request each).
    reloads: usize,
    /// A cache read of the session failed (H-179): only removal or disable can pass.
    write_off: bool,
}

/// Why a list of actions came.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Cause {
    Cancel,
    Other,
}

/// Every call of a run: the handle and its actions.
type Trace = Vec<(SessionHandle, Vec<Action>)>;

struct Run {
    engine: Engine,
    store: FakeStore,
    mono: u64,
    tracks: Vec<Track>,
    trace: Trace,
    /// Every request id that the engine gave, in any session.
    request_ids: Vec<RequestId>,
}

impl Run {
    fn new(settings: Settings) -> Self {
        let mut store = FakeStore::new();
        store.recover(UnixTime(WALL)).unwrap();
        Self {
            engine: engine(settings),
            store,
            mono: 0,
            tracks: Vec::new(),
            trace: Vec::new(),
            request_ids: Vec::new(),
        }
    }

    const fn now(&self) -> Now {
        Now {
            mono: Instant(self.mono),
            wall: UnixTime(WALL + self.mono / 1000),
        }
    }

    fn open(&mut self, target: u8, other: bool, nonce: bool, network: bool) -> TestCaseResult {
        let (url, proto) = match target {
            0 | 1 => (RQP_URL, Proto::Rqp),
            2 => (LEGACY_URL, Proto::Legacy),
            3 => (NONE_URL, Proto::None),
            _ => (BAD_URL, Proto::None),
        };
        let partition = if other { Q } else { P };
        let mut request = OpenRequest::new(url.to_owned(), partition, Secret::new([3; 32]));
        request.network_valid = network;
        if nonce {
            request.nonce = Some(menu().delta_nonce);
        }
        let (handle, actions) = self.engine.open(self.now(), request);
        prop_assert_ne!(handle.id(), 0);
        prop_assert_eq!(handle.generation(), 0);
        prop_assert!(
            self.tracks.iter().all(|t| t.handle != handle),
            "a new handle"
        );
        self.tracks.push(Track {
            handle,
            proto,
            url: url.to_owned(),
            partition,
            closed: false,
            delivered: false,
            sends: Vec::new(),
            lookups: VecDeque::new(),
            cookie: false,
            opening: None,
            reloads: 0,
            write_off: false,
        });
        let index = self.tracks.len() - 1;
        if proto == Proto::None {
            let only_load = matches!(actions.as_slice(), [Action::LoadNormally(LoadUrl { url: u, .. })] if u == url);
            prop_assert!(only_load, "no session: {:?}", actions);
            // No session: the handle is closed for every later event.
            self.tracks[index].closed = true;
            self.trace.push((handle, actions));
            return Ok(());
        }
        self.record(index, actions, Cause::Other)
    }

    /// Checks and executes the actions of the track `index`.
    fn record(&mut self, index: usize, actions: Vec<Action>, cause: Cause) -> TestCaseResult {
        check(&mut self.tracks[index], &actions, cause)?;
        for action in &actions {
            if let Action::SendHttpRequest(spec) = action {
                prop_assert!(
                    !self.request_ids.contains(&spec.request),
                    "a request id of the engine used twice: {:?}",
                    spec.request
                );
                self.request_ids.push(spec.request);
            }
            if let Action::CommitCache(txn) = action {
                self.store
                    .apply(txn.clone().into_transaction())
                    .map_err(|e| TestCaseError::fail(format!("store: {e:?}")))?;
            }
        }
        self.trace.push((self.tracks[index].handle, actions));
        Ok(())
    }

    fn event(&mut self, index: usize, event: Event) -> TestCaseResult {
        let cause = if matches!(event, Event::NavigationCancelled) {
            Cause::Cancel
        } else {
            Cause::Other
        };
        let stop = matches!(event, Event::PartitionChanged);
        let handle = self.tracks[index].handle;
        let actions = self.engine.handle(self.now(), handle, event);
        if stop {
            prop_assert!(
                !actions.iter().any(|a| matches!(a, Action::CommitCache(_))),
                "a write at the partition event of a handle: {:?}",
                actions
            );
        }
        self.record(index, actions, cause)
    }

    fn cancel(&mut self, index: usize) -> TestCaseResult {
        let handle = self.tracks[index].handle;
        let was_open = !self.tracks[index].closed;
        let actions = self.engine.cancel(self.now(), handle);
        if was_open {
            prop_assert_eq!(
                actions.last(),
                Some(&Action::SessionClosed),
                "cancel ends an open session"
            );
        }
        self.record(index, actions, Cause::Cancel)?;
        let again = self.engine.cancel(self.now(), handle);
        prop_assert_eq!(again, Vec::new(), "cancel is idempotent");
        Ok(())
    }

    /// The answer to the oldest lookup of the track, from the store; with
    /// no lookup due, an answer with nothing found. Shift 6: the read
    /// failed (`CacheFailed`).
    fn answer(&mut self, index: usize, shift: u8) -> TestCaseResult {
        let wall = self.now().wall;
        let lookup = self.tracks[index].lookups.pop_front();
        if shift == 6 {
            return self.failed(index, lookup.is_some());
        }
        let mut answer = match lookup {
            Some(spec) => {
                let key = spec.request;
                let mut answer = LookupResult::new(
                    self.store
                        .read(key.partition, &key.key, wall)
                        .unwrap()
                        .map(Snapshot::new),
                    self.store.partition_epoch(key.partition).unwrap(),
                    self.store.site_epoch().unwrap(),
                );
                answer.disabled = self
                    .store
                    .key_disabled(key.partition, &key.key, wall)
                    .unwrap();
                if let Some(public) = spec.public {
                    answer.public = self
                        .store
                        .read(public.partition, &public.key, wall)
                        .unwrap()
                        .map(Snapshot::new);
                    answer.public_epoch = self.store.partition_epoch(public.partition).unwrap();
                }
                answer
            }
            None => LookupResult::new(None, Epoch(0), Epoch(0)),
        };
        match shift {
            1 => answer.request_epoch = Epoch(answer.request_epoch.0 + 1),
            2 => answer.site_epoch = Epoch(answer.site_epoch.0 + 1),
            3 => answer.public_epoch = Epoch(answer.public_epoch.0 + 1),
            _ => {}
        }
        let track = &mut self.tracks[index];
        if !track.closed && track.opening.is_none() {
            track.opening = Some(answer.request_epoch);
        }
        self.event(index, Event::CacheResult(answer))
    }

    /// `CacheFailed` for the track `index`; `due`: a lookup of the track
    /// had no answer yet.
    fn failed(&mut self, index: usize, due: bool) -> TestCaseResult {
        let track = &self.tracks[index];
        let (open, proto) = (!track.closed, track.proto);
        let handle = track.handle;
        let actions = self.engine.handle(self.now(), handle, Event::CacheFailed);
        if open && proto == Proto::Rqp && !actions.is_empty() {
            // DL-266: the request at once, as a miss.
            let miss = matches!(
                actions.as_slice(),
                [Action::SendHttpRequest(spec), Action::ScheduleTimer(_)] if !spec.fallback
            );
            prop_assert!(miss, "an RQP failed lookup: {:?}", actions);
            // RQP has no lookup epochs. A removal uses the zero epoch.
            self.tracks[index].opening = Some(Epoch(0));
            self.tracks[index].write_off = true;
        }
        if open && proto == Proto::Legacy {
            if actions.last() == Some(&Action::SessionClosed) {
                // DL-267, DL-268: the opening does not open.
                let (body, _) = actions.split_at(actions.len() - 1);
                let loads = body
                    .iter()
                    .filter(|a| matches!(a, Action::LoadNormally(_)))
                    .count();
                let nulls = body
                    .iter()
                    .filter(|a| matches!(a, Action::Intercept(InterceptAnswer::Null(_))))
                    .count();
                prop_assert_eq!(loads + nulls, body.len(), "only answers: {:?}", actions);
                prop_assert!(loads <= 1, "one normal load: {:?}", actions);
                prop_assert!(loads == 0 || nulls == 0, "a load and nulls: {:?}", actions);
            } else {
                // DL-267: a failed refresh read is a miss with no data write.
                let bad = actions.iter().any(|a| {
                    matches!(
                        a,
                        Action::SendHttpRequest(_) | Action::CommitCache(_) | Action::SessionClosed
                    )
                });
                prop_assert!(!bad, "a legacy failed refresh read: {:?}", actions);
                if due {
                    self.tracks[index].write_off = true;
                }
            }
        }
        self.record(index, actions, Cause::Other)
    }

    /// The request id `req` of the track: the last sent one (0, 1), the
    /// first (2), or one that was never sent (3, or no request yet).
    fn request(&self, index: usize, req: u8) -> RequestId {
        let sends = &self.tracks[index].sends;
        match (req, sends.first(), sends.last()) {
            (0 | 1, _, Some(last)) => *last,
            (2, Some(first), _) => *first,
            _ => RequestId::new(7),
        }
    }

    fn head(
        &mut self,
        index: usize,
        id: RequestId,
        kind: u8,
        credentials: u8,
        redirected: bool,
    ) -> TestCaseResult {
        let canned = canned(self.tracks[index].proto, kind);
        let url = self.tracks[index].url.clone();
        let mut head = ResponseMeta::new(id, canned.status, canned.fields.clone(), url);
        head.redirected = redirected;
        head.fields_visible = true;
        head.credentials = match credentials {
            0 => Credentials::Absent,
            1 => Credentials::Present,
            _ => Credentials::Unknown,
        };
        self.event(index, Event::HttpResponseHead(head))
    }

    fn step(&mut self, op: &Op) -> TestCaseResult {
        self.mono += 1;
        if let Op::Open {
            target,
            other,
            nonce,
            network,
        } = op
        {
            return self.open(*target, *other, *nonce, *network);
        }
        if let Op::PartitionChanged { other } = op {
            return self.partition_changed(if *other { Q } else { P });
        }
        if let Op::Pressure = op {
            return self.pressure();
        }
        if self.tracks.is_empty() {
            return Ok(());
        }
        let pick = |h: usize| h % self.tracks.len();
        match *op {
            Op::Answer { h, shift } => self.answer(pick(h), shift),
            Op::Cookie { h, some } => {
                let index = pick(h);
                self.tracks[index].cookie = false;
                let value = some.then(|| Secret::new("sid=1".to_owned()));
                self.event(index, Event::Cookie(value))
            }
            Op::Head {
                h,
                req,
                kind,
                credentials,
                redirected,
            } => {
                let index = pick(h);
                let id = self.request(index, req);
                self.head(index, id, kind, credentials, redirected)
            }
            Op::Chunk { h, req, kind, part } => {
                let index = pick(h);
                let id = self.request(index, req);
                let body = &canned(self.tracks[index].proto, kind).body;
                let bytes = part_of(body, part).to_vec();
                self.event(index, Event::HttpBodyChunk(BodyChunk::new(id, bytes)))
            }
            Op::End { h, req } => {
                let index = pick(h);
                let id = self.request(index, req);
                self.event(index, Event::HttpCompleted(id))
            }
            Op::Respond {
                h,
                req,
                kind,
                credentials,
                pieces,
            } => {
                let index = pick(h);
                let id = self.request(index, req);
                self.head(index, id, kind, credentials, false)?;
                let body = &canned(self.tracks[index].proto, kind).body;
                for piece in split(body, usize::from(pieces)) {
                    self.event(index, Event::HttpBodyChunk(BodyChunk::new(id, piece)))?;
                }
                self.event(index, Event::HttpCompleted(id))
            }
            Op::Fail { h, req, kind } => {
                let index = pick(h);
                let id = self.request(index, req);
                let kind = match kind {
                    0 => HttpFailureKind::Refused,
                    1 => HttpFailureKind::Connection,
                    2 => HttpFailureKind::Tls,
                    _ => HttpFailureKind::Read,
                };
                self.event(index, Event::HttpFailed(HttpFailure::new(id, kind)))
            }
            Op::Tick { h, advance } => {
                self.mono +=
                    [0, 0, 1_000, 1_000, 15_000, 30_000, PAST_EVERY_DEADLINE][usize::from(advance)];
                let at = Instant(self.mono);
                self.event(pick(h), Event::Tick(at))
            }
            Op::View { h, which } => {
                let event = match which {
                    0 | 1 => Event::WebViewReady,
                    2 => Event::BridgeReady,
                    3 => Event::PageRendered,
                    4 => Event::PageMessageRequest,
                    5 => Event::MemoryPressure(PressureLevel::Critical),
                    _ => Event::Intercept(InterceptId(u64::from(which))),
                };
                self.event(pick(h), event)
            }
            Op::Cancel { h, how } => {
                let index = pick(h);
                match how {
                    0 => self.cancel(index),
                    1 => self.event(index, Event::NavigationCancelled),
                    _ => self.event(index, Event::PartitionChanged),
                }
            }
            Op::Flow {
                legacy,
                other,
                nonce,
                kind,
                pieces,
                ready,
                leave,
            } => self.flow(legacy, other, nonce, kind, pieces, ready, leave),
            Op::Reload { h, nonce, network } => self.reload(pick(h), nonce, network),
            Op::Open { .. } | Op::PartitionChanged { .. } | Op::Pressure => Ok(()),
        }
    }

    /// `reload` of the track `index` (FSM-01, H-177): the same id and a
    /// later generation for an open session; the old handle then gives no
    /// action. A closed handle gives itself back with no action.
    fn reload(&mut self, index: usize, nonce: bool, network: bool) -> TestCaseResult {
        let old = self.tracks[index].handle;
        let nonce = nonce.then(|| menu().delta_nonce);
        let (handle, actions) = self.engine.reload(self.now(), old, nonce, network);
        if self.tracks[index].closed {
            prop_assert_eq!(handle, old, "a closed handle gives itself back");
            prop_assert_eq!(actions, Vec::new(), "a closed handle: no action");
            return Ok(());
        }
        prop_assert_eq!(handle.id(), old.id(), "reload keeps the id");
        prop_assert!(
            handle.generation() > old.generation(),
            "reload never gives back an old generation: {:?} -> {:?}",
            old,
            handle
        );
        let track = &mut self.tracks[index];
        track.handle = handle;
        match track.proto {
            Proto::Rqp => {
                // A new navigation: its own requests, lookups and page.
                track.sends.clear();
                track.lookups.clear();
                track.delivered = false;
                track.opening = None;
                track.write_off = false;
            }
            Proto::Legacy => track.reloads += 1,
            Proto::None => prop_assert!(false, "an open track has a protocol"),
        }
        self.record(index, actions, Cause::Other)?;
        // The handle before the reload reaches nothing.
        let now = self.now();
        prop_assert_eq!(
            self.engine.handle(now, old, Event::Tick(Instant(u64::MAX))),
            Vec::new()
        );
        prop_assert_eq!(self.engine.handle(now, old, Event::CacheFailed), Vec::new());
        prop_assert_eq!(self.engine.reload(now, old, None, true), (old, Vec::new()));
        prop_assert_eq!(self.engine.cancel(now, old), Vec::new());
        Ok(())
    }

    /// `on_memory_pressure` (DL-238 L-3): `Moderate` stops nothing;
    /// `Critical` stops sessions in handle order, each with the code
    /// `MEMORY_BUDGET_EXCEEDED` and no write.
    fn pressure(&mut self) -> TestCaseResult {
        let moderate = self
            .engine
            .on_memory_pressure(self.now(), PressureLevel::Moderate);
        prop_assert_eq!(moderate, Vec::new(), "Moderate stops nothing");
        let groups = self
            .engine
            .on_memory_pressure(self.now(), PressureLevel::Critical);
        let mut previous = 0;
        for (handle, actions) in groups {
            prop_assert!(handle.id() > previous, "groups in handle order");
            previous = handle.id();
            let index = self
                .tracks
                .iter()
                .position(|t| t.handle == handle)
                .ok_or_else(|| TestCaseError::fail("a group of an unknown handle"))?;
            prop_assert!(!self.tracks[index].closed, "a group of a closed session");
            prop_assert!(
                !actions.iter().any(|a| matches!(a, Action::CommitCache(_))),
                "a write at memory pressure: {:?}",
                actions
            );
            let named = actions.iter().any(|a| {
                matches!(a, Action::Result(r) if r.error == Some(ErrorCode::MemoryBudgetExceeded))
            });
            prop_assert!(
                named,
                "the result names MEMORY_BUDGET_EXCEEDED: {:?}",
                actions
            );
            self.record(index, actions, Cause::Other)?;
            prop_assert!(self.tracks[index].closed, "the session stops");
        }
        Ok(())
    }

    /// The steps of [`Op::Flow`].
    #[allow(clippy::too_many_arguments, clippy::fn_params_excessive_bools)]
    fn flow(
        &mut self,
        legacy: bool,
        other: bool,
        nonce: bool,
        kind: u8,
        pieces: u8,
        ready: u8,
        leave: bool,
    ) -> TestCaseResult {
        self.open(if legacy { 2 } else { 0 }, other, nonce, true)?;
        let index = self.tracks.len() - 1;
        while !self.tracks[index].lookups.is_empty() {
            self.mono += 1;
            self.answer(index, 0)?;
        }
        if self.tracks[index].cookie {
            self.tracks[index].cookie = false;
            self.event(index, Event::Cookie(None))?;
        }
        let ready = usize::from(ready);
        let id = self.request(index, 0);
        let body = &canned(self.tracks[index].proto, kind).body;
        let parts = split(body, usize::from(pieces));
        let mut position = 0;
        let mut step = |run: &mut Self, event: Event| -> TestCaseResult {
            if position == ready && legacy {
                run.event(index, Event::WebViewReady)?;
            }
            position += 1;
            run.mono += 1;
            run.event(index, event)
        };
        // The head, then the chunks, then the end.
        let head = canned(self.tracks[index].proto, kind);
        let mut meta = ResponseMeta::new(
            id,
            head.status,
            head.fields.clone(),
            self.tracks[index].url.clone(),
        );
        meta.fields_visible = true;
        meta.credentials = Credentials::Absent;
        step(self, Event::HttpResponseHead(meta))?;
        for part in parts {
            step(self, Event::HttpBodyChunk(BodyChunk::new(id, part)))?;
        }
        step(self, Event::HttpCompleted(id))?;
        if legacy && ready >= position {
            self.event(index, Event::WebViewReady)?;
        }
        if leave {
            self.cancel(index)?;
        }
        Ok(())
    }

    fn partition_changed(&mut self, partition: PartitionId) -> TestCaseResult {
        let groups = self.engine.on_partition_changed(self.now(), partition);
        let Some(((engine_handle, revoke), rest)) = groups.split_first() else {
            return Err(TestCaseError::fail("no revoke"));
        };
        prop_assert_eq!(engine_handle.id(), 0);
        let [Action::CommitCache(txn)] = revoke.as_slice() else {
            return Err(TestCaseError::fail(format!("{revoke:?}")));
        };
        prop_assert_eq!(
            &txn.transaction().op,
            &TxnOp::RevokePartition {
                partition: Partition::Scoped(partition)
            }
        );
        prop_assert_eq!(txn.transaction().pre.writer, Writer::Maintenance);
        self.store
            .apply(txn.clone().into_transaction())
            .map_err(|e| TestCaseError::fail(format!("store: {e:?}")))?;
        self.trace.push((*engine_handle, revoke.clone()));
        let mut previous = 0;
        for (handle, actions) in rest {
            prop_assert!(handle.id() > previous, "groups in handle order");
            previous = handle.id();
            let index = self
                .tracks
                .iter()
                .position(|t| t.handle == *handle)
                .ok_or_else(|| TestCaseError::fail("a group of an unknown handle"))?;
            prop_assert_eq!(self.tracks[index].partition, partition);
            prop_assert!(!self.tracks[index].closed, "a group of a closed session");
            self.record(index, actions.clone(), Cause::Other)?;
            prop_assert!(
                self.tracks[index].closed,
                "the session of the partition stops"
            );
        }
        Ok(())
    }

    /// Answers every due lookup and cookie read, gives a `Tick` after
    /// every deadline and `WebViewReady`, until no session waits for the
    /// adapter. Then every RQP session is closed and every legacy session
    /// has delivered.
    fn drain(&mut self) -> TestCaseResult {
        for _ in 0..DRAIN_ROUNDS {
            for index in 0..self.tracks.len() {
                if self.tracks[index].closed {
                    continue;
                }
                self.mono += 1;
                while !self.tracks[index].lookups.is_empty() {
                    self.answer(index, 0)?;
                }
                if self.tracks[index].cookie {
                    self.tracks[index].cookie = false;
                    self.event(index, Event::Cookie(None))?;
                }
            }
            self.mono += PAST_EVERY_DEADLINE;
            for index in 0..self.tracks.len() {
                if self.tracks[index].closed {
                    continue;
                }
                let at = Instant(self.mono);
                self.event(index, Event::Tick(at))?;
                if self.tracks[index].proto == Proto::Legacy {
                    self.event(index, Event::WebViewReady)?;
                }
            }
        }
        for track in &self.tracks {
            match track.proto {
                Proto::Rqp => prop_assert!(track.closed, "an RQP session ends: {track:?}"),
                Proto::Legacy => {
                    // A closed session was checked at its close (FSM-06,
                    // or a cancel).
                    prop_assert!(
                        track.closed || track.delivered,
                        "a legacy session delivers: {track:?}"
                    );
                }
                Proto::None => {}
            }
        }
        Ok(())
    }
}

/// The part `part` of 3 of `body`.
fn part_of(body: &[u8], part: u8) -> &[u8] {
    let third = body.len().div_ceil(3);
    let start = (usize::from(part) * third).min(body.len());
    let end = (start + third).min(body.len());
    &body[start..end]
}

/// `body` in `pieces` parts of about the same size (none when empty).
fn split(body: &[u8], pieces: usize) -> Vec<Vec<u8>> {
    if body.is_empty() {
        return Vec::new();
    }
    let size = body.len().div_ceil(pieces.max(1));
    body.chunks(size).map(<[u8]>::to_vec).collect()
}

/// The action gives the web view its page.
const fn delivers(action: &Action) -> bool {
    matches!(
        action,
        Action::LoadNormally(_)
            | Action::LoadDocument(_)
            | Action::ShowCachedDocument(_)
            | Action::Intercept(InterceptAnswer::Null(_) | InterceptAnswer::Head { .. })
    )
}

/// The properties of one list of actions of the track.
fn check(track: &mut Track, actions: &[Action], cause: Cause) -> TestCaseResult {
    if track.closed {
        prop_assert!(
            actions.is_empty(),
            "an action after SessionClosed: {track:?} {actions:?}"
        );
        return Ok(());
    }
    prop_assert!(
        track.proto != Proto::None || actions.is_empty(),
        "no session: {actions:?}"
    );
    for (i, action) in actions.iter().enumerate() {
        let text = format!("{action:?}");
        for marker in MARKERS {
            prop_assert!(!text.contains(marker), "Debug holds {marker}: {text}");
        }
        if delivers(action) {
            // DL-234 (a): an RQP navigation gives the web view one page,
            // a document or a normal load (a legacy session can load the
            // URL after a cached page, CL-18, CL-30).
            prop_assert!(
                !(track.delivered && track.proto == Proto::Rqp),
                "a second RQP delivery: {:?}",
                actions
            );
            track.delivered = true;
        }
        match action {
            Action::SessionClosed => {
                prop_assert_eq!(i + 1, actions.len(), "SessionClosed is the last action");
                if cause == Cause::Other {
                    prop_assert!(track.delivered, "FSM-06: {track:?} {actions:?}");
                }
                track.closed = true;
            }
            Action::LoadNormally(load) => {
                prop_assert_eq!(&load.url, &track.url);
                prop_assert!(
                    cause != Cause::Cancel,
                    "a normal load at cancel: {actions:?}"
                );
            }
            Action::SendHttpRequest(spec) => {
                prop_assert!(!track.sends.contains(&spec.request), "a new request id");
                track.sends.push(spec.request);
                match track.proto {
                    Proto::Rqp => {
                        prop_assert!(track.sends.len() <= 2, "a third RQP request");
                        prop_assert_eq!(spec.fallback, track.sends.len() == 2);
                    }
                    Proto::Legacy => {
                        prop_assert!(
                            track.sends.len() <= 1 + track.reloads,
                            "a second legacy request in a generation"
                        );
                        prop_assert!(!spec.fallback);
                    }
                    Proto::None => prop_assert!(false, "a request with no session"),
                }
            }
            Action::CommitCache(txn) => {
                prop_assert!(
                    !track.write_off
                        || matches!(
                            txn.transaction().op,
                            TxnOp::Remove { .. } | TxnOp::DisableKey { .. }
                        ),
                    "a data write after CacheFailed: {actions:?}"
                );
                let opening = track
                    .opening
                    .ok_or_else(|| TestCaseError::fail("a write before the lookup answer"))?;
                prop_assert_eq!(
                    txn.transaction().pre.writer,
                    Writer::request(track.partition, opening)
                );
            }
            Action::CacheLookup(spec) => {
                prop_assert_eq!(spec.request.partition, Partition::Scoped(track.partition));
                track.lookups.push_back(*spec);
            }
            Action::ReadCookie => {
                prop_assert_eq!(track.proto, Proto::Legacy);
                track.cookie = true;
            }
            _ => {}
        }
    }
    Ok(())
}

fn run(settings: Settings, ops: &[Op]) -> Result<Trace, TestCaseError> {
    let mut run = Run::new(settings);
    for op in ops {
        run.step(op)?;
    }
    run.drain()?;
    // A closed handle gives no action for an event of any kind, for its
    // sent request ids too (core API section 2, rules 4 and 5).
    for index in 0..run.tracks.len() {
        if !run.tracks[index].closed {
            continue;
        }
        let handle = run.tracks[index].handle;
        let request = run.request(index, 0);
        for event in every_event(request) {
            let what = format!("{event:?}");
            let actions = run.engine.handle(run.now(), handle, event);
            prop_assert_eq!(actions, Vec::new(), "a closed handle: {}", what);
        }
        prop_assert_eq!(run.engine.cancel(run.now(), handle), Vec::new());
    }
    Ok(run.trace)
}

/// One event of every kind, with the request id `request`.
fn every_event(request: RequestId) -> Vec<Event> {
    let menu = menu();
    let full = &menu.rqp[0];
    let mut head = ResponseMeta::new(
        request,
        full.status,
        full.fields.clone(),
        RQP_URL.to_owned(),
    );
    head.fields_visible = true;
    vec![
        Event::WebViewReady,
        Event::CacheResult(LookupResult::new(None, Epoch(0), Epoch(0))),
        Event::CacheFailed,
        Event::HttpResponseHead(head),
        Event::HttpBodyChunk(BodyChunk::new(request, full.body.clone())),
        Event::HttpCompleted(request),
        Event::HttpFailed(HttpFailure::new(request, HttpFailureKind::Tls)),
        Event::BridgeReady,
        Event::PageRendered,
        Event::MemoryPressure(PressureLevel::Critical),
        Event::Tick(Instant(u64::MAX)),
        Event::Cookie(None),
        Event::Intercept(InterceptId(1)),
        Event::PageMessageRequest,
        Event::NavigationCancelled,
        Event::PartitionChanged,
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(192))]

    #[test]
    fn core_prop_any_event_sequence_keeps_the_facade_rules(
        settings in settings(),
        ops in prop::collection::vec(op(), 0..48),
    ) {
        let first = run(settings, &ops)?;
        let second = run(settings, &ops)?;
        prop_assert_eq!(first, second, "the same events give the same actions");
    }
}

/// A pinned case: `CacheFailed` for an RQP session that waits for its
/// lookup, for one in the network state and for a reload (DL-266); then a
/// response that would write.
#[test]
fn core_prop_checks_see_failed_lookups() {
    let settings = Settings {
        public: false,
        standard: false,
        max_sessions: 8,
    };
    let open = Op::Open {
        target: 0,
        other: false,
        nonce: true,
        network: true,
    };
    let respond = Op::Respond {
        h: 0,
        req: 0,
        kind: 0,
        credentials: 0,
        pieces: 2,
    };
    let ops = [
        open.clone(),
        Op::Answer { h: 0, shift: 6 },
        Op::Answer { h: 0, shift: 6 },
        respond.clone(),
        Op::Reload {
            h: 0,
            nonce: false,
            network: true,
        },
        Op::Answer { h: 0, shift: 6 },
        Op::Answer { h: 0, shift: 0 },
        respond,
        open,
        Op::Answer { h: 1, shift: 0 },
        Op::Answer { h: 1, shift: 6 },
    ];
    let first = run(settings, &ops).unwrap();
    assert_eq!(first, run(settings, &ops).unwrap());
    assert!(
        first
            .iter()
            .flat_map(|(_, actions)| actions)
            .any(|a| matches!(a, Action::LoadDocument(_))),
        "the page after the failed read is shown: {first:?}"
    );
}

/// A pinned case: a legacy opening whose lookup fails, with a waiting
/// intercept and without (DL-267, DL-268), and a legacy refresh whose
/// lookup fails, in both presentations.
#[test]
fn core_prop_checks_see_a_failed_legacy_opening_lookup() {
    for standard in [false, true] {
        let settings = Settings {
            public: false,
            standard,
            max_sessions: 8,
        };
        let open = Op::Open {
            target: 2,
            other: false,
            nonce: false,
            network: true,
        };
        let ops = [
            open.clone(),
            Op::View { h: 0, which: 6 },
            Op::Answer { h: 0, shift: 6 },
            open,
            Op::Answer { h: 1, shift: 6 },
            Op::Flow {
                legacy: true,
                other: false,
                nonce: false,
                kind: 0,
                pieces: 1,
                ready: 0,
                leave: false,
            },
            Op::Reload {
                h: 2,
                nonce: false,
                network: true,
            },
            Op::Answer { h: 2, shift: 6 },
            Op::Cookie { h: 2, some: false },
            Op::Respond {
                h: 2,
                req: 0,
                kind: 5, // CL-19: cache-offline http
                credentials: 0,
                pieces: 1,
            },
        ];
        let trace = run(settings, &ops).unwrap();
        assert!(trace.iter().flat_map(|(_, actions)| actions).any(|action| matches!(action, Action::CommitCache(txn) if matches!(txn.transaction().op, TxnOp::DisableKey { .. }))), "{trace:?}");
        let closes = trace
            .iter()
            .filter(|(handle, actions)| {
                handle.generation() == 0 && actions.last() == Some(&Action::SessionClosed)
            })
            .count();
        assert!(closes >= 2, "both failed openings close: {trace:?}");
    }
}
