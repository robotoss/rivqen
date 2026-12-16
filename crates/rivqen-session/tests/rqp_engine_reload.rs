// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! The reload of one RQP session (`RqpEngine::reload`, FSM-01, H-177,
//! DL-063) and the memory question of the facade (`RqpEngine::is_buffering`,
//! DL-238 L-3), through the public API of `rqp::engine` (WP-09 S2 T-02).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects
)]

mod rqp_engine_support;
mod rqp_navigation_support;

use rivqen_cache::key::Partition;
use rivqen_model::error::ErrorCode;
use rivqen_model::http::FieldLine;
use rivqen_proto::types::Nonce;
use rivqen_session::common::SessionId;
use rivqen_session::rqp::engine::{RqpEffect, RqpEngine, RqpInput};
use rqp_engine_support::{
    assert_lookup_opened, at, engine_config, entry_of, head, lookup, open_in, open_with, respond,
    sends,
};
use rqp_navigation_support::{P, Q, URL, body, config, fields, nonce, nonce_of, snapshot};

/// A full document that the client stores.
const STORED: &str = "FX-RQ-C05-TYPE-UPPERCASE";
/// A delta that passes every check; its S is the base of the delta offer.
const DELTA: &str = "FX-RQ-C32-NONCE-ACCEPTED";

/// The lookup answer with the S of [`DELTA`] in [`P`].
fn with_s() -> RqpInput {
    lookup(
        Some(entry_of(&snapshot(DELTA, Partition::Scoped(P)), &[])),
        None,
    )
}

/// The request field lines of a session opened with `nonce` that gets the
/// S of [`DELTA`] (a delta offer when the nonce is there).
fn request_fields_of_an_open(nonce: Option<Nonce>) -> Vec<FieldLine> {
    let mut engine = RqpEngine::new(engine_config(config()));
    let (id, _) = engine.open(at(0), open_with(URL, nonce));
    let effects = engine.handle(at(0), id, with_s());
    sends(&effects)[0].fields.clone()
}

/// The request field lines of the session that a reload with `next`
/// opens, after an open with `first` that waited for the network.
fn request_fields_after_a_reload(first: Option<Nonce>, next: Option<Nonce>) -> Vec<FieldLine> {
    let mut engine = RqpEngine::new(engine_config(config()));
    let (id, _) = engine.open(at(0), open_with(URL, first));
    engine.handle(at(0), id, with_s());
    let (new, effects) = engine.reload(at(5), id, next).unwrap();
    assert_lookup_opened(&effects, at(5));
    let effects = engine.handle(at(5), new, with_s());
    sends(&effects)[0].fields.clone()
}

fn has_nonce(fields: &[FieldLine]) -> bool {
    fields.iter().any(|f| f.is(rivqen_proto::fields::RQ_NONCE))
}

#[test]
fn rqp_engine_reload_opens_a_new_session_for_the_same_navigation() {
    let mut engine = RqpEngine::new(engine_config(config()));
    let (id, opened) = engine.open(at(0), open_in(Q, Some(nonce())));
    let (new, effects) = engine.reload(at(7), id, Some(nonce_of(DELTA))).unwrap();
    assert_ne!(new, id, "a new session id");
    assert_lookup_opened(&effects, at(7));
    // The same URL and partition: the same lookup keys.
    assert_eq!(effects[0], opened[0]);
    // The old session is gone: no effect, no second reload.
    assert_eq!(engine.handle(at(8), id, lookup(None, None)), []);
    assert_eq!(engine.reload(at(8), id, None), None);
    assert_eq!(engine.stop(at(8), id, ErrorCode::InternalError), []);
    // The new session goes on.
    let effects = engine.handle(at(8), new, lookup(None, None));
    assert_eq!(sends(&effects).len(), 1, "{effects:?}");
}

#[test]
fn rqp_engine_reload_while_the_network_waits_gives_no_effect_of_the_old_session() {
    let mut engine = RqpEngine::new(engine_config(config()));
    let (id, _) = engine.open(at(0), open_with(URL, Some(nonce())));
    engine.handle(at(0), id, lookup(None, None));
    engine.handle(at(1), id, head(0, 200, &fields(STORED)));
    let (new, effects) = engine.reload(at(2), id, None).unwrap();
    // Only the open of the new session: no result, no close, no write.
    assert_lookup_opened(&effects, at(2));
    // A late answer of the old exchange reaches nothing.
    let late = respond(&mut engine, id, 3, 0, 200, &fields(STORED), &body(STORED));
    assert_eq!(late, []);
    assert!(engine.reload(at(3), new, None).is_some());
}

#[test]
fn rqp_engine_reload_offers_the_new_nonce() {
    let first = nonce();
    let next = nonce_of(DELTA);
    assert_ne!(first, next);
    let fields = request_fields_after_a_reload(Some(first), Some(next));
    assert!(has_nonce(&fields), "a delta offer: {fields:?}");
    assert_eq!(fields, request_fields_of_an_open(Some(next)));
    assert_ne!(fields, request_fields_of_an_open(Some(first)));
}

#[test]
fn rqp_engine_reload_with_the_nonce_of_the_old_session_offers_no_delta() {
    // DL-063: the nonce of an opening is never used again.
    let used = nonce();
    let fields = request_fields_after_a_reload(Some(used), Some(used));
    assert!(!has_nonce(&fields), "{fields:?}");
    assert_eq!(fields, request_fields_of_an_open(None));
    // With no nonce at the reload there is no offer either.
    assert_eq!(
        request_fields_after_a_reload(Some(used), None),
        request_fields_of_an_open(None)
    );
    // An open without a nonce, then a reload with one: the offer.
    assert_eq!(
        request_fields_after_a_reload(None, Some(used)),
        request_fields_of_an_open(Some(used))
    );
}

#[test]
fn rqp_engine_reload_of_an_unknown_or_closed_session_gives_none() {
    let mut engine = RqpEngine::new(engine_config(config()));
    assert_eq!(engine.reload(at(0), SessionId(99), Some(nonce())), None);
    let (id, _) = engine.open(at(0), open_with(URL, Some(nonce())));
    engine.stop(at(1), id, ErrorCode::AuthPartitionChanged);
    assert_eq!(engine.reload(at(2), id, Some(nonce())), None);
    // A session that ended with its decision is closed too.
    let (id, _) = engine.open(at(3), open_with(URL, Some(nonce())));
    engine.handle(at(3), id, lookup(None, None));
    let effects = respond(&mut engine, id, 4, 0, 200, &fields(STORED), &body(STORED));
    assert_eq!(effects.last(), Some(&RqpEffect::Closed));
    assert_eq!(engine.reload(at(5), id, None), None);
}

#[test]
fn rqp_engine_reload_over_the_session_bound_opens_in_the_freed_place() {
    // The old session goes before the new one opens, so a full engine
    // still reloads.
    let mut config = engine_config(config());
    config.max_sessions = 1;
    let mut engine = RqpEngine::new(config);
    let (id, _) = engine.open(at(0), open_with(URL, None));
    let (_, refused) = engine.open(at(0), open_with(URL, None));
    assert_eq!(refused, [RqpEffect::LoadUrl, RqpEffect::Closed]);
    let (_, effects) = engine.reload(at(1), id, None).unwrap();
    assert_lookup_opened(&effects, at(1));
}

#[test]
fn rqp_engine_reload_is_buffering_only_while_the_network_waits() {
    let mut engine = RqpEngine::new(engine_config(config()));
    let (id, _) = engine.open(at(0), open_with(URL, Some(nonce())));
    assert!(!engine.is_buffering(id), "the lookup waits");
    engine.handle(at(0), id, lookup(None, None));
    assert!(engine.is_buffering(id), "the request is sent");
    engine.handle(at(1), id, head(0, 200, &fields(STORED)));
    assert!(engine.is_buffering(id), "the body comes");
    let effects = respond(&mut engine, id, 2, 0, 200, &fields(STORED), &body(STORED));
    assert_eq!(effects.last(), Some(&RqpEffect::Closed));
    assert!(!engine.is_buffering(id), "the session ended");
    assert!(!engine.is_buffering(SessionId(99)), "an unknown session");
}
