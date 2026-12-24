// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! The facade with the RQP session and with no session (WP-08 S4, T-03;
//! H-161, H-162, DL-234). The legacy flows are in `core_session_legacy.rs`.
//!
//! The RQP engine of the contract is a stub that opens no session (it gives
//! `LoadUrl`, `Closed`); the end-to-end RQP flow waits for lane L1.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::too_many_lines
)]

use rivqen_cache::driver::StorageDriver;
use rivqen_cache::key::Partition;
use rivqen_cache::partition::Credentials;
use rivqen_cache::txn::{TxnOp, TxnOutcome};
use rivqen_core::action::{Action, LoadUrl, Outcome};
use rivqen_core::config::{Engine, EngineConfig};
use rivqen_core::event::{
    BodyChunk, Event, HttpFailure, HttpFailureKind, LookupResult, PressureLevel, ResponseMeta,
    Snapshot,
};
use rivqen_core::session::{Build, Now, OpenRequest, SessionHandle};
use rivqen_model::ids::{PartitionId, RequestId};
use rivqen_model::safe::Secret;
use rivqen_model::time::{Instant, UnixTime};
use rivqen_testkit::rqp_client::{client_fixture, client_inputs};
use rivqen_testkit::store::FakeStore;

const PARTITION: PartitionId = PartitionId::from_bytes([7; 32]);
const OTHER: PartitionId = PartitionId::from_bytes([8; 32]);
const URL: &str = "https://shop.example.com/catalog";
const WALL: u64 = 1_800_000_000;

fn now(mono: u64) -> Now {
    Now {
        mono: Instant(mono),
        wall: UnixTime(WALL + mono / 1000),
    }
}

fn rqp_engine() -> Engine {
    let mut config = EngineConfig::default();
    config.protocols.rqp_allowlist = vec!["https://shop.example.com".to_owned()];
    Engine::new(config).unwrap()
}

fn request(url: &str) -> OpenRequest {
    OpenRequest::new(url.to_owned(), PARTITION, Secret::new([1; 32]))
}

/// The actions as text: a normal load with its URL, every other action as
/// its `Debug` form.
fn shape(actions: &[Action]) -> Vec<String> {
    actions
        .iter()
        .map(|action| match action {
            Action::LoadNormally(LoadUrl { url, .. }) => format!("LoadNormally({url})"),
            other => format!("{other:?}"),
        })
        .collect()
}

fn load(url: &str) -> String {
    format!("LoadNormally({url})")
}

/// One event of every kind that RQP and no session can get.
fn every_event() -> Vec<Event> {
    let request = RequestId::new(0);
    vec![
        Event::WebViewReady,
        Event::CacheResult(LookupResult::new(
            None,
            rivqen_cache::txn::Epoch(0),
            rivqen_cache::txn::Epoch(0),
        )),
        Event::HttpResponseHead(ResponseMeta::new(request, 200, Vec::new(), URL.to_owned())),
        Event::HttpBodyChunk(BodyChunk::new(request, b"<p>".to_vec())),
        Event::HttpCompleted(request),
        Event::HttpFailed(HttpFailure::new(request, HttpFailureKind::Read)),
        Event::BridgeReady,
        Event::PageRendered,
        Event::MemoryPressure(PressureLevel::Critical),
        Event::Tick(Instant(1)),
        Event::PartitionChanged,
        Event::NavigationCancelled,
    ]
}

fn assert_no_action(engine: &mut Engine, handle: SessionHandle) {
    for event in every_event() {
        let what = format!("{event:?}");
        assert_eq!(
            engine.handle(now(5), handle, event),
            Vec::<Action>::new(),
            "{what}"
        );
    }
    assert_eq!(engine.cancel(now(5), handle), Vec::<Action>::new());
}

#[test]
fn core_session_open_origin_outside_every_list_loads_normally_with_no_session() {
    let mut engine = rqp_engine();
    let url = "https://other.example.com/catalog";
    let (handle, actions) = engine.open(now(0), request(url));
    assert_eq!(shape(&actions), vec![load(url)]);
    assert_ne!(handle.id(), 0);
    assert_no_action(&mut engine, handle);
}

#[test]
fn core_session_open_url_that_does_not_parse_loads_normally() {
    let mut engine = rqp_engine();
    for url in [
        "not a url",
        "https://user:pass@shop.example.com/catalog",
        "ftp://shop.example.com/catalog",
        "https://xn--fa-hia.example/",
    ] {
        let (handle, actions) = engine.open(now(0), request(url));
        assert_eq!(shape(&actions), vec![load(url)], "{url}");
        assert_no_action(&mut engine, handle);
    }
}

#[test]
fn core_session_open_url_over_the_size_limit_loads_normally() {
    let mut engine = rqp_engine();
    let url = format!("{URL}?q={}", "a".repeat(rivqen_url::MAX_URL_BYTES));
    let (_, actions) = engine.open(now(0), request(&url));
    assert_eq!(shape(&actions), vec![load(&url)]);
}

#[test]
fn core_session_open_allowlisted_origin_goes_to_the_rqp_session() {
    // The RQP session opens with the lookup of S (DL-039) and the deadline
    // of the lookup (DL-238 L-2): connect + first byte, at most the total.
    let mut engine = rqp_engine();
    let (_, actions) = engine.open(now(0), request(URL));
    let limits = rivqen_model::limits::ResourceLimits::default();
    let head =
        (limits.timeout_connect_ms + limits.timeout_first_byte_ms).min(limits.timeout_total_ms);
    assert_eq!(actions.len(), 2);
    assert!(matches!(actions.first(), Some(Action::CacheLookup(_))));
    assert_eq!(actions.get(1), Some(&Action::ScheduleTimer(Instant(head))));
}

#[test]
fn core_session_open_origin_match_is_exact() {
    let mut engine = rqp_engine();
    for url in [
        "https://SHOP.example.com:443/catalog",
        "https://shop.example.com/",
    ] {
        let (_, actions) = engine.open(now(0), request(url));
        assert!(
            matches!(
                actions.as_slice(),
                [Action::CacheLookup(_), Action::ScheduleTimer(_)]
            ),
            "{url}"
        );
    }
    for url in [
        "http://shop.example.com/catalog",
        "https://shop.example.com:8443/catalog",
        "https://www.shop.example.com/catalog",
        "https://shop.example.com.attacker.net/catalog",
    ] {
        let (_, actions) = engine.open(now(0), request(url));
        assert_eq!(shape(&actions), vec![load(url)], "{url}");
    }
}

#[cfg(feature = "legacy")]
#[test]
fn core_session_open_origin_in_both_lists_is_rqp() {
    let mut config = EngineConfig::default();
    config.protocols.rqp_allowlist = vec!["https://shop.example.com".to_owned()];
    config.protocols.legacy_origins = vec!["https://shop.example.com".to_owned()];
    let mut engine = Engine::new(config).unwrap();
    let (_, actions) = engine.open(now(0), request(URL));
    // The lookup of the RQP key: the same as an engine with RQP only.
    let (_, rqp_only) = rqp_engine().open(now(0), request(URL));
    assert_eq!(actions, rqp_only);
}

#[cfg(feature = "legacy")]
#[test]
fn core_session_open_legacy_origin_goes_to_the_legacy_session() {
    let mut config = EngineConfig::default();
    config.protocols.legacy_origins = vec!["https://shop.example.com".to_owned()];
    let mut engine = Engine::new(config).unwrap();
    let (_, actions) = engine.open(now(0), request(URL));
    assert!(matches!(actions.first(), Some(Action::CacheLookup(_))));
    // Another key than the RQP key (the protocol is in the key).
    let (_, rqp_only) = rqp_engine().open(now(0), request(URL));
    assert_ne!(actions, rqp_only);
}

#[cfg(feature = "legacy")]
#[test]
fn core_session_open_without_legacy_origins_has_no_legacy_engine() {
    let mut config = EngineConfig::default();
    config.protocols.rqp_allowlist = vec!["https://other.example.com".to_owned()];
    let engine = Engine::new(config).unwrap();
    assert!(format!("{engine:?}").contains("legacy: false"));
}

#[test]
fn core_session_open_handles_are_new_each_time() {
    let mut engine = rqp_engine();
    let mut seen = Vec::new();
    for url in [URL, "https://other.example.com/", "not a url", URL] {
        let (handle, _) = engine.open(now(0), request(url));
        assert_ne!(handle.id(), 0);
        assert_eq!(handle.generation(), 0);
        assert!(!seen.contains(&handle.id()));
        seen.push(handle.id());
    }
}

#[test]
fn core_session_partition_gives_one_revoke_also_with_no_session() {
    let mut engine = rqp_engine();
    let stopped = engine.on_partition_changed(now(0), PARTITION);
    assert_eq!(stopped.len(), 1);
    let (handle, actions) = &stopped[0];
    assert_eq!(handle.id(), 0);
    let [Action::CommitCache(txn)] = actions.as_slice() else {
        panic!("{actions:?}");
    };
    assert_eq!(
        txn.transaction().op,
        TxnOp::RevokePartition {
            partition: Partition::Scoped(PARTITION)
        }
    );
    // The revoke is a maintenance write: a driver never refuses it.
    let mut store = FakeStore::new();
    store.recover(UnixTime(WALL)).unwrap();
    assert!(matches!(
        store.apply(txn.clone().into_transaction()).unwrap(),
        TxnOutcome::Applied { .. }
    ));
    let other = engine.on_partition_changed(now(0), OTHER);
    assert_eq!(
        other[0].1,
        vec![Action::CommitCache(rivqen_core::action::CacheTxn::new(
            rivqen_cache::txn::CacheTransaction {
                op: TxnOp::RevokePartition {
                    partition: Partition::Scoped(OTHER)
                },
                pre: txn.transaction().pre,
            }
        ))]
    );
}

#[test]
fn core_memory_pressure_with_no_session_gives_no_group() {
    let mut engine = rqp_engine();
    for level in [PressureLevel::Moderate, PressureLevel::Critical] {
        assert_eq!(engine.on_memory_pressure(now(0), level), Vec::new());
    }
}

/// The RQP navigation of the brief of lane L1 through the facade: the
/// lookup, the request with the fields of `plan_request`, the head
/// deadline, the buffered body, the delivery of F as the network bytes, the
/// cache write and the result; then a second navigation finds the stored
/// entry.
#[test]
fn core_session_flow_rqp_first_visit_then_stored_snapshot() {
    let fixture = client_fixture("FX-RQ-C24-PUBLIC-NO-CREDENTIALS").unwrap();
    let inputs = client_inputs(fixture).unwrap();
    let mut config = EngineConfig::default();
    config.protocols.rqp_allowlist = inputs.allowlist.clone();
    config.protocols.build = Some(if inputs.debug_build {
        Build::Debug
    } else {
        Build::Release
    });
    config.protocols.allow_http = inputs.allow_http;
    let mut engine = Engine::new(config).unwrap();
    let mut store = FakeStore::new();
    store.recover(UnixTime(WALL)).unwrap();

    let mut open = request(&inputs.url);
    open.nonce = Some(inputs.nonce.0);
    let (handle, actions) = engine.open(now(0), open);
    let [Action::CacheLookup(lookup), Action::ScheduleTimer(_)] = actions.as_slice() else {
        panic!("{actions:?}");
    };
    assert_eq!(lookup.request.partition, Partition::Scoped(PARTITION));
    assert_eq!(lookup.public, None);
    let key = lookup.request;
    let answer = LookupResult::new(
        store
            .read(key.partition, &key.key, UnixTime(WALL))
            .unwrap()
            .map(Snapshot::new),
        store.partition_epoch(key.partition).unwrap(),
        store.site_epoch().unwrap(),
    );
    let actions = engine.handle(now(1), handle, Event::CacheResult(answer));
    let [Action::SendHttpRequest(spec), Action::ScheduleTimer(_)] = actions.as_slice() else {
        panic!("{actions:?}");
    };
    assert_eq!(spec.fields, inputs.request_fields);
    assert!(!spec.fallback);
    let id = spec.request;

    let mut head = ResponseMeta::new(
        id,
        inputs.status,
        inputs.response_fields.clone(),
        inputs.final_url.clone(),
    );
    head.redirected = inputs.redirected;
    head.fields_visible = inputs.fields_visible;
    head.credentials = match inputs.credentials {
        Some(true) => Credentials::Present,
        Some(false) => Credentials::Absent,
        None => Credentials::Unknown,
    };
    let after_head = engine.handle(now(2), handle, Event::HttpResponseHead(head));
    assert!(
        after_head
            .iter()
            .all(|a| matches!(a, Action::ScheduleTimer(_))),
        "{after_head:?}"
    );
    let (first, rest) = inputs.body.split_at(inputs.body.len() / 2);
    for part in [first, rest] {
        let chunk = BodyChunk::new(id, part.to_vec());
        assert_eq!(
            engine.handle(now(3), handle, Event::HttpBodyChunk(chunk)),
            Vec::new()
        );
    }
    let actions = engine.handle(now(4), handle, Event::HttpCompleted(id));
    let shown: Vec<_> = actions
        .iter()
        .filter_map(|a| match a {
            Action::LoadDocument(doc) => Some(doc.body.as_slice().to_vec()),
            _ => None,
        })
        .collect();
    assert_eq!(shown, vec![inputs.body.clone()], "the network bytes");
    let results: Vec<_> = actions
        .iter()
        .filter_map(|a| match a {
            Action::Result(result) => Some(result.outcome),
            _ => None,
        })
        .collect();
    assert_eq!(results, vec![Outcome::FirstLoad]);
    assert_eq!(actions.last(), Some(&Action::SessionClosed));
    let mut commits = 0;
    for action in &actions {
        if let Action::CommitCache(txn) = action {
            let outcome = store.apply(txn.clone().into_transaction()).unwrap();
            assert!(matches!(outcome, TxnOutcome::Applied { .. }), "{outcome:?}");
            commits += 1;
        }
    }
    assert_eq!(commits, 1);
    assert_no_action(&mut engine, handle);

    // The second navigation reads the stored snapshot.
    let (_, actions) = engine.open(now(10), request(&inputs.url));
    let [Action::CacheLookup(lookup), Action::ScheduleTimer(_)] = actions.as_slice() else {
        panic!("{actions:?}");
    };
    assert_eq!(lookup.request, key);
    assert!(
        store
            .read(key.partition, &key.key, UnixTime(WALL))
            .unwrap()
            .is_some()
    );
}

/// A first visit of `FX-RQ-C05-TYPE-UPPERCASE` stores its page in `store`;
/// then a navigation to the same URL with the nonce of
/// `FX-RQ-C08-SCRIPT` gets a delta with a script (`PATCH_CONTENT_REJECTED`).
/// The actions of the end of that response.
#[test]
fn core_session_flow_rqp_rejected_delta_content_emits_the_metric() {
    let first = client_inputs(client_fixture("FX-RQ-C05-TYPE-UPPERCASE").unwrap()).unwrap();
    let script = client_inputs(client_fixture("FX-RQ-C08-SCRIPT").unwrap()).unwrap();
    assert_eq!(first.url, script.url, "one cache key");
    let mut config = EngineConfig::default();
    config.protocols.rqp_allowlist = first.allowlist.clone();
    let mut engine = Engine::new(config).unwrap();
    let mut store = FakeStore::new();
    store.recover(UnixTime(WALL)).unwrap();

    let navigate = |engine: &mut Engine,
                    store: &mut FakeStore,
                    inputs: &rivqen_testkit::rqp_client::ClientInputs,
                    mono: u64| {
        let mut open = request(&inputs.url);
        open.nonce = Some(inputs.nonce.0);
        let (handle, actions) = engine.open(now(mono), open);
        let [Action::CacheLookup(lookup), Action::ScheduleTimer(_)] = actions.as_slice() else {
            panic!("{actions:?}");
        };
        let key = lookup.request;
        let answer = LookupResult::new(
            store
                .read(key.partition, &key.key, UnixTime(WALL))
                .unwrap()
                .map(Snapshot::new),
            store.partition_epoch(key.partition).unwrap(),
            store.site_epoch().unwrap(),
        );
        let actions = engine.handle(now(mono + 1), handle, Event::CacheResult(answer));
        let Some(Action::SendHttpRequest(spec)) = actions.first() else {
            panic!("{actions:?}");
        };
        let id = spec.request;
        let mut head = ResponseMeta::new(
            id,
            inputs.status,
            inputs.response_fields.clone(),
            inputs.final_url.clone(),
        );
        head.fields_visible = true;
        head.credentials = Credentials::Absent;
        engine.handle(now(mono + 2), handle, Event::HttpResponseHead(head));
        let chunk = BodyChunk::new(id, inputs.body.clone());
        engine.handle(now(mono + 3), handle, Event::HttpBodyChunk(chunk));
        let actions = engine.handle(now(mono + 4), handle, Event::HttpCompleted(id));
        for action in &actions {
            if let Action::CommitCache(txn) = action {
                store.apply(txn.clone().into_transaction()).unwrap();
            }
        }
        actions
    };
    navigate(&mut engine, &mut store, &first, 0);
    let actions = navigate(&mut engine, &mut store, &script, 100);
    let metrics: Vec<_> = actions
        .iter()
        .filter_map(|a| match a {
            Action::EmitMetric(metric) => Some(metric.code),
            _ => None,
        })
        .collect();
    assert_eq!(
        metrics,
        vec![rivqen_model::error::ErrorCode::PatchContentRejected],
        "{actions:?}"
    );
}

/// One navigation of `inputs` through the facade with the entry of `store`
/// at the lookup; `damage` changes the page of that entry first, so that it
/// does not read back as S. The outcomes of the results, after every write
/// of the navigation went to `store`.
fn navigate_over_store(
    engine: &mut Engine,
    store: &mut FakeStore,
    inputs: &rivqen_testkit::rqp_client::ClientInputs,
    mono: u64,
    damage: bool,
) -> Vec<Outcome> {
    let mut open = request(&inputs.url);
    open.nonce = Some(inputs.nonce.0);
    let (handle, actions) = engine.open(now(mono), open);
    let [Action::CacheLookup(lookup), Action::ScheduleTimer(_)] = actions.as_slice() else {
        panic!("{actions:?}");
    };
    let key = lookup.request;
    let mut entry = store.read(key.partition, &key.key, UnixTime(WALL)).unwrap();
    if damage {
        let entry = entry.as_mut().expect("an entry to damage");
        let mut page = entry.body.page.as_slice().to_vec();
        page.extend_from_slice(b"<!-- changed -->");
        entry.body.page = rivqen_model::safe::PageBytes::new(page);
    }
    let answer = LookupResult::new(
        entry.map(Snapshot::new),
        store.partition_epoch(key.partition).unwrap(),
        store.site_epoch().unwrap(),
    );
    let actions = engine.handle(now(mono + 1), handle, Event::CacheResult(answer));
    let Some(Action::SendHttpRequest(spec)) = actions.first() else {
        panic!("{actions:?}");
    };
    let id = spec.request;
    let mut head = ResponseMeta::new(
        id,
        inputs.status,
        inputs.response_fields.clone(),
        inputs.final_url.clone(),
    );
    head.fields_visible = true;
    head.credentials = Credentials::Absent;
    engine.handle(now(mono + 2), handle, Event::HttpResponseHead(head));
    let chunk = BodyChunk::new(id, inputs.body.clone());
    engine.handle(now(mono + 3), handle, Event::HttpBodyChunk(chunk));
    let actions = engine.handle(now(mono + 4), handle, Event::HttpCompleted(id));
    assert_eq!(actions.last(), Some(&Action::SessionClosed), "{actions:?}");
    let mut outcomes = Vec::new();
    for action in &actions {
        match action {
            Action::CommitCache(txn) => {
                let outcome = store.apply(txn.clone().into_transaction()).unwrap();
                assert!(matches!(outcome, TxnOutcome::Applied { .. }), "{outcome:?}");
            }
            Action::Result(result) => outcomes.push(result.outcome),
            _ => {}
        }
    }
    outcomes
}

#[test]
fn core_session_rqp_template_changed_needs_usable_s() {
    // DL-238 CR-3: a full document is `TemplateChanged` only when the
    // opening lookup gave an S that reads back; an entry that does not read
    // back is not S, so the full document is a `FirstLoad`.
    let inputs = client_inputs(client_fixture("FX-RQ-C05-TYPE-UPPERCASE").unwrap()).unwrap();
    let mut config = EngineConfig::default();
    config.protocols.rqp_allowlist = inputs.allowlist.clone();
    let mut engine = Engine::new(config).unwrap();
    let mut store = FakeStore::new();
    store.recover(UnixTime(WALL)).unwrap();

    let first = navigate_over_store(&mut engine, &mut store, &inputs, 0, false);
    assert_eq!(first, [Outcome::FirstLoad], "no entry");
    let damaged = navigate_over_store(&mut engine, &mut store, &inputs, 100, true);
    assert_eq!(damaged, [Outcome::FirstLoad], "an entry that is not S");
    let over_s = navigate_over_store(&mut engine, &mut store, &inputs, 200, false);
    assert_eq!(over_s, [Outcome::TemplateChanged], "a usable S");
}

/// Opens an RQP session for `url` and answers its lookup with nothing
/// found: the handle and the id of its request.
fn open_and_send(engine: &mut Engine, url: &str) -> (SessionHandle, RequestId) {
    let (handle, _) = engine.open(now(0), request(url));
    let answer = LookupResult::new(
        None,
        rivqen_cache::txn::Epoch(0),
        rivqen_cache::txn::Epoch(0),
    );
    let actions = engine.handle(now(1), handle, Event::CacheResult(answer));
    let Some(Action::SendHttpRequest(spec)) = actions.first() else {
        panic!("{actions:?}");
    };
    (handle, spec.request)
}

/// The HTTP events of the request `request`.
fn http_events(request: RequestId) -> Vec<Event> {
    vec![
        Event::HttpResponseHead(ResponseMeta::new(request, 200, Vec::new(), URL.to_owned())),
        Event::HttpBodyChunk(BodyChunk::new(request, b"<p>".to_vec())),
        Event::HttpCompleted(request),
        Event::HttpFailed(HttpFailure::new(request, HttpFailureKind::Read)),
    ]
}

/// The failure of the request `request` of `handle` ends the session with
/// a normal load (FSM-06): the id reaches the session.
fn assert_own_id_reaches_the_session(engine: &mut Engine, handle: SessionHandle, id: RequestId) {
    let failure = HttpFailure::new(id, HttpFailureKind::Connection);
    let actions = engine.handle(now(3), handle, Event::HttpFailed(failure));
    assert_eq!(shape(&actions).first(), Some(&load(URL)), "{actions:?}");
    assert_eq!(actions.last(), Some(&Action::SessionClosed));
}

#[test]
fn core_session_handle_request_ids_two_sessions_get_different_ids() {
    // Data model section 1, DL-238 M-2: one counter for the engine.
    let mut engine = rqp_engine();
    let (_, first) = open_and_send(&mut engine, URL);
    let (_, second) = open_and_send(&mut engine, "https://shop.example.com/other");
    assert_ne!(first, second);
}

#[test]
fn core_session_handle_request_ids_event_with_the_id_of_another_session_gives_no_action() {
    let mut engine = rqp_engine();
    let (mine, my_id) = open_and_send(&mut engine, URL);
    let (theirs, their_id) = open_and_send(&mut engine, "https://shop.example.com/other");
    for event in http_events(their_id) {
        let what = format!("{event:?}");
        assert_eq!(engine.handle(now(2), mine, event), Vec::new(), "{what}");
    }
    for event in http_events(my_id) {
        let what = format!("{event:?}");
        assert_eq!(engine.handle(now(2), theirs, event), Vec::new(), "{what}");
    }
    assert_own_id_reaches_the_session(&mut engine, mine, my_id);
}

#[test]
fn core_session_handle_request_ids_unknown_id_gives_no_action() {
    let mut engine = rqp_engine();
    let (handle, id) = open_and_send(&mut engine, URL);
    for unknown in [
        RequestId::new(id.get().wrapping_add(1)),
        RequestId::new(u64::MAX),
    ] {
        for event in http_events(unknown) {
            let what = format!("{event:?}");
            assert_eq!(engine.handle(now(2), handle, event), Vec::new(), "{what}");
        }
    }
    assert_own_id_reaches_the_session(&mut engine, handle, id);
}

/// The actions of the session `handle` in the stop of
/// `on_partition_changed`.
fn stop_by_call(engine: &mut Engine, handle: SessionHandle) -> Vec<Action> {
    let stopped = engine.on_partition_changed(now(2), PARTITION);
    stopped
        .into_iter()
        .find(|(h, _)| *h == handle)
        .map(|(_, actions)| actions)
        .expect("the session stops")
}

#[test]
fn core_session_partition_event_stops_an_rqp_session_as_a_partition_change() {
    // DL-238 L-1, CR-2: the stop, not the cancel: the normal load (nothing
    // was delivered), the result with AUTH_PARTITION_CHANGED, the close; no
    // revoke (that stays with `on_partition_changed`).
    for sent in [false, true] {
        let mut by_event = rqp_engine();
        let mut by_call = rqp_engine();
        let (one, two) = if sent {
            (
                open_and_send(&mut by_event, URL).0,
                open_and_send(&mut by_call, URL).0,
            )
        } else {
            (
                by_event.open(now(0), request(URL)).0,
                by_call.open(now(0), request(URL)).0,
            )
        };
        let actions = by_event.handle(now(2), one, Event::PartitionChanged);
        assert_eq!(actions, stop_by_call(&mut by_call, two), "sent={sent}");
        let [
            Action::LoadNormally(LoadUrl { url, .. }),
            Action::Result(result),
            Action::SessionClosed,
        ] = actions.as_slice()
        else {
            panic!("{actions:?}");
        };
        assert_eq!(url, URL);
        assert_eq!(
            result.error,
            Some(rivqen_model::error::ErrorCode::AuthPartitionChanged)
        );
        let Outcome::Fallback(reason) = result.outcome else {
            panic!("{result:?}");
        };
        assert_eq!(
            reason.code,
            Some(rivqen_model::error::ErrorCode::AuthPartitionChanged)
        );
        assert_no_action(&mut by_event, one);
    }
}

#[test]
fn core_session_partition_event_stops_only_its_session() {
    let mut engine = rqp_engine();
    let (mine, _) = open_and_send(&mut engine, URL);
    let (theirs, their_id) = open_and_send(&mut engine, "https://shop.example.com/other");
    let actions = engine.handle(now(2), mine, Event::PartitionChanged);
    assert_eq!(actions.last(), Some(&Action::SessionClosed));
    assert!(
        !actions.iter().any(|a| matches!(a, Action::CommitCache(_))),
        "{actions:?}"
    );
    let failure = HttpFailure::new(their_id, HttpFailureKind::Connection);
    let goes_on = engine.handle(now(3), theirs, Event::HttpFailed(failure));
    assert_eq!(
        shape(&goes_on).first(),
        Some(&load("https://shop.example.com/other"))
    );
}

// --- reload (FSM-01, H-177, DL-063) and memory pressure (DL-238 L-3) ---

/// The actions without the timers.
fn without_timers(actions: &[Action]) -> Vec<Action> {
    actions
        .iter()
        .filter(|a| !matches!(a, Action::ScheduleTimer(_)))
        .cloned()
        .collect()
}

#[test]
fn core_reload_rqp_keeps_the_id_and_opens_a_new_navigation() {
    let mut engine = rqp_engine();
    let mut open = request(URL);
    open.nonce = Some([1; 16]);
    let (handle, opened) = engine.open(now(0), open);
    let (next, actions) = engine.reload(now(5), handle, Some([2; 16]), true);
    assert_eq!(next.id(), handle.id(), "the id stays");
    assert_eq!(next.generation(), handle.generation() + 1);
    // Only the open of the new navigation: the same lookup, its deadline;
    // no result, no close of the old one.
    let [Action::CacheLookup(lookup), Action::ScheduleTimer(_)] = actions.as_slice() else {
        panic!("{actions:?}");
    };
    assert_eq!(Some(&Action::CacheLookup(*lookup)), opened.first());
    // The old handle reaches nothing.
    assert_no_action(&mut engine, handle);
    assert_eq!(
        engine.reload(now(6), handle, None, true),
        (handle, Vec::new())
    );
    // The new one goes on: the lookup answer sends the request.
    let answer = LookupResult::new(
        None,
        rivqen_cache::txn::Epoch(0),
        rivqen_cache::txn::Epoch(0),
    );
    let actions = engine.handle(now(6), next, Event::CacheResult(answer));
    assert!(
        matches!(actions.first(), Some(Action::SendHttpRequest(_))),
        "{actions:?}"
    );
}

#[test]
fn core_reload_rqp_old_request_ids_reach_nothing() {
    let mut engine = rqp_engine();
    let (handle, old_id) = open_and_send(&mut engine, URL);
    let (next, _) = engine.reload(now(2), handle, Some([3; 16]), true);
    for event in http_events(old_id) {
        let what = format!("{event:?}");
        assert_eq!(engine.handle(now(2), next, event), Vec::new(), "{what}");
    }
    let answer = LookupResult::new(
        None,
        rivqen_cache::txn::Epoch(0),
        rivqen_cache::txn::Epoch(0),
    );
    let actions = engine.handle(now(3), next, Event::CacheResult(answer));
    let Some(Action::SendHttpRequest(spec)) = actions.first() else {
        panic!("{actions:?}");
    };
    assert_ne!(spec.request, old_id, "a new request id");
    assert_own_id_reaches_the_session(&mut engine, next, spec.request);
}

#[test]
fn core_reload_rqp_twice_gives_later_generations() {
    let mut engine = rqp_engine();
    let (mut handle, _) = engine.open(now(0), request(URL));
    for round in 1..=5_u32 {
        let (next, actions) = engine.reload(now(u64::from(round)), handle, None, true);
        assert_eq!(next.generation(), round);
        assert_eq!(without_timers(&actions).len(), 1, "{actions:?}");
        handle = next;
    }
    assert_eq!(
        engine.cancel(now(9), handle).last(),
        Some(&Action::SessionClosed)
    );
}

#[test]
fn core_reload_closed_or_sessionless_handle_gives_no_action() {
    let mut engine = rqp_engine();
    // A navigation with no protocol: the handle names no session.
    let (none, _) = engine.open(now(0), request("https://other.example.com/catalog"));
    assert_eq!(
        engine.reload(now(1), none, Some([1; 16]), true),
        (none, Vec::new())
    );
    // A cancelled RQP session.
    let (cancelled, _) = engine.open(now(0), request(URL));
    engine.cancel(now(1), cancelled);
    assert_eq!(
        engine.reload(now(2), cancelled, None, true),
        (cancelled, Vec::new())
    );
    // An RQP session that the partition event stopped.
    let (stopped, _) = engine.open(now(0), request(URL));
    let actions = engine.handle(now(1), stopped, Event::PartitionChanged);
    assert_eq!(actions.last(), Some(&Action::SessionClosed));
    assert_eq!(
        engine.reload(now(2), stopped, None, true),
        (stopped, Vec::new())
    );
}

#[test]
fn core_memory_pressure_stops_buffering_rqp_sessions_in_handle_order() {
    let mut engine = rqp_engine();
    let (first, first_id) = open_and_send(&mut engine, URL);
    let (waiting, _) = engine.open(now(0), request(URL));
    let (third, _) = open_and_send(&mut engine, URL);
    assert!(first.id() < waiting.id() && waiting.id() < third.id());
    assert_eq!(
        engine.on_memory_pressure(now(2), PressureLevel::Moderate),
        Vec::new(),
        "Moderate stops none"
    );
    let groups = engine.on_memory_pressure(now(2), PressureLevel::Critical);
    let handles: Vec<SessionHandle> = groups.iter().map(|(h, _)| *h).collect();
    assert_eq!(handles, [first, third], "the buffering ones, in order");
    let code = Some(rivqen_model::error::ErrorCode::MemoryBudgetExceeded);
    for (_, actions) in &groups {
        let [
            Action::LoadNormally(load),
            Action::Result(result),
            Action::SessionClosed,
        ] = actions.as_slice()
        else {
            panic!("{actions:?}");
        };
        assert_eq!(load.url, URL);
        assert_eq!(result.error, code);
        assert!(
            matches!(result.outcome, Outcome::Fallback(reason) if reason.code == code),
            "{result:?}"
        );
    }
    // The stopped sessions are gone; the one that waits for its lookup
    // goes on.
    for event in http_events(first_id) {
        assert_eq!(engine.handle(now(3), first, event), Vec::new());
    }
    assert_eq!(engine.cancel(now(3), third), Vec::new());
    let answer = LookupResult::new(
        None,
        rivqen_cache::txn::Epoch(0),
        rivqen_cache::txn::Epoch(0),
    );
    let actions = engine.handle(now(3), waiting, Event::CacheResult(answer));
    assert!(matches!(actions.first(), Some(Action::SendHttpRequest(_))));
    // Now it buffers too.
    let groups = engine.on_memory_pressure(now(4), PressureLevel::Critical);
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].0, waiting);
}

// --- a failed cache read (H-179, DL-266) ---

/// The actions of a first visit of `FX-RQ-C24-PUBLIC-NO-CREDENTIALS` whose
/// lookup gets `CacheFailed`: the actions of the failed read, and the
/// actions of the end of the body.
fn first_visit_after_a_failed_read() -> (Vec<Action>, Vec<Action>) {
    let fixture = client_fixture("FX-RQ-C24-PUBLIC-NO-CREDENTIALS").unwrap();
    let inputs = client_inputs(fixture).unwrap();
    let mut config = EngineConfig::default();
    config.protocols.rqp_allowlist.clone_from(&inputs.allowlist);
    config.protocols.build = Some(if inputs.debug_build {
        Build::Debug
    } else {
        Build::Release
    });
    config.protocols.allow_http = inputs.allow_http;
    let mut engine = Engine::new(config).unwrap();
    let mut open = request(&inputs.url);
    open.nonce = Some(inputs.nonce.0);
    let (handle, _) = engine.open(now(0), open);
    let failed = engine.handle(now(1), handle, Event::CacheFailed);
    let [Action::SendHttpRequest(spec), Action::ScheduleTimer(_)] = failed.as_slice() else {
        panic!("{failed:?}");
    };
    assert_eq!(
        spec.fields, inputs.request_fields,
        "a miss of an empty store"
    );
    let id = spec.request;
    // DL-266: a late lookup answer changes nothing.
    let late = LookupResult::new(
        None,
        rivqen_cache::txn::Epoch(9),
        rivqen_cache::txn::Epoch(9),
    );
    assert_eq!(
        engine.handle(now(1), handle, Event::CacheResult(late)),
        Vec::new()
    );
    let mut head = ResponseMeta::new(
        id,
        inputs.status,
        inputs.response_fields.clone(),
        inputs.final_url.clone(),
    );
    head.redirected = inputs.redirected;
    head.fields_visible = inputs.fields_visible;
    head.credentials = match inputs.credentials {
        Some(true) => Credentials::Present,
        Some(false) => Credentials::Absent,
        None => Credentials::Unknown,
    };
    engine.handle(now(2), handle, Event::HttpResponseHead(head));
    let chunk = BodyChunk::new(id, inputs.body.clone());
    engine.handle(now(3), handle, Event::HttpBodyChunk(chunk));
    let end = engine.handle(now(4), handle, Event::HttpCompleted(id));
    (failed, end)
}

#[test]
fn core_session_cache_failed_rqp_goes_to_the_network_at_once() {
    let (failed, _) = first_visit_after_a_failed_read();
    let [Action::SendHttpRequest(spec), Action::ScheduleTimer(_)] = failed.as_slice() else {
        panic!("{failed:?}");
    };
    assert!(!spec.fallback);
}

#[test]
fn core_session_cache_failed_rqp_shows_the_page_and_writes_nothing() {
    let (_, end) = first_visit_after_a_failed_read();
    assert!(
        end.iter().any(|a| matches!(a, Action::LoadDocument(_))),
        "{end:?}"
    );
    assert!(
        !end.iter().any(|a| matches!(a, Action::CommitCache(_))),
        "no write: {end:?}"
    );
    assert!(
        end.iter()
            .any(|a| matches!(a, Action::Result(r) if r.outcome == Outcome::FirstLoad)),
        "{end:?}"
    );
    assert_eq!(end.last(), Some(&Action::SessionClosed));
}

#[test]
fn core_session_cache_failed_old_generation_or_closed_handle_gives_no_action() {
    let mut engine = rqp_engine();
    let (handle, _) = engine.open(now(0), request(URL));
    let (next, _) = engine.reload(now(1), handle, None, true);
    assert_eq!(
        engine.handle(now(2), handle, Event::CacheFailed),
        Vec::new()
    );
    let actions = engine.handle(now(2), next, Event::CacheFailed);
    assert!(
        matches!(actions.first(), Some(Action::SendHttpRequest(_))),
        "{actions:?}"
    );
    engine.cancel(now(3), next);
    assert_eq!(engine.handle(now(4), next, Event::CacheFailed), Vec::new());
    // A navigation with no session.
    let (none, _) = engine.open(now(5), request("https://other.example.com/catalog"));
    assert_eq!(engine.handle(now(5), none, Event::CacheFailed), Vec::new());
}
