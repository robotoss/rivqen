// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! The page fields of an RQP document through the facade (WP-09 S1,
//! H-169): `LoadDocument` of F has the filtered fields of its response
//! (the filter of CL-21 without `Content-Type`), the store keeps them, and
//! a later `304` gives S with the stored fields updated by name. A stored
//! CSP repeats its nonce when the `304` has no CSP, as an HTTP cache does.
//! A `304` with a line that is not a valid field line gives no document and
//! removes S (DL-257).
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects
)]

use rivqen_cache::driver::StorageDriver;
use rivqen_cache::partition::Credentials;
use rivqen_cache::txn::TxnOutcome;
use rivqen_core::action::{Action, Document, Outcome};
use rivqen_core::config::{Engine, EngineConfig};
use rivqen_core::event::{BodyChunk, Event, LookupResult, ResponseMeta, Snapshot};
use rivqen_core::session::{Now, OpenRequest};
use rivqen_model::http::FieldLine;
use rivqen_model::ids::PartitionId;
use rivqen_model::safe::Secret;
use rivqen_model::time::{Instant, UnixTime};
use rivqen_testkit::rqp_client::{ClientInputs, client_fixture, client_inputs};
use rivqen_testkit::store::FakeStore;

const PARTITION: PartitionId = PartitionId::from_bytes([7; 32]);
const WALL: u64 = 1_800_000_000;
/// A full document that the client stores.
const STORED: &str = "FX-RQ-C05-TYPE-UPPERCASE";
const FIRST_CSP: &str = "script-src 'nonce-Zmlyc3Q'";
const NEW_CSP: &str = "script-src 'nonce-bmV3'";

fn now(mono: u64) -> Now {
    Now {
        mono: Instant(mono),
        wall: UnixTime(WALL + mono / 1000),
    }
}

fn line(name: &str, value: &str) -> FieldLine {
    FieldLine::new(name, value)
}

fn pairs(fields: &[FieldLine]) -> Vec<(&str, &str)> {
    fields
        .iter()
        .map(|l| (l.name.as_str(), l.value.as_str()))
        .collect()
}

fn engine(inputs: &ClientInputs) -> Engine {
    let mut config = EngineConfig::default();
    config.protocols.rqp_allowlist.clone_from(&inputs.allowlist);
    Engine::new(config).unwrap()
}

fn store() -> FakeStore {
    let mut store = FakeStore::new();
    store.recover(UnixTime(WALL)).unwrap();
    store
}

/// One navigation to the URL of `inputs` with the entry of `store` at the
/// lookup and the response `status`, `fields`, `body`. Every write goes to
/// `store`. The documents and the outcomes of the navigation, and the page
/// fields of the entry in `store` after it (`None`: no entry).
fn navigate(
    engine: &mut Engine,
    store: &mut FakeStore,
    inputs: &ClientInputs,
    mono: u64,
    status: u16,
    fields: Vec<FieldLine>,
    body: &[u8],
) -> (Vec<Document>, Vec<Outcome>, Option<Vec<FieldLine>>) {
    let mut open = OpenRequest::new(inputs.url.clone(), PARTITION, Secret::new([1; 32]));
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
    let mut head = ResponseMeta::new(id, status, fields, inputs.url.clone());
    head.fields_visible = true;
    head.credentials = Credentials::Absent;
    engine.handle(now(mono + 2), handle, Event::HttpResponseHead(head));
    if !body.is_empty() {
        let chunk = BodyChunk::new(id, body.to_vec());
        engine.handle(now(mono + 3), handle, Event::HttpBodyChunk(chunk));
    }
    let actions = engine.handle(now(mono + 4), handle, Event::HttpCompleted(id));
    assert_eq!(actions.last(), Some(&Action::SessionClosed), "{actions:?}");
    let (mut documents, mut outcomes) = (Vec::new(), Vec::new());
    for action in actions {
        match action {
            Action::CommitCache(txn) => {
                let outcome = store.apply(txn.into_transaction()).unwrap();
                assert!(matches!(outcome, TxnOutcome::Applied { .. }), "{outcome:?}");
            }
            Action::LoadDocument(document) => documents.push(document),
            Action::Result(result) => outcomes.push(result.outcome),
            _ => {}
        }
    }
    let stored = store
        .read(key.partition, &key.key, UnixTime(WALL))
        .unwrap()
        .map(|entry| entry.body.fields);
    (documents, outcomes, stored)
}

/// The `If-None-Match` value of the next request: the strong tag of S.
fn stored_tag(store: &mut FakeStore, inputs: &ClientInputs) -> String {
    let mut engine = engine(inputs);
    let mut open = OpenRequest::new(inputs.url.clone(), PARTITION, Secret::new([1; 32]));
    open.nonce = Some(inputs.nonce.0);
    let (handle, actions) = engine.open(now(0), open);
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
    let actions = engine.handle(now(1), handle, Event::CacheResult(answer));
    let Some(Action::SendHttpRequest(spec)) = actions.first() else {
        panic!("{actions:?}");
    };
    spec.fields
        .iter()
        .find(|l| l.is("if-none-match"))
        .map(|l| l.value.clone())
        .expect("a request with S")
}

/// The first visit: F with security fields and fields that never go with
/// a document.
fn first_visit(
    engine: &mut Engine,
    store: &mut FakeStore,
    inputs: &ClientInputs,
) -> (Document, Vec<FieldLine>) {
    let mut fields = inputs.response_fields.clone();
    fields.extend([
        line("Content-Security-Policy", FIRST_CSP),
        line("Referrer-Policy", "no-referrer"),
        line("Cross-Origin-Opener-Policy", "same-origin"),
        line("Connection", "x-hop"),
        line("X-Hop", "1"),
    ]);
    let (documents, outcomes, stored) =
        navigate(engine, store, inputs, 0, 200, fields, &inputs.body);
    assert_eq!(outcomes, [Outcome::FirstLoad]);
    let [document] = <[Document; 1]>::try_from(documents).unwrap();
    (document, stored.expect("an entry"))
}

#[test]
fn core_session_rqp_document_fields_full_document_has_the_filtered_fields() {
    let inputs = client_inputs(client_fixture(STORED).unwrap()).unwrap();
    let mut engine = engine(&inputs);
    let mut store = store();
    let (document, stored) = first_visit(&mut engine, &mut store, &inputs);
    assert_eq!(document.body.as_slice(), inputs.body.as_slice());
    let names: Vec<&str> = document.fields.iter().map(|l| l.name.as_str()).collect();
    for name in [
        "content-security-policy",
        "referrer-policy",
        "cross-origin-opener-policy",
    ] {
        assert!(names.contains(&name), "{name}: {names:?}");
    }
    for name in [
        "content-type",
        "connection",
        "x-hop",
        "etag",
        "cache-control",
    ] {
        assert!(!names.contains(&name), "{name}: {names:?}");
    }
    // The store keeps the same lines.
    assert_eq!(stored, document.fields);
    // `Debug` writes the count, not a value.
    let text = format!("{document:?}");
    assert!(!text.contains("nonce-"), "{text}");
}

#[test]
fn core_session_rqp_document_fields_304_updates_the_stored_fields_by_name() {
    let inputs = client_inputs(client_fixture(STORED).unwrap()).unwrap();
    let mut engine = engine(&inputs);
    let mut store = store();
    let (first, _) = first_visit(&mut engine, &mut store, &inputs);
    let tag = stored_tag(&mut store, &inputs);
    let fields = vec![
        line("ETag", &tag),
        line("Content-Security-Policy", NEW_CSP),
        line("Content-Type", "text/plain"),
    ];
    let (documents, outcomes, stored) =
        navigate(&mut engine, &mut store, &inputs, 100, 304, fields, b"");
    assert_eq!(outcomes, [Outcome::CacheHitNotModified]);
    let [document] = <[Document; 1]>::try_from(documents).unwrap();
    let mut want: Vec<FieldLine> = first
        .fields
        .iter()
        .filter(|l| !l.is("content-security-policy"))
        .cloned()
        .collect();
    want.push(line("content-security-policy", NEW_CSP));
    want.sort_by(|a, b| a.name.cmp(&b.name));
    assert_eq!(pairs(&document.fields), pairs(&want));
    assert_eq!(stored, Some(document.fields), "the refresh stores them");
}

#[test]
fn core_session_rqp_document_fields_304_repeats_the_stored_csp_nonce() {
    let inputs = client_inputs(client_fixture(STORED).unwrap()).unwrap();
    let mut engine = engine(&inputs);
    let mut store = store();
    let (first, _) = first_visit(&mut engine, &mut store, &inputs);
    let tag = stored_tag(&mut store, &inputs);
    let (documents, _, _) = navigate(
        &mut engine,
        &mut store,
        &inputs,
        100,
        304,
        vec![line("ETag", &tag)],
        b"",
    );
    let [document] = <[Document; 1]>::try_from(documents).unwrap();
    assert_eq!(document.fields, first.fields);
    assert!(
        document
            .fields
            .contains(&line("content-security-policy", FIRST_CSP))
    );
}

#[test]
fn core_session_rqp_document_fields_304_with_an_invalid_line_loads_normally_and_removes_s() {
    // DL-257: S without the line could be a page without its CSP; the web
    // view loads the URL itself, and the write removes S.
    let inputs = client_inputs(client_fixture(STORED).unwrap()).unwrap();
    let mut engine = engine(&inputs);
    let mut store = store();
    first_visit(&mut engine, &mut store, &inputs);
    let tag = stored_tag(&mut store, &inputs);
    let fields = vec![
        line("ETag", &tag),
        line("Content-Security-Policy", "script-src 'self'\u{1}"),
    ];
    let (documents, outcomes, stored) =
        navigate(&mut engine, &mut store, &inputs, 100, 304, fields, b"");
    assert_eq!(outcomes, [Outcome::CacheHitNotModified]);
    assert!(documents.is_empty(), "{documents:?}");
    assert_eq!(stored, None, "S is removed");
}
