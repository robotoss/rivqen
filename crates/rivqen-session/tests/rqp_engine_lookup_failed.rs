// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! A failed cache read of an RQP session (`RqpInput::LookupFailed`, H-179,
//! DL-266) through the public API of `rqp::engine` (WP-09 S2 FX-04 to
//! FX-06): the request goes at once as a miss, the session stores no data,
//! and a later lookup answer gives no effect.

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
use rivqen_cache::txn::{Epoch, Expect, TxnOp};
use rivqen_model::http::FieldLine;
use rivqen_session::rqp::engine::{RqpEffect, RqpEngine, RqpInput, RqpLookup};
use rivqen_session::rqp::types::RqpOutcome;
use rqp_engine_support::{
    HEAD_MS, at, engine_config, entry_of, lookup, open_with, respond, results, sends, shown, writes,
};
use rqp_navigation_support::{P, URL, body, config, fields, nonce_of, snapshot};

/// A full document that the client stores.
const STORED: &str = "FX-RQ-C05-TYPE-UPPERCASE";
/// A delta that passes every check; its S is the base of the delta offer.
const DELTA: &str = "FX-RQ-C32-NONCE-ACCEPTED";

/// An engine with one session to [`URL`] with the nonce of [`DELTA`].
fn opened() -> (RqpEngine, rivqen_session::common::SessionId) {
    let mut engine = RqpEngine::new(engine_config(config()));
    let (id, _) = engine.open(at(0), open_with(URL, Some(nonce_of(DELTA))));
    (engine, id)
}

/// The lookup answer with the S of [`DELTA`] and the epochs `epoch`.
fn with_s(epoch: u64) -> RqpInput {
    let entry = entry_of(&snapshot(DELTA, Partition::Scoped(P)), &[]);
    RqpInput::Lookup(Box::new(RqpLookup {
        request: Some(entry),
        public: None,
        request_epoch: Epoch(epoch),
        public_epoch: Epoch(epoch),
        site_epoch: Epoch(epoch),
    }))
}

#[test]
fn rqp_engine_lookup_failed_sends_the_request_at_once_as_a_miss() {
    let (mut engine, id) = opened();
    let effects = engine.handle(at(3), id, RqpInput::LookupFailed);
    let [RqpEffect::Send(request), RqpEffect::ScheduleTimer(at_)] = effects.as_slice() else {
        panic!("{effects:?}");
    };
    assert!(!request.fallback);
    assert_eq!(at_.0, 3 + HEAD_MS, "the head deadline of the send");
    // The same request as a lookup that found nothing: no validators and
    // no delta offer.
    let (mut miss, miss_id) = opened();
    let missed = miss.handle(at(3), miss_id, lookup(None, None));
    assert_eq!(effects, missed);
}

#[test]
fn rqp_engine_lookup_failed_keeps_removal_for_invalid_page_fields() {
    let (mut engine, id) = opened();
    engine.handle(at(0), id, RqpInput::LookupFailed);
    let mut head = fields(STORED);
    head.push(FieldLine::new("bad name", "invalid"));
    let effects = respond(&mut engine, id, 1, 0, 200, &head, &body(STORED));
    let transactions = writes(&effects);
    assert_eq!(transactions.len(), 1, "{effects:?}");
    assert!(matches!(transactions[0].op, TxnOp::Remove { .. }));
    assert_eq!(transactions[0].pre.entry, Expect::Absent);
}

#[test]
fn rqp_engine_lookup_failed_blocks_storage_of_a_full_document() {
    let (mut engine, id) = opened();
    engine.handle(at(0), id, RqpInput::LookupFailed);
    let effects = respond(&mut engine, id, 1, 0, 200, &fields(STORED), &body(STORED));
    assert_eq!(shown(&effects), Some(body(STORED).as_slice()), "F is shown");
    assert!(writes(&effects).is_empty(), "no write: {effects:?}");
    assert_eq!(results(&effects), [(RqpOutcome::Stored, None)]);
    assert_eq!(effects.last(), Some(&RqpEffect::Closed));
    // The same response after a miss writes.
    let (mut miss, miss_id) = opened();
    miss.handle(at(0), miss_id, lookup(None, None));
    let effects = respond(
        &mut miss,
        miss_id,
        1,
        0,
        200,
        &fields(STORED),
        &body(STORED),
    );
    assert_eq!(writes(&effects).len(), 1, "{effects:?}");
}

#[test]
fn rqp_engine_lookup_failed_later_lookup_answer_gives_no_effect() {
    // DL-266: the opening has no epochs; a late answer, also with S or with
    // other epochs, changes nothing (a normal session would stop).
    let (mut engine, id) = opened();
    engine.handle(at(0), id, RqpInput::LookupFailed);
    for epoch in [0, 7] {
        assert_eq!(engine.handle(at(1), id, with_s(epoch)), []);
    }
    assert!(
        engine.is_buffering(id),
        "the session still waits for the network"
    );
    // A normal session stops at a later lookup with other epochs.
    let (mut normal, normal_id) = opened();
    normal.handle(at(0), normal_id, lookup(None, None));
    let effects = normal.handle(at(1), normal_id, with_s(99));
    assert_eq!(effects.last(), Some(&RqpEffect::Closed), "{effects:?}");
}

#[test]
fn rqp_engine_lookup_failed_after_the_answer_gives_no_effect() {
    let (mut engine, id) = opened();
    let sent = engine.handle(at(0), id, with_s(1));
    assert_eq!(sends(&sent).len(), 1);
    assert_eq!(engine.handle(at(1), id, RqpInput::LookupFailed), []);
    // The write stays on: the session writes its decision.
    let effects = respond(&mut engine, id, 2, 0, 200, &fields(STORED), &body(STORED));
    assert_eq!(writes(&effects).len(), 1, "{effects:?}");
}

#[test]
fn rqp_engine_lookup_failed_of_an_unknown_or_closed_session_gives_no_effect() {
    let (mut engine, id) = opened();
    engine.handle(at(0), id, RqpInput::Destroy);
    assert_eq!(engine.handle(at(1), id, RqpInput::LookupFailed), []);
    assert_eq!(
        engine.handle(
            at(1),
            rivqen_session::common::SessionId(99),
            RqpInput::LookupFailed
        ),
        []
    );
}

#[test]
fn rqp_engine_lookup_failed_reload_writes_again() {
    // The write switch belongs to the session: the new session of a reload
    // has it on.
    let (mut engine, id) = opened();
    engine.handle(at(0), id, RqpInput::LookupFailed);
    let (new, _) = engine.reload(at(1), id, None).unwrap();
    engine.handle(at(1), new, lookup(None, None));
    let effects = respond(&mut engine, new, 2, 0, 200, &fields(STORED), &body(STORED));
    assert_eq!(writes(&effects).len(), 1, "{effects:?}");
}

#[test]
fn rqp_engine_lookup_failed_debug_text() {
    assert_eq!(format!("{:?}", RqpInput::LookupFailed), "LookupFailed");
}
