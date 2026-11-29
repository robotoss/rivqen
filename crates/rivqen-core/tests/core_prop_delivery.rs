// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! The delivered document is the network bytes (core API section 5;
//! WP-08 S4, T-04): for any split of the body into chunks (empty chunks
//! too) and any position of the web view events among the response
//! events, through the facade, over both protocols.
//!
//! The adapter executes the actions with the fake store and the fake
//! transport of the test kit: `CacheLookup` reads the store, `ReadCookie`
//! gets no cookie, `SendHttpRequest` takes the next scripted response,
//! `CommitCache` writes the store. Each case runs two navigations of the
//! same URL: a first visit, then a revalidation that the server answers
//! with a `304`.
//!
//! - RQP (H-66, DL-234 (a)): the first visit gives one `LoadDocument`
//!   with the response body; the `304` gives one `LoadDocument` with the
//!   stored page, which is the body of the first visit.
//! - Legacy (CL-20): the page reaches the web view once, as a
//!   `LoadDocument` or as the complete answer to the intercept of its
//!   normal load (`Head`, the chunks, `End` with `complete`), and its
//!   bytes are the network bytes; after the `304` they are the bytes of
//!   the first visit (the cached page). A page whose bytes are not
//!   UTF-8-safe at a chunk split (a multi-byte character cut in two)
//!   still arrives whole (DL-229 (b)).
//!
//! Without the feature `legacy` only the RQP property runs; the intercept
//! parts of the adapter are then unused.

#![cfg_attr(
    not(feature = "legacy"),
    allow(dead_code, unused_mut, unused_variables)
)]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::too_many_lines
)]

use proptest::prelude::*;
use proptest::test_runner::TestCaseResult;
use rivqen_cache::driver::StorageDriver;
use rivqen_cache::partition::Credentials;
#[cfg(feature = "legacy")]
use rivqen_core::action::InterceptAnswer;
use rivqen_core::action::{Action, CacheKey, Outcome};
use rivqen_core::config::{Engine, EngineConfig};
#[cfg(feature = "legacy")]
use rivqen_core::event::InterceptId;
use rivqen_core::event::{BodyChunk, Event, LookupResult, PressureLevel, ResponseMeta, Snapshot};
#[cfg(feature = "legacy")]
use rivqen_core::session::Presentation;
use rivqen_core::session::{Now, OpenRequest, SessionHandle};
use rivqen_model::http::FieldLine;
use rivqen_model::ids::PartitionId;
use rivqen_model::safe::Secret;
use rivqen_model::time::{Instant, UnixTime};
#[cfg(feature = "legacy")]
use rivqen_testkit::exchange;
use rivqen_testkit::rqp_client;
use rivqen_testkit::store::FakeStore;
use rivqen_testkit::transport::FakeTransport;

const RQP_ORIGIN: &str = "https://shop.example.com";
const RQP_URL: &str = "https://shop.example.com/catalog";
#[cfg(feature = "legacy")]
const LEGACY_ORIGIN: &str = "https://legacy.example.com";
#[cfg(feature = "legacy")]
const LEGACY_URL: &str = "https://legacy.example.com/catalog";
const P: PartitionId = PartitionId::from_bytes([7; 32]);
const WALL: u64 = 1_800_000_000;
/// The RQP full document of `page-a`; its `etag` is the page revision.
const RQP_FULL: &str = "FX-RQ-C05-TYPE-UPPERCASE";
/// The intercept id of the normal load of the web view.
#[cfg(feature = "legacy")]
const INTERCEPT: InterceptId = InterceptId(1);

/// A scripted response.
#[derive(Debug, Clone)]
struct Canned {
    status: u16,
    fields: Vec<FieldLine>,
    body: Vec<u8>,
}

/// The first visit and the `304` of the RQP case.
fn rqp_script() -> [Canned; 2] {
    let fixture = rqp_client::client_fixture(RQP_FULL).unwrap();
    let response = fixture.client_response().unwrap();
    let etag = response
        .headers
        .iter()
        .find(|f| f.is("etag"))
        .map(|f| f.value.clone())
        .unwrap();
    [
        Canned {
            status: response.status,
            fields: response.headers,
            body: fixture.response_body.clone().unwrap(),
        },
        Canned {
            status: 304,
            fields: vec![FieldLine::new("etag", etag)],
            body: Vec::new(),
        },
    ]
}

/// The first visit and the `304` of the legacy case CS03. With `unicode`
/// the first body is the page `unicode.html` (multi-byte characters; its
/// etag does not match, so the session does not store it).
#[cfg(feature = "legacy")]
fn legacy_script(unicode: bool) -> [Canned; 2] {
    let root = rivqen_testkit::fixtures_root().join("legacy");
    let exchanges = exchange::load_dir(&root.join("FX-LEG-CL-CS03-Q"), &root.join("pages"))
        .unwrap()
        .exchanges;
    let canned = |i: usize| {
        let response = exchanges[i].response.clone().unwrap();
        Canned {
            status: response.status,
            fields: response.fields,
            body: response
                .body
                .map(|b| b.bytes().to_vec())
                .unwrap_or_default(),
        }
    };
    let mut first = canned(0);
    if unicode {
        first.body = std::fs::read(root.join("pages").join("unicode.html")).unwrap();
    }
    [first, canned(1)]
}

/// How the adapter gives one navigation.
#[derive(Debug, Clone)]
struct Shape {
    /// The body splits at these offsets (modulo its length plus one).
    cuts: Vec<usize>,
    /// Web view events before the response event of the position.
    side: Vec<(usize, u8)>,
    /// The position of `WebViewReady` (legacy).
    ready: usize,
    /// The position of the intercept of the normal load (legacy; given
    /// only after a `LoadNormally`, else at the end).
    intercept: usize,
}

fn shape() -> impl Strategy<Value = Shape> {
    (
        prop::collection::vec(0_usize..4096, 0..8),
        prop::collection::vec((0_usize..12, 0_u8..6), 0..8),
        0_usize..12,
        0_usize..12,
    )
        .prop_map(|(cuts, side, ready, intercept)| Shape {
            cuts,
            side,
            ready,
            intercept,
        })
}

/// What the web view got in one navigation.
#[derive(Debug, Default)]
struct Seen {
    documents: Vec<Vec<u8>>,
    /// The bytes of the intercept answer and its end (`complete`).
    stream: Vec<u8>,
    ends: Vec<bool>,
    heads: usize,
    nulls: usize,
    loads: usize,
    /// The intercepts of other requests after the delivery.
    others: usize,
    outcome: Option<Outcome>,
    closed: bool,
}

impl Seen {
    /// The web view has its page (a document or an intercept answer).
    const fn delivered(&self) -> bool {
        !self.documents.is_empty() || self.heads > 0
    }
}

struct Adapter {
    engine: Engine,
    store: FakeStore,
    transport: FakeTransport<Vec<FieldLine>, Canned>,
    mono: u64,
    /// The key of the last lookup.
    key: Option<CacheKey>,
}

impl Adapter {
    fn new(config: EngineConfig, script: [Canned; 2]) -> Self {
        let mut store = FakeStore::new();
        store.recover(UnixTime(WALL)).unwrap();
        Self {
            engine: Engine::new(config).unwrap(),
            store,
            transport: FakeTransport::new(script),
            mono: 0,
            key: None,
        }
    }

    fn now(&mut self) -> Now {
        self.mono += 1;
        Now {
            mono: Instant(self.mono),
            wall: UnixTime(WALL + self.mono / 1000),
        }
    }

    /// The actions of one call, as the web view and the store see them.
    /// Returns the scripted response of a `SendHttpRequest`, with its id.
    fn execute(
        &mut self,
        actions: Vec<Action>,
        seen: &mut Seen,
        pending: &mut Vec<Event>,
    ) -> Option<(rivqen_model::ids::RequestId, Canned)> {
        let mut sent = None;
        for action in actions {
            match action {
                Action::CacheLookup(spec) => {
                    let key = spec.request;
                    self.key = Some(key);
                    let wall = UnixTime(WALL + self.mono / 1000);
                    let answer = LookupResult::new(
                        self.store
                            .read(key.partition, &key.key, wall)
                            .unwrap()
                            .map(Snapshot::new),
                        self.store.partition_epoch(key.partition).unwrap(),
                        self.store.site_epoch().unwrap(),
                    );
                    pending.push(Event::CacheResult(answer));
                }
                #[cfg(feature = "legacy")]
                Action::ReadCookie => pending.push(Event::Cookie(None)),
                Action::SendHttpRequest(spec) => {
                    let response = self.transport.send(spec.fields).unwrap();
                    sent = Some((spec.request, response));
                }
                Action::CommitCache(txn) => {
                    self.store.apply(txn.into_transaction()).unwrap();
                }
                Action::LoadDocument(document) => {
                    seen.documents.push(document.body.as_slice().to_vec());
                }
                Action::LoadNormally(_) => seen.loads += 1,
                #[cfg(feature = "legacy")]
                Action::Intercept(InterceptAnswer::Head { .. }) => seen.heads += 1,
                #[cfg(feature = "legacy")]
                Action::Intercept(InterceptAnswer::Chunk { bytes, .. }) => {
                    seen.stream.extend_from_slice(bytes.as_slice());
                }
                #[cfg(feature = "legacy")]
                Action::Intercept(InterceptAnswer::End { complete, .. }) => {
                    seen.ends.push(complete);
                }
                #[cfg(feature = "legacy")]
                Action::Intercept(InterceptAnswer::Null(_)) => seen.nulls += 1,
                Action::Result(result) => seen.outcome = Some(result.outcome),
                Action::SessionClosed => seen.closed = true,
                _ => {}
            }
        }
        sent
    }

    fn call(
        &mut self,
        handle: SessionHandle,
        event: Event,
        seen: &mut Seen,
        pending: &mut Vec<Event>,
    ) -> Option<(rivqen_model::ids::RequestId, Canned)> {
        let now = self.now();
        let actions = self.engine.handle(now, handle, event);
        self.execute(actions, seen, pending)
    }

    /// One navigation of `url` in the shape `shape`.
    fn navigate(&mut self, url: &str, legacy: bool, shape: &Shape) -> Result<Seen, TestCaseError> {
        let mut seen = Seen::default();
        let mut pending = Vec::new();
        let now = self.now();
        let request = OpenRequest::new(url.to_owned(), P, Secret::new([3; 32]));
        let (handle, actions) = self.engine.open(now, request);
        let mut sent = self.execute(actions, &mut seen, &mut pending);
        // The answers of the adapter until the request goes out.
        for _ in 0..4 {
            if sent.is_some() {
                break;
            }
            let Some(event) = pending.pop() else {
                break;
            };
            sent = self.call(handle, event, &mut seen, &mut pending);
        }
        let (id, response) = sent.ok_or_else(|| TestCaseError::fail("no request"))?;
        // The response events: the head, the chunks, the end.
        // The native client sees every field; the request had no
        // credentials.
        let mut head =
            ResponseMeta::new(id, response.status, response.fields.clone(), url.to_owned());
        head.fields_visible = true;
        head.credentials = Credentials::Absent;
        let mut events = vec![Event::HttpResponseHead(head)];
        let mut cuts: Vec<usize> = shape
            .cuts
            .iter()
            .map(|c| c % (response.body.len() + 1))
            .collect();
        cuts.sort_unstable();
        let mut start = 0;
        for cut in cuts.into_iter().chain([response.body.len()]) {
            events.push(Event::HttpBodyChunk(BodyChunk::new(
                id,
                response.body[start..cut].to_vec(),
            )));
            start = cut;
        }
        events.push(Event::HttpCompleted(id));
        let mut ready = !legacy;
        let mut intercepted = false;
        let count = events.len();
        for (position, event) in events.into_iter().enumerate() {
            for (at, which) in &shape.side {
                if *at == position {
                    let side = side_event(*which, self.mono, seen.delivered());
                    if let Some(side) = side {
                        #[cfg(feature = "legacy")]
                        if matches!(side, Event::Intercept(_)) {
                            seen.others += 1;
                        }
                        self.call(handle, side, &mut seen, &mut pending);
                    }
                }
            }
            if !ready && position == shape.ready.min(count) {
                ready = true;
                self.call(handle, Event::WebViewReady, &mut seen, &mut pending);
            }
            #[cfg(feature = "legacy")]
            if legacy && !intercepted && position >= shape.intercept && seen.loads > 0 {
                intercepted = true;
                let event = Event::Intercept(INTERCEPT);
                self.call(handle, event, &mut seen, &mut pending);
            }
            let extra = self.call(handle, event, &mut seen, &mut pending);
            prop_assert!(extra.is_none(), "a second request");
        }
        if !ready {
            self.call(handle, Event::WebViewReady, &mut seen, &mut pending);
        }
        #[cfg(feature = "legacy")]
        if legacy && !intercepted && seen.loads > 0 {
            self.call(handle, Event::Intercept(INTERCEPT), &mut seen, &mut pending);
        }
        prop_assert!(pending.is_empty(), "an unanswered action: {:?}", pending);
        if legacy {
            // The user leaves the page: the legacy session ends.
            let now = self.now();
            let actions = self.engine.cancel(now, handle);
            self.execute(actions, &mut seen, &mut pending);
        }
        prop_assert!(seen.closed, "the session closed: {:?}", seen);
        Ok(seen)
    }
}

/// A web view event that the adapter can give at any time: none of them
/// changes the document. `PageRendered` and the intercept of another
/// request come only after the delivery (an intercept before
/// `WebViewReady` is a question of the report of T-04, not a property).
fn side_event(which: u8, mono: u64, delivered: bool) -> Option<Event> {
    match which {
        0 => Some(Event::BridgeReady),
        1 => delivered.then_some(Event::PageRendered),
        2 => Some(Event::MemoryPressure(PressureLevel::Critical)),
        // Before every deadline: a `Tick` gives nothing.
        3 => Some(Event::Tick(Instant(mono))),
        #[cfg(feature = "legacy")]
        4 => Some(Event::PageMessageRequest),
        #[cfg(feature = "legacy")]
        _ => delivered.then_some(Event::Intercept(InterceptId(9))),
        #[cfg(not(feature = "legacy"))]
        _ => Some(Event::BridgeReady),
    }
}

/// The web view got `want` once: as one document, or as the one complete
/// answer to its intercept.
fn assert_delivered_once(seen: &Seen, want: &[u8]) -> TestCaseResult {
    match (seen.documents.as_slice(), seen.heads) {
        ([document], 0) => {
            prop_assert_eq!(document.as_slice(), want, "the document bytes");
            prop_assert!(seen.ends.is_empty());
        }
        ([], 1) => {
            prop_assert_eq!(seen.loads, 1, "the normal load of the intercept");
            prop_assert_eq!(&seen.ends, &vec![true], "one complete stream");
            prop_assert_eq!(seen.stream.as_slice(), want, "the stream bytes");
        }
        _ => prop_assert!(false, "one delivery: {:?}", seen),
    }
    Ok(())
}

fn rqp_engine() -> EngineConfig {
    let mut config = EngineConfig::default();
    config.protocols.rqp_allowlist = vec![RQP_ORIGIN.to_owned()];
    config
}

#[cfg(feature = "legacy")]
fn legacy_engine(standard: bool) -> EngineConfig {
    let mut config = EngineConfig::default();
    config.protocols.legacy_origins = vec![LEGACY_ORIGIN.to_owned()];
    if standard {
        config.protocols.legacy.presentation = Presentation::Standard;
    }
    config
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(128))]

    #[test]
    fn core_prop_delivery_rqp_document_is_the_network_bytes(
        first in shape(),
        second in shape(),
    ) {
        let script = rqp_script();
        let network = script[0].body.clone();
        let mut adapter = Adapter::new(rqp_engine(), script);
        let seen = adapter.navigate(RQP_URL, false, &first)?;
        assert_delivered_once(&seen, &network)?;
        prop_assert_eq!(seen.loads, 0);
        prop_assert_eq!(seen.outcome, Some(Outcome::FirstLoad));
        // S is the stored page: the body without its manifest element
        // (session FSM section 6.3).
        let key = adapter.key.unwrap();
        let wall = UnixTime(WALL + adapter.mono / 1000);
        let stored = adapter.store.read(key.partition, &key.key, wall).unwrap().unwrap();
        let page = stored.body.page.as_slice().to_vec();
        let seen = adapter.navigate(RQP_URL, false, &second)?;
        assert_delivered_once(&seen, &page)?;
        prop_assert_eq!(seen.loads, 0);
        prop_assert_eq!(seen.outcome, Some(Outcome::CacheHitNotModified));
        prop_assert_eq!(adapter.transport.remaining(), 0);
    }

    #[cfg(feature = "legacy")]
    #[test]
    fn core_prop_delivery_legacy_page_is_the_network_bytes(
        standard in any::<bool>(),
        unicode in any::<bool>(),
        first in shape(),
        second in shape(),
    ) {
        let script = legacy_script(unicode);
        let network = script[0].body.clone();
        let mut adapter = Adapter::new(legacy_engine(standard), script);
        let seen = adapter.navigate(LEGACY_URL, true, &first)?;
        assert_delivered_once(&seen, &network)?;
        // CL-20 item 5: every other intercept gets no document.
        prop_assert_eq!(seen.nulls, seen.others);
        prop_assert_eq!(seen.outcome, Some(Outcome::FirstLoad));
        let seen = adapter.navigate(LEGACY_URL, true, &second)?;
        if unicode {
            // Not stored (its etag is not its digest): the `304` finds no
            // cached page, so the web view loads the URL with no answer.
            prop_assert!(seen.documents.is_empty() && seen.heads == 0, "{:?}", seen);
            prop_assert_eq!(seen.loads, 1);
        } else {
            assert_delivered_once(&seen, &network)?;
            prop_assert_eq!(seen.nulls, seen.others);
            prop_assert_eq!(seen.outcome, Some(Outcome::CacheHitNotModified));
        }
        prop_assert_eq!(adapter.transport.remaining(), 0);
    }
}
