// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! The facade with the legacy session (WP-08 S4, T-03; H-161, DL-234 (g);
//! legacy client section 9), with the fake store and the fake transport of
//! the test kit and the stored exchanges of the canonical client fixtures.
//!
//! The legacy configuration comes from `rivqen_testkit::legacy_client`
//! (feature `rivqen-testkit/legacy`, as `tools/fulltest.sh` runs the
//! workspace tests); the test sets the legacy settings of the case in
//! `ProtocolConfig::legacy` and builds the engine with `Engine::new`.
//!
//! The deadlines of lane L2 add `ScheduleTimer` actions; the tests compare
//! the actions without them.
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

use rivqen_cache::driver::StorageDriver;
use rivqen_cache::key::Partition;
use rivqen_cache::txn::{TxnOp, TxnOutcome};
use rivqen_core::action::{Action, InterceptAnswer, LoadUrl, NavigationResult, Outcome};
use rivqen_core::config::{Engine, EngineConfig};
use rivqen_core::event::{
    BodyChunk, Event, HttpFailure, HttpFailureKind, InterceptId, LookupResult, ResponseMeta,
    Snapshot,
};
use rivqen_core::session::{Now, OpenRequest, SessionHandle};
use rivqen_model::http::FieldLine;
use rivqen_model::ids::{PartitionId, RequestId};
use rivqen_model::safe::Secret;
use rivqen_model::time::{Instant, UnixTime};
use rivqen_testkit::exchange::Response;
use rivqen_testkit::legacy_client::{self, ClientFixture, PLATFORM_FIELD};
use rivqen_testkit::store::FakeStore;
use rivqen_testkit::transport::FakeTransport;

const PARTITION: PartitionId = PartitionId::from_bytes([7; 32]);
const OTHER: PartitionId = PartitionId::from_bytes([8; 32]);
const URL: &str = "https://shop.example.com/catalog";
const WALL: u64 = 1_800_000_000;
/// At most this many events per pump (the test loop is bounded).
const MAX_EVENTS: usize = 1024;

fn fixture(id: &str) -> ClientFixture {
    let fixture = legacy_client::load(id).unwrap();
    assert_eq!(fixture.case.url, URL);
    fixture
}

fn platform() -> FieldLine {
    FieldLine::new(PLATFORM_FIELD.0, PLATFORM_FIELD.1)
}

/// The actions without the timers of FSM-05.
fn without_timers(actions: &[Action]) -> Vec<Action> {
    actions
        .iter()
        .filter(|action| !matches!(action, Action::ScheduleTimer(_)))
        .cloned()
        .collect()
}

/// The actions as text, without the timers: a normal load with its URL,
/// every other action as its `Debug` form.
fn shape(actions: &[Action]) -> Vec<String> {
    without_timers(actions)
        .iter()
        .map(|action| match action {
            Action::LoadNormally(LoadUrl { url, .. }) => format!("LoadNormally({url})"),
            other => format!("{other:?}"),
        })
        .collect()
}

fn results(actions: &[Action]) -> Vec<NavigationResult> {
    actions
        .iter()
        .filter_map(|action| match action {
            Action::Result(result) => Some(*result),
            _ => None,
        })
        .collect()
}

fn documents(actions: &[Action]) -> Vec<Vec<u8>> {
    actions
        .iter()
        .filter_map(|action| match action {
            Action::LoadDocument(doc) => Some(doc.body.as_slice().to_vec()),
            _ => None,
        })
        .collect()
}

/// An adapter with a fake store and a fake transport: it executes the I/O
/// actions and queues their answers as events.
struct Adapter {
    engine: Engine,
    store: FakeStore,
    transport: FakeTransport<Vec<FieldLine>, Response>,
    mono: u64,
    queue: VecDeque<(SessionHandle, Event)>,
    /// Every action of every call, in order.
    log: Vec<(SessionHandle, Action)>,
    /// The outcomes of the executed cache transactions.
    commits: Vec<TxnOutcome>,
}

impl Adapter {
    fn new(fixture: &ClientFixture) -> Self {
        let case = legacy_client::legacy_config(&fixture.case);
        let mut config = EngineConfig::default();
        config.protocols.legacy_origins = vec!["https://shop.example.com".to_owned()];
        config.protocols.authenticated_cache = case.authenticated_cache;
        config.protocols.legacy.presentation = case.presentation;
        config.protocols.legacy.accept_diff = case.accept_diff;
        config.protocols.legacy.unavailable_time_ms = case.unavailable_time_ms;
        config.protocols.legacy.support_local_server = case.support_local_server;
        let engine = Engine::new(config).unwrap();
        let mut store = FakeStore::new();
        store.recover(UnixTime(WALL)).unwrap();
        let script = fixture
            .exchanges
            .exchanges
            .iter()
            .filter_map(|exchange| exchange.response.clone());
        Self {
            engine,
            store,
            transport: FakeTransport::new(script),
            mono: 0,
            queue: VecDeque::new(),
            log: Vec::new(),
            commits: Vec::new(),
        }
    }

    fn now(&self) -> Now {
        Now {
            mono: Instant(self.mono),
            wall: UnixTime(WALL + self.mono / 1000),
        }
    }

    fn open_in(&mut self, partition: PartitionId) -> (SessionHandle, Vec<Action>) {
        let mut request = OpenRequest::new(URL.to_owned(), partition, Secret::new([1; 32]));
        request.platform_fields = vec![platform()];
        let (handle, actions) = self.engine.open(self.now(), request);
        self.execute(handle, &actions);
        (handle, actions)
    }

    fn open(&mut self) -> (SessionHandle, Vec<Action>) {
        self.open_in(PARTITION)
    }

    /// One event now; the I/O actions are executed and their answers
    /// queued.
    fn event(&mut self, handle: SessionHandle, event: Event) -> Vec<Action> {
        self.mono += 1;
        let actions = self.engine.handle(self.now(), handle, event);
        self.execute(handle, &actions);
        actions
    }

    /// Deliver the queued answers until none is left.
    fn pump(&mut self) {
        for _ in 0..MAX_EVENTS {
            let Some((handle, event)) = self.queue.pop_front() else {
                return;
            };
            self.event(handle, event);
        }
        panic!("more than {MAX_EVENTS} events");
    }

    /// Deliver the queued answers until `chunks` body chunks were given
    /// and the next one waits: the session has a head and an open body.
    fn pump_chunks(&mut self, chunks: usize) {
        let mut given = 0;
        for _ in 0..MAX_EVENTS {
            let next_is_chunk = matches!(self.queue.front(), Some((_, Event::HttpBodyChunk(_))));
            if next_is_chunk && given == chunks {
                return;
            }
            let Some((handle, event)) = self.queue.pop_front() else {
                panic!("the body ended before {chunks} chunks");
            };
            given += usize::from(next_is_chunk);
            self.event(handle, event);
        }
        panic!("more than {MAX_EVENTS} events");
    }

    /// `reload` now; the I/O actions are executed under the new handle.
    fn reload(
        &mut self,
        handle: SessionHandle,
        network_valid: bool,
    ) -> (SessionHandle, Vec<Action>) {
        self.mono += 1;
        let (next, actions) = self
            .engine
            .reload(self.now(), handle, Some([5; 16]), network_valid);
        self.execute(next, &actions);
        (next, actions)
    }

    fn cancel(&mut self, handle: SessionHandle) -> Vec<Action> {
        let actions = self.engine.cancel(self.now(), handle);
        self.execute(handle, &actions);
        actions
    }

    fn execute(&mut self, handle: SessionHandle, actions: &[Action]) {
        let wall = self.now().wall;
        for action in actions {
            self.log.push((handle, action.clone()));
            match action {
                Action::CacheLookup(lookup) => {
                    let key = lookup.request;
                    let entry = self.store.read(key.partition, &key.key, wall).unwrap();
                    let mut answer = LookupResult::new(
                        entry.map(Snapshot::new),
                        self.store.partition_epoch(key.partition).unwrap(),
                        self.store.site_epoch().unwrap(),
                    );
                    answer.disabled = self
                        .store
                        .key_disabled(key.partition, &key.key, wall)
                        .unwrap();
                    self.queue.push_back((handle, Event::CacheResult(answer)));
                }
                Action::ReadCookie => self.queue.push_back((handle, Event::Cookie(None))),
                Action::SendHttpRequest(spec) => {
                    let mut sent = spec.fields.clone();
                    sent.push(platform());
                    let response = self.transport.send(sent).unwrap();
                    self.respond(handle, spec.request, response);
                }
                Action::CommitCache(txn) => {
                    let outcome = self.store.apply(txn.clone().into_transaction()).unwrap();
                    self.commits.push(outcome);
                }
                _ => {}
            }
        }
    }

    fn respond(&mut self, handle: SessionHandle, request: RequestId, response: Response) {
        let head = ResponseMeta::new(request, response.status, response.fields, URL.to_owned());
        self.queue
            .push_back((handle, Event::HttpResponseHead(head)));
        if let Some(body) = response.body {
            // Two chunks: the session buffers them in order.
            let (first, rest) = body.bytes().split_at(body.len() / 2);
            for part in [first, rest] {
                self.queue.push_back((
                    handle,
                    Event::HttpBodyChunk(BodyChunk::new(request, part.to_vec())),
                ));
            }
        }
        self.queue
            .push_back((handle, Event::HttpCompleted(request)));
    }

    /// No action of the log writes the URL, a cookie or page bytes.
    fn assert_clean_log(&self) {
        for (_, action) in &self.log {
            let text = format!("{action:?}");
            for marker in ["shop.example.com", "sid=", "<html", "<!--", "catalog"] {
                assert!(!text.contains(marker), "{text}");
            }
        }
    }
}

fn page(fixture: &ClientFixture, exchange: usize) -> Vec<u8> {
    fixture.exchanges.exchanges[exchange]
        .response
        .as_ref()
        .unwrap()
        .body
        .as_ref()
        .unwrap()
        .bytes()
        .to_vec()
}

#[test]
fn core_session_flow_legacy_first_load_then_not_modified() {
    // CS-03: a first load, then a cache hit with a `304` (Quick).
    let fixture = fixture("FX-LEG-CL-CS03-Q");
    let page = page(&fixture, 0);
    let mut adapter = Adapter::new(&fixture);

    let (first, actions) = adapter.open();
    let url = rivqen_url::parse(URL).unwrap();
    let key = rivqen_session::legacy::record::entry_key(PARTITION, &url);
    let [Action::CacheLookup(lookup)] = actions.as_slice() else {
        panic!("{actions:?}");
    };
    assert_eq!(lookup.request.partition, Partition::Scoped(PARTITION));
    assert_eq!(lookup.request.key, key);
    assert_eq!(lookup.public, None);
    adapter.pump();
    let ready = adapter.event(first, Event::WebViewReady);
    assert_eq!(documents(&ready), vec![page.clone()], "the network bytes");
    let closed = adapter.cancel(first);
    assert_eq!(closed.last(), Some(&Action::SessionClosed));
    let result = *results(&closed).last().unwrap();
    assert_eq!(result.outcome, Outcome::FirstLoad);
    assert_eq!(result.legacy.unwrap().src, 1000);
    assert_ne!(adapter.commits.len(), 0);
    assert!(
        adapter
            .commits
            .iter()
            .all(|outcome| matches!(outcome, TxnOutcome::Applied { .. })),
        "{:?}",
        adapter.commits
    );
    assert_eq!(adapter.store.list().unwrap().len(), 1);

    let (second, _) = adapter.open();
    adapter.pump();
    let ready = adapter.event(second, Event::WebViewReady);
    assert_eq!(documents(&ready), vec![page], "the cached page");
    let closed = adapter.cancel(second);
    let result = *results(&closed).last().unwrap();
    assert_eq!(result.outcome, Outcome::CacheHitNotModified);
    assert_eq!(result.legacy.unwrap().src, 304);

    // The requests are those of the fixture: the legacy fields of the
    // session, then the platform field of the adapter.
    let want: Vec<Vec<FieldLine>> = fixture
        .exchanges
        .exchanges
        .iter()
        .map(|exchange| exchange.request.fields.clone())
        .collect();
    assert_eq!(adapter.transport.requests(), want.as_slice());
    assert_eq!(adapter.transport.remaining(), 0);
    adapter.assert_clean_log();
}

#[test]
fn core_session_handle_legacy_events_map_to_inputs_in_order() {
    let fixture = fixture("FX-LEG-CL-CS01-Q");
    let mut adapter = Adapter::new(&fixture);
    let (handle, _) = adapter.open();
    let lookup = adapter.queue.pop_front().unwrap().1;
    assert_eq!(shape(&adapter.event(handle, lookup)), ["ReadCookie"]);
    let cookie = Event::Cookie(Some(Secret::new("sid=1".to_owned())));
    let actions = without_timers(&adapter.engine.handle(adapter.now(), handle, cookie));
    let [Action::SendHttpRequest(spec)] = actions.as_slice() else {
        panic!("{actions:?}");
    };
    assert!(!spec.fallback);
    // CL-09, CL-11: `accept-diff`, then the cookie of the answer.
    assert_eq!(
        spec.fields,
        [
            FieldLine::new("accept-diff", "true"),
            FieldLine::new("cookie", "sid=1")
        ]
    );
    let request = spec.request;
    let response = fixture.exchanges.exchanges[0].response.clone().unwrap();
    let mut fields = response.fields.clone();
    fields.push(FieldLine::new("set-cookie", "sid=2"));
    let head = ResponseMeta::new(request, 200, fields, URL.to_owned());
    let actions = without_timers(&adapter.event(handle, Event::HttpResponseHead(head)));
    let [Action::StoreCookies(values)] = actions.as_slice() else {
        panic!("{actions:?}");
    };
    assert_eq!(values.len(), 1);
    assert_eq!(values[0].expose(), "sid=2");
    let body = response.body.unwrap();
    let chunk = BodyChunk::new(request, body.bytes().to_vec());
    assert_eq!(
        shape(&adapter.event(handle, Event::HttpBodyChunk(chunk))),
        Vec::<String>::new()
    );
    // The end of a complete page sets the result (CL-22). The request sent
    // a cookie, so the exchange is credentialed and does not commit
    // (CL-25: `authenticated_cache` is off).
    let end = adapter.event(handle, Event::HttpCompleted(request));
    assert_eq!(results(&end).len(), 1, "{end:?}");
    assert_eq!(results(&end)[0].outcome, Outcome::FirstLoad);
    assert!(
        !end.iter().any(|a| matches!(a, Action::CommitCache(_))),
        "{end:?}"
    );
    // No web view action before the web view is ready (CL-20 item 7).
    assert_eq!(documents(&end).len(), 0);
    let ready = without_timers(&adapter.event(handle, Event::WebViewReady));
    assert_eq!(documents(&ready), vec![body.bytes().to_vec()]);
    let [Action::LoadDocument(doc)] = ready.as_slice() else {
        panic!("{ready:?}");
    };
    assert_eq!(doc.status, 200);
    assert!(doc.fields.iter().any(|f| f.is("content-type")));
    // CL-23: the message of the page callback.
    let message = without_timers(&adapter.event(handle, Event::PageMessageRequest));
    let [Action::PageMessage(text)] = message.as_slice() else {
        panic!("{message:?}");
    };
    assert!(text.text.contains("\"srcCode\":1000"), "{}", text.text);
    for event in [
        Event::PageRendered,
        Event::BridgeReady,
        Event::Tick(Instant(1)),
    ] {
        assert_eq!(shape(&adapter.event(handle, event)), Vec::<String>::new());
    }
    adapter.assert_clean_log();
}

#[test]
fn core_session_handle_legacy_standard_answers_the_intercept() {
    // CS-01 Standard: the web view loads the URL; the session answers its
    // main-frame request with the complete document (CL-20 items 3, 4).
    let fixture = fixture("FX-LEG-CL-CS01-S");
    let page = page(&fixture, 0);
    let mut adapter = Adapter::new(&fixture);
    let (handle, _) = adapter.open();
    adapter.pump();
    let ready = adapter.event(handle, Event::WebViewReady);
    assert_eq!(shape(&ready), [format!("LoadNormally({URL})")]);
    let answer = adapter.event(handle, Event::Intercept(InterceptId(9)));
    let answer = without_timers(&answer);
    let Some((
        Action::Intercept(InterceptAnswer::Head {
            intercept, status, ..
        }),
        rest,
    )) = answer.split_first()
    else {
        panic!("{answer:?}");
    };
    assert_eq!((*intercept, *status), (InterceptId(9), 200));
    let mut bytes = Vec::new();
    let mut ended = false;
    for action in rest {
        match action {
            Action::Intercept(InterceptAnswer::Chunk {
                intercept,
                bytes: part,
            }) => {
                assert_eq!(*intercept, InterceptId(9));
                assert!(!ended);
                bytes.extend_from_slice(part.as_slice());
            }
            Action::Intercept(InterceptAnswer::End {
                intercept,
                complete,
            }) => {
                assert_eq!(*intercept, InterceptId(9));
                assert!(*complete);
                ended = true;
            }
            other => panic!("{other:?}"),
        }
    }
    assert!(ended);
    assert_eq!(bytes, page, "the network bytes");
    // CL-20 item 5: a second intercept gets no document.
    let again = adapter.event(handle, Event::Intercept(InterceptId(10)));
    assert_eq!(
        without_timers(&again),
        [Action::Intercept(InterceptAnswer::Null(InterceptId(10)))]
    );
    adapter.assert_clean_log();
}

#[test]
fn core_session_handle_legacy_transport_failure_is_a_normal_load() {
    // CL-18: a failure before the head is a normal load.
    let fixture = fixture("FX-LEG-CL-CS01-Q");
    let mut adapter = Adapter::new(&fixture);
    let (handle, _) = adapter.open();
    let lookup = adapter.queue.pop_front().unwrap().1;
    adapter.event(handle, lookup);
    let actions = adapter
        .engine
        .handle(adapter.now(), handle, Event::Cookie(None));
    let Some(Action::SendHttpRequest(spec)) = actions.first() else {
        panic!("{actions:?}");
    };
    let failure = HttpFailure::new(spec.request, HttpFailureKind::Connection);
    adapter.event(handle, Event::HttpFailed(failure));
    let ready = adapter.event(handle, Event::WebViewReady);
    assert_eq!(shape(&ready), [format!("LoadNormally({URL})")]);
    let closed = adapter.cancel(handle);
    let result = *results(&closed).last().unwrap();
    assert!(matches!(result.outcome, Outcome::Fallback(_)), "{result:?}");
    assert_eq!(result.legacy.unwrap().src, -1);
}

#[test]
fn core_session_generation_cancel_is_idempotent_and_ends_every_event() {
    let fixture = fixture("FX-LEG-CL-CS01-Q");
    let mut adapter = Adapter::new(&fixture);
    let (handle, _) = adapter.open();
    adapter.pump();
    let closed = adapter.cancel(handle);
    // FSM-04: the result and the close; no normal load after a cancel.
    assert_eq!(closed.last(), Some(&Action::SessionClosed));
    assert_eq!(results(&closed).len(), 1);
    assert!(!closed.iter().any(|a| matches!(a, Action::LoadNormally(_))));
    assert_eq!(adapter.cancel(handle), Vec::new());
    let request = RequestId::new(0);
    for event in [
        Event::WebViewReady,
        Event::Cookie(None),
        Event::HttpCompleted(request),
        Event::Intercept(InterceptId(1)),
        Event::PageMessageRequest,
        Event::Tick(Instant(1)),
        Event::NavigationCancelled,
    ] {
        assert_eq!(adapter.event(handle, event), Vec::new());
    }
}

#[test]
fn core_session_generation_navigation_cancelled_is_cancel() {
    let fixture = fixture("FX-LEG-CL-CS01-Q");
    let mut adapter = Adapter::new(&fixture);
    let (one, _) = adapter.open();
    let by_event = adapter.event(one, Event::NavigationCancelled);
    let (two, _) = adapter.open();
    let by_call = adapter.cancel(two);
    assert_eq!(shape(&by_event), shape(&by_call));
    assert_eq!(by_event.last(), Some(&Action::SessionClosed));
}

/// The actions of the session of `handle` in the stop of
/// `on_partition_changed` of `adapter`.
fn stop_by_call(adapter: &mut Adapter, handle: SessionHandle) -> Vec<Action> {
    let stopped = adapter
        .engine
        .on_partition_changed(adapter.now(), PARTITION);
    let (_, actions) = stopped
        .into_iter()
        .find(|(h, _)| *h == handle)
        .expect("the session stops");
    actions
}

#[test]
fn core_session_partition_event_stops_a_legacy_session_as_a_partition_change() {
    // DL-238 L-1: not the cancel path: the normal load of FSM-06 (nothing
    // was delivered), the result, the close; no revoke.
    let fixture = fixture("FX-LEG-CL-CS01-Q");
    let mut by_event = Adapter::new(&fixture);
    let (one, _) = by_event.open();
    let lookup = by_event.queue.pop_front().unwrap().1;
    by_event.event(one, lookup);
    by_event.queue.clear();
    let actions = by_event.event(one, Event::PartitionChanged);

    let mut by_call = Adapter::new(&fixture);
    let (two, _) = by_call.open();
    let lookup = by_call.queue.pop_front().unwrap().1;
    by_call.event(two, lookup);
    by_call.queue.clear();
    let want = stop_by_call(&mut by_call, two);

    assert_eq!(shape(&actions), shape(&want));
    assert!(
        actions
            .iter()
            .any(|a| matches!(a, Action::LoadNormally(LoadUrl { url, .. }) if url == URL)),
        "{actions:?}"
    );
    assert_eq!(results(&actions).len(), 1);
    assert_eq!(actions.last(), Some(&Action::SessionClosed));
    assert!(
        !actions.iter().any(|a| matches!(a, Action::CommitCache(_))),
        "{actions:?}"
    );
    // The session is closed: every event, a second partition event and the
    // cancel give no action. The cancel frees the key that the stop keeps
    // (CL-07; `core_session_partition_event_legacy_key_stays_until_cancel`),
    // so the key opens again.
    assert_eq!(by_event.event(one, Event::Cookie(None)), Vec::new());
    assert_eq!(by_event.event(one, Event::PartitionChanged), Vec::new());
    assert_eq!(by_event.cancel(one), Vec::new());
    let (_, again) = by_event.open();
    assert!(
        matches!(again.as_slice(), [Action::CacheLookup(_)]),
        "{again:?}"
    );
}

#[test]
fn core_session_partition_event_legacy_key_stays_until_cancel() {
    // WP-09 S1 T-03: the event uses the stop call of the legacy engine, the
    // stop of CL-06. As after `on_partition_changed`, the engine keeps the
    // key of the stopped session until its destroy (CL-07): the handle
    // stays until `cancel`, and an open of the same key loads normally.
    let fixture = fixture("FX-LEG-CL-CS01-Q");
    for by_event in [true, false] {
        let mut adapter = Adapter::new(&fixture);
        let (one, _) = adapter.open();
        adapter.queue.clear();
        let actions = if by_event {
            adapter.event(one, Event::PartitionChanged)
        } else {
            stop_by_call(&mut adapter, one)
        };
        assert_eq!(actions.last(), Some(&Action::SessionClosed), "{by_event}");
        let (blocked, again) = adapter.open();
        assert_eq!(
            shape(&again),
            [format!("LoadNormally({URL})"), "SessionClosed".to_owned()],
            "{by_event}"
        );
        assert_ne!(blocked, one);
        assert_eq!(adapter.event(one, Event::PartitionChanged), Vec::new());
        assert_eq!(adapter.cancel(one), Vec::new(), "{by_event}");
        let (_, again) = adapter.open();
        assert!(
            matches!(again.as_slice(), [Action::CacheLookup(_)]),
            "{by_event}: {again:?}"
        );
    }
}

#[test]
fn core_session_partition_event_after_a_delivery_gives_no_load() {
    let fixture = fixture("FX-LEG-CL-CS01-Q");
    let mut adapter = Adapter::new(&fixture);
    let (handle, _) = adapter.open();
    adapter.pump();
    let ready = adapter.event(handle, Event::WebViewReady);
    assert_eq!(documents(&ready).len(), 1);
    let actions = adapter.event(handle, Event::PartitionChanged);
    assert!(
        !actions.iter().any(|a| matches!(a, Action::LoadNormally(_))),
        "{actions:?}"
    );
    assert_eq!(results(&actions).len(), 1);
    assert_eq!(actions.last(), Some(&Action::SessionClosed));
}

/// The stop by `Event::PartitionChanged` of a Standard session that
/// answered an intercept gives no normal load: FSM-06 counts the answer of
/// the intercept as a delivery.
#[test]
fn core_session_partition_event_after_an_intercept_document_gives_no_load() {
    let fixture = fixture("FX-LEG-CL-CS01-S");
    let mut adapter = Adapter::new(&fixture);
    let (handle, _) = adapter.open();
    adapter.pump();
    let answer = adapter.event(handle, Event::Intercept(InterceptId(9)));
    assert!(matches!(
        answer.first(),
        Some(Action::Intercept(InterceptAnswer::Head { .. }))
    ));
    let actions = adapter.event(handle, Event::PartitionChanged);
    assert!(
        !actions.iter().any(|a| matches!(a, Action::LoadNormally(_))),
        "{actions:?}"
    );
    assert_eq!(results(&actions).len(), 1);
    assert_eq!(actions.last(), Some(&Action::SessionClosed));
}

/// The intercept that the stop answers with no document (`Null`) counts as
/// the delivery too.
#[test]
fn core_session_partition_event_answering_the_intercept_with_null_gives_no_load() {
    let fixture = fixture("FX-LEG-CL-CS01-S");
    let mut adapter = Adapter::new(&fixture);
    let (handle, _) = adapter.open();
    // The session has no document yet: the intercept waits.
    assert_eq!(adapter.event(handle, Event::Intercept(InterceptId(9))), []);
    let actions = adapter.event(handle, Event::PartitionChanged);
    assert!(
        actions.contains(&Action::Intercept(InterceptAnswer::Null(InterceptId(9)))),
        "{actions:?}"
    );
    assert!(
        !actions.iter().any(|a| matches!(a, Action::LoadNormally(_))),
        "{actions:?}"
    );
    assert_eq!(actions.last(), Some(&Action::SessionClosed));
}

#[test]
fn core_session_partition_event_stops_only_its_session() {
    let fixture = fixture("FX-LEG-CL-CS01-Q");
    let mut adapter = Adapter::new(&fixture);
    let (mine, _) = adapter.open();
    adapter.queue.clear();
    let mut other = OpenRequest::new(
        "https://shop.example.com/other".to_owned(),
        PARTITION,
        Secret::new([1; 32]),
    );
    other.platform_fields = vec![platform()];
    let (theirs, _) = adapter.engine.open(adapter.now(), other);
    let stopped = adapter.event(mine, Event::PartitionChanged);
    assert_eq!(stopped.last(), Some(&Action::SessionClosed));
    // The other session of the same partition goes on.
    let answer = LookupResult::new(
        None,
        rivqen_cache::txn::Epoch(0),
        rivqen_cache::txn::Epoch(0),
    );
    let goes_on = adapter.event(theirs, Event::CacheResult(answer));
    assert_eq!(shape(&goes_on), ["ReadCookie"]);
}

/// The request of `handle` after its lookup and an empty cookie.
fn send(adapter: &mut Adapter, handle: SessionHandle) -> RequestId {
    let answer = LookupResult::new(
        None,
        rivqen_cache::txn::Epoch(0),
        rivqen_cache::txn::Epoch(0),
    );
    adapter.event(handle, Event::CacheResult(answer));
    let actions = adapter
        .engine
        .handle(adapter.now(), handle, Event::Cookie(None));
    let Some(Action::SendHttpRequest(spec)) = actions.first() else {
        panic!("{actions:?}");
    };
    spec.request
}

#[test]
fn core_session_handle_request_ids_legacy_sessions_get_different_ids() {
    // Data model section 1, DL-238 M-2: one counter for the engine.
    let fixture = fixture("FX-LEG-CL-CS01-Q");
    let mut adapter = Adapter::new(&fixture);
    let (one, _) = adapter.open();
    let (two, _) = adapter.open_in(OTHER);
    adapter.queue.clear();
    let first = send(&mut adapter, one);
    let second = send(&mut adapter, two);
    assert_ne!(first, second);

    // The id of the other session gives no action; the own id does.
    for request in [second, RequestId::new(u64::MAX)] {
        let failure = HttpFailure::new(request, HttpFailureKind::Connection);
        assert_eq!(adapter.event(one, Event::HttpFailed(failure)), Vec::new());
        let head = ResponseMeta::new(request, 200, Vec::new(), URL.to_owned());
        assert_eq!(
            adapter.event(one, Event::HttpResponseHead(head)),
            Vec::new()
        );
    }
    let failure = HttpFailure::new(first, HttpFailureKind::Connection);
    adapter.event(one, Event::HttpFailed(failure));
    let ready = adapter.event(one, Event::WebViewReady);
    assert_eq!(shape(&ready), [format!("LoadNormally({URL})")], "CL-18");
}

#[test]
fn core_session_generation_second_session_for_a_key_does_not_open() {
    // CL-07: a key with an open session gets no second session; after the
    // cancel of the first, it opens.
    let fixture = fixture("FX-LEG-CL-CS01-Q");
    let mut adapter = Adapter::new(&fixture);
    let (first, _) = adapter.open();
    let (second, actions) = adapter.open();
    assert_eq!(
        shape(&actions),
        [format!("LoadNormally({URL})"), "SessionClosed".to_owned()]
    );
    assert_eq!(adapter.event(second, Event::WebViewReady), Vec::new());
    // The facade keeps no handle of a session that did not open (the bound
    // of the handles counts only sessions).
    assert!(format!("{:?}", adapter.engine).contains("sessions: 1"));
    adapter.cancel(first);
    assert!(format!("{:?}", adapter.engine).contains("sessions: 0"));
    let (_, actions) = adapter.open();
    assert!(
        matches!(actions.as_slice(), [Action::CacheLookup(_)]),
        "{actions:?}"
    );
}

#[test]
fn core_session_partition_stops_the_sessions_of_the_partition() {
    let fixture = fixture("FX-LEG-CL-CS01-Q");
    let mut adapter = Adapter::new(&fixture);
    let (mine, _) = adapter.open();
    let lookup = adapter.queue.pop_front().unwrap().1;
    adapter.event(mine, lookup);
    adapter.queue.clear(); // the cookie is not answered: the request waits
    let (other, _) = adapter.open_in(OTHER);
    adapter.queue.clear();

    let stopped = adapter
        .engine
        .on_partition_changed(adapter.now(), PARTITION);
    assert_eq!(stopped.len(), 2, "{stopped:?}");
    let (engine_handle, revoke) = &stopped[0];
    assert_eq!(engine_handle.id(), 0);
    let [Action::CommitCache(txn)] = revoke.as_slice() else {
        panic!("{revoke:?}");
    };
    assert_eq!(
        txn.transaction().op,
        TxnOp::RevokePartition {
            partition: Partition::Scoped(PARTITION)
        }
    );
    let (handle, actions) = &stopped[1];
    assert_eq!(*handle, mine);
    // The stop: the result, the normal load of FSM-06 (nothing was
    // delivered), the close. The one revoke is the one of the engine entry.
    let texts = shape(actions);
    assert_eq!(texts.last().map(String::as_str), Some("SessionClosed"));
    assert!(texts.contains(&format!("LoadNormally({URL})")), "{texts:?}");
    assert_eq!(results(actions).len(), 1);
    assert!(
        !actions.iter().any(|a| matches!(a, Action::CommitCache(_))),
        "{actions:?}"
    );
    // The stopped session gives no action; its key stays taken until the
    // cancel (CL-07), which gives no action either.
    assert_eq!(adapter.event(mine, Event::Cookie(None)), Vec::new());
    let (_, again) = adapter.open();
    assert_eq!(again.last(), Some(&Action::SessionClosed));
    assert_eq!(adapter.cancel(mine), Vec::new());
    let (_, again) = adapter.open();
    assert!(
        matches!(again.as_slice(), [Action::CacheLookup(_)]),
        "{again:?}"
    );
    // The session of the other partition goes on.
    let answer = LookupResult::new(
        None,
        rivqen_cache::txn::Epoch(0),
        rivqen_cache::txn::Epoch(0),
    );
    let goes_on = adapter.event(other, Event::CacheResult(answer));
    assert_eq!(shape(&goes_on), ["ReadCookie"]);
}

#[test]
fn core_session_partition_disabled_key_closes_with_a_normal_load() {
    // CL-08: a disabled key closes the session at the lookup answer; the
    // facade gives the normal load of FSM-06.
    let fixture = fixture("FX-LEG-CL-CS01-Q");
    let mut adapter = Adapter::new(&fixture);
    let (handle, _) = adapter.open();
    adapter.queue.clear();
    let mut answer = LookupResult::new(
        None,
        rivqen_cache::txn::Epoch(0),
        rivqen_cache::txn::Epoch(0),
    );
    answer.disabled = true;
    let actions = adapter.event(handle, Event::CacheResult(answer));
    assert_eq!(
        shape(&actions),
        [format!("LoadNormally({URL})"), "SessionClosed".to_owned()]
    );
    assert_eq!(adapter.event(handle, Event::WebViewReady), Vec::new());
    assert_eq!(adapter.cancel(handle), Vec::new());
}

#[test]
fn core_memory_pressure_legacy_session_with_an_ended_body_is_kept() {
    let fixture = fixture("FX-LEG-CL-CS03-Q");
    let page = page(&fixture, 0);
    let mut adapter = Adapter::new(&fixture);
    let (handle, _) = adapter.open();
    adapter.pump();
    let now = adapter.now();
    for level in [
        rivqen_core::event::PressureLevel::Moderate,
        rivqen_core::event::PressureLevel::Critical,
    ] {
        assert_eq!(adapter.engine.on_memory_pressure(now, level), Vec::new());
    }
    let ready = adapter.event(handle, Event::WebViewReady);
    assert_eq!(documents(&ready), vec![page]);
}

#[test]
fn core_session_partition_after_a_delivery_gives_no_second_load() {
    // FSM-06 only adds a normal load when the web view got nothing.
    let fixture = fixture("FX-LEG-CL-CS01-Q");
    let mut adapter = Adapter::new(&fixture);
    let (handle, _) = adapter.open();
    adapter.pump();
    let ready = adapter.event(handle, Event::WebViewReady);
    assert_eq!(documents(&ready).len(), 1);
    let stopped = adapter
        .engine
        .on_partition_changed(adapter.now(), PARTITION);
    let (stopped_handle, actions) = &stopped[1];
    assert_eq!(*stopped_handle, handle);
    assert!(
        !actions.iter().any(|a| matches!(a, Action::LoadNormally(_))),
        "{actions:?}"
    );
    assert_eq!(actions.last(), Some(&Action::SessionClosed));
}

// --- reload (FSM-01, H-177, CL-35) and memory pressure (DL-238 L-3) ---

/// The sends of a list of actions.
fn sends(actions: &[Action]) -> Vec<RequestId> {
    actions
        .iter()
        .filter_map(|action| match action {
            Action::SendHttpRequest(spec) => Some(spec.request),
            _ => None,
        })
        .collect()
}

#[test]
fn core_reload_legacy_is_a_refresh_of_the_same_session() {
    // CS-03 Quick: the first load, then the reload sends the request of
    // the new generation with the validators of the stored entry (CL-35)
    // and gets its `304`.
    let fixture = fixture("FX-LEG-CL-CS03-Q");
    let mut adapter = Adapter::new(&fixture);
    let (handle, _) = adapter.open();
    adapter.pump();
    let ready = adapter.event(handle, Event::WebViewReady);
    assert_eq!(documents(&ready), vec![page(&fixture, 0)]);
    let first = sends(
        &adapter
            .log
            .iter()
            .map(|(_, a)| a.clone())
            .collect::<Vec<_>>(),
    );
    assert_eq!(first.len(), 1);

    let (next, actions) = adapter.reload(handle, true);
    assert_eq!(next.id(), handle.id(), "the id stays");
    assert_eq!(next.generation(), handle.generation() + 1);
    assert!(
        matches!(
            without_timers(&actions).as_slice(),
            [Action::CacheLookup(_)]
        ),
        "{actions:?}"
    );
    let start = adapter.log.len();
    adapter.pump();
    let after: Vec<Action> = adapter.log[start..]
        .iter()
        .map(|(_, a)| a.clone())
        .collect();
    let second = sends(&after);
    assert_eq!(second.len(), 1, "one request of the new generation");
    assert_ne!(second[0], first[0], "a new request id");
    assert!(
        adapter.log[start..].iter().all(|(h, _)| *h == next),
        "every action names the new handle"
    );
    // The old handle reaches nothing.
    assert_eq!(adapter.event(handle, Event::WebViewReady), Vec::new());
    assert_eq!(
        adapter.engine.reload(adapter.now(), handle, None, true),
        (handle, Vec::new())
    );
    assert_eq!(adapter.cancel(handle), Vec::new());
    // The result of the new generation comes at its close.
    let closed = adapter.cancel(next);
    let result = *results(&closed).last().unwrap();
    assert_eq!(result.legacy.unwrap().src, 304, "{result:?}");
    adapter.assert_clean_log();
}

#[test]
fn core_reload_legacy_without_network_sends_nothing() {
    // CL-10: the network state of the reload counts (DL-228).
    let fixture = fixture("FX-LEG-CL-CS03-Q");
    let mut adapter = Adapter::new(&fixture);
    let (handle, _) = adapter.open();
    adapter.pump();
    adapter.event(handle, Event::WebViewReady);
    let (next, _) = adapter.reload(handle, false);
    let start = adapter.log.len();
    adapter.pump();
    let after: Vec<Action> = adapter.log[start..]
        .iter()
        .map(|(_, a)| a.clone())
        .collect();
    assert_eq!(sends(&after), Vec::new(), "{after:?}");
    assert!(!after.iter().any(|a| matches!(a, Action::ReadCookie)));
    assert_eq!(adapter.cancel(next).last(), Some(&Action::SessionClosed));
}

#[test]
fn core_reload_legacy_closed_session_gives_no_action() {
    let fixture = fixture("FX-LEG-CL-CS03-Q");
    let mut adapter = Adapter::new(&fixture);
    let (handle, _) = adapter.open();
    adapter.pump();
    let stopped = stop_by_call(&mut adapter, handle);
    assert_eq!(stopped.last(), Some(&Action::SessionClosed));
    // The slot stays until `cancel` (CL-07); a reload of it does nothing.
    assert_eq!(adapter.reload(handle, true), (handle, Vec::new()));
    assert_eq!(adapter.cancel(handle), Vec::new());
    assert_eq!(adapter.reload(handle, true), (handle, Vec::new()));
}

#[test]
fn core_memory_pressure_legacy_stops_a_buffering_session_with_the_code() {
    // DL-238 L-3, DL-264: the stop of CL-06 with MEMORY_BUDGET_EXCEEDED in
    // the result; nothing was delivered, so a normal load (FSM-06).
    let fixture = fixture("FX-LEG-CL-CS03-Q");
    let mut adapter = Adapter::new(&fixture);
    let (handle, _) = adapter.open();
    adapter.pump_chunks(1);
    let now = adapter.now();
    let moderate = adapter
        .engine
        .on_memory_pressure(now, rivqen_core::event::PressureLevel::Moderate);
    assert_eq!(moderate, Vec::new(), "Moderate stops nothing");
    let groups = adapter
        .engine
        .on_memory_pressure(now, rivqen_core::event::PressureLevel::Critical);
    let [(stopped, actions)] = groups.as_slice() else {
        panic!("{groups:?}");
    };
    assert_eq!(*stopped, handle);
    let list = without_timers(actions);
    let [
        Action::Result(result),
        Action::LoadNormally(load),
        Action::SessionClosed,
    ] = list.as_slice()
    else {
        panic!("{actions:?}");
    };
    assert_eq!(load.url, URL);
    let code = Some(rivqen_model::error::ErrorCode::MemoryBudgetExceeded);
    assert_eq!(result.error, code);
    assert!(
        matches!(result.outcome, Outcome::Fallback(reason) if reason.code == code),
        "{result:?}"
    );
    assert!(result.legacy.is_some(), "the legacy codes stay");
    assert!(!actions.iter().any(|a| matches!(a, Action::CommitCache(_))));
    // The session is closed: the rest of the body and a second pressure
    // call give nothing; the key stays until `cancel` (CL-07).
    adapter.pump();
    assert_eq!(adapter.event(handle, Event::WebViewReady), Vec::new());
    assert_eq!(
        adapter
            .engine
            .on_memory_pressure(adapter.now(), rivqen_core::event::PressureLevel::Critical),
        Vec::new()
    );
    let (refused, actions) = adapter.open();
    assert_ne!(refused, handle);
    assert_eq!(
        shape(&actions),
        [format!("LoadNormally({URL})"), "SessionClosed".to_owned()]
    );
    assert_eq!(adapter.cancel(handle), Vec::new());
    let (_, actions) = adapter.open();
    assert!(
        matches!(actions.as_slice(), [Action::CacheLookup(_)]),
        "{actions:?}"
    );
}

#[test]
fn core_memory_pressure_legacy_cut_stream_loads_normally() {
    // CS-01 Standard: the intercept streams the document; the stop ends
    // the stream incomplete, so the web view loads the page normally.
    let fixture = fixture("FX-LEG-CL-CS01-S");
    let mut adapter = Adapter::new(&fixture);
    let (handle, _) = adapter.open();
    adapter.pump_chunks(1);
    let ready = adapter.event(handle, Event::WebViewReady);
    assert_eq!(shape(&ready), [format!("LoadNormally({URL})")]);
    let answer = adapter.event(handle, Event::Intercept(InterceptId(9)));
    assert!(
        matches!(
            answer.first(),
            Some(Action::Intercept(InterceptAnswer::Head { .. }))
        ),
        "{answer:?}"
    );
    let groups = adapter
        .engine
        .on_memory_pressure(adapter.now(), rivqen_core::event::PressureLevel::Critical);
    let [(stopped, actions)] = groups.as_slice() else {
        panic!("{groups:?}");
    };
    assert_eq!(*stopped, handle);
    let actions = without_timers(actions);
    let [
        Action::Result(result),
        Action::Intercept(InterceptAnswer::End {
            intercept,
            complete: false,
        }),
        Action::LoadNormally(load),
        Action::SessionClosed,
    ] = actions.as_slice()
    else {
        panic!("{actions:?}");
    };
    assert_eq!(*intercept, InterceptId(9));
    assert_eq!(load.url, URL);
    assert_eq!(
        result.error,
        Some(rivqen_model::error::ErrorCode::MemoryBudgetExceeded)
    );
    adapter.assert_clean_log();
}

#[test]
fn core_memory_pressure_legacy_delivered_page_gets_no_second_load() {
    // CS-01 Standard: the web view already loads the URL itself (CL-20)
    // and no stream is open; the stop adds no second normal load.
    let fixture = fixture("FX-LEG-CL-CS01-S");
    let mut adapter = Adapter::new(&fixture);
    let (handle, _) = adapter.open();
    adapter.pump_chunks(1);
    let ready = adapter.event(handle, Event::WebViewReady);
    assert_eq!(shape(&ready), [format!("LoadNormally({URL})")]);
    let groups = adapter
        .engine
        .on_memory_pressure(adapter.now(), rivqen_core::event::PressureLevel::Critical);
    let [(stopped, actions)] = groups.as_slice() else {
        panic!("{groups:?}");
    };
    assert_eq!(*stopped, handle);
    assert!(
        matches!(
            without_timers(actions).as_slice(),
            [Action::Result(_), Action::SessionClosed]
        ),
        "{actions:?}"
    );
}

// --- a failed cache read (H-179, DL-267, DL-268) ---

/// The queued lookup answer of `handle` replaced by `CacheFailed`.
fn fail_the_lookup(adapter: &mut Adapter) -> Vec<Action> {
    let (handle, event) = adapter.queue.pop_front().unwrap();
    assert!(matches!(event, Event::CacheResult(_)), "{event:?}");
    adapter.event(handle, Event::CacheFailed)
}

#[test]
fn core_session_cache_failed_legacy_opening_closes_with_a_normal_load() {
    // DL-267: as a disabled key (CL-08); nothing was delivered, so the
    // normal load of FSM-06, then the close.
    let fixture = fixture("FX-LEG-CL-CS03-Q");
    let mut adapter = Adapter::new(&fixture);
    let (handle, _) = adapter.open();
    let actions = fail_the_lookup(&mut adapter);
    assert_eq!(
        shape(&actions),
        [format!("LoadNormally({URL})"), "SessionClosed".to_owned()]
    );
    assert_eq!(adapter.event(handle, Event::WebViewReady), Vec::new());
    // The key is free at once: a new navigation opens.
    let (_, actions) = adapter.open();
    assert!(
        matches!(actions.as_slice(), [Action::CacheLookup(_)]),
        "{actions:?}"
    );
}

#[test]
fn core_session_cache_failed_legacy_opening_answers_the_waiting_intercept() {
    // DL-268: the waiting intercept gets `null`; that is the delivery, so
    // no normal load is added, and `SessionClosed` comes last.
    let fixture = fixture("FX-LEG-CL-CS01-S");
    let mut adapter = Adapter::new(&fixture);
    let (handle, _) = adapter.open();
    let waiting = adapter.event(handle, Event::Intercept(InterceptId(9)));
    assert_eq!(without_timers(&waiting), Vec::new());
    let actions = fail_the_lookup(&mut adapter);
    assert_eq!(
        actions,
        vec![
            Action::Intercept(InterceptAnswer::Null(InterceptId(9))),
            Action::SessionClosed
        ]
    );
    adapter.assert_clean_log();
}

#[test]
fn core_session_cache_failed_legacy_refresh_goes_on_without_writes() {
    // DL-267: a failed read at a reload is a miss: the request goes, and
    // the session writes nothing until it ends.
    let fixture = fixture("FX-LEG-CL-CS03-Q");
    let mut adapter = Adapter::new(&fixture);
    let (handle, _) = adapter.open();
    adapter.pump();
    adapter.event(handle, Event::WebViewReady);
    assert!(!adapter.commits.is_empty(), "the first load writes");
    let (next, _) = adapter.reload(handle, true);
    let start = adapter.log.len();
    let commits = adapter.commits.len();
    let failed = fail_the_lookup(&mut adapter);
    assert_eq!(failed, vec![Action::ReadCookie]);
    adapter.pump();
    let after: Vec<Action> = adapter.log[start..]
        .iter()
        .map(|(_, a)| a.clone())
        .collect();
    assert_eq!(sends(&after).len(), 1, "the request of the new generation");
    assert_eq!(adapter.commits.len(), commits, "no write: {after:?}");
    assert!(!after.iter().any(|a| matches!(a, Action::CommitCache(_))));
    let closed = adapter.cancel(next);
    assert_eq!(closed.last(), Some(&Action::SessionClosed));
}
