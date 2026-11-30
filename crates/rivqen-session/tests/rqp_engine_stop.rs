// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! The public stop of one RQP session (`RqpEngine::stop`, DL-238, DL-246)
//! and the flag `replaced` of the result effect (DL-238 CR-3), through the
//! public API of `rqp::engine` (WP-09 S1 T-03).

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
use rivqen_session::common::SessionId;
use rivqen_session::rqp::engine::{RqpEffect, RqpEngine, RqpInput};
use rivqen_session::rqp::types::RqpOutcome;
use rqp_engine_support::{
    at, chunk, engine_config, entry_of, head, lookup, open_in, open_with, respond, sends, sent,
    shown, writes,
};
use rqp_navigation_support::{
    P, Q, URL, body, config, fields, lines, nonce, nonce_of, public_config, snapshot,
};

/// A full document that the client stores.
const STORED: &str = "FX-RQ-C05-TYPE-UPPERCASE";
/// A `304` without an `ETag` on a scoped S.
const NOT_MODIFIED: &str = "FX-RQ-C22-304-NO-ETAG";
/// A public S and its `304`.
const PUBLIC_304: &str = "FX-RQ-C27-PUBLIC-SNAPSHOT-304";
/// A delta that passes every check.
const DELTA: &str = "FX-RQ-C32-NONCE-ACCEPTED";
/// A delta that fails: the fallback load follows.
const DELTA_ORDER: &str = "FX-RQ-C30-DELTA-ORDER";

/// The effects of a stop with `code` of a session that showed nothing.
fn stopped(code: ErrorCode) -> Vec<RqpEffect> {
    vec![
        RqpEffect::LoadUrl,
        RqpEffect::Result {
            outcome: RqpOutcome::Rejected,
            error: Some(code),
            replaced: false,
        },
        RqpEffect::Closed,
    ]
}

/// After its stop the session gives no effect: every input, a second stop.
fn assert_gone(engine: &mut RqpEngine, id: SessionId) {
    for input in [
        lookup(None, None),
        head(0, 200, &fields(STORED)),
        chunk(0, &body(STORED)),
        RqpInput::BodyEnd {
            exchange: rivqen_session::common::ExchangeId(0),
        },
        RqpInput::Tick,
        RqpInput::Destroy,
    ] {
        assert_eq!(engine.handle(at(1_000_000), id, input), []);
    }
    assert_eq!(engine.stop(at(1_000_000), id, ErrorCode::InternalError), []);
}

// --- each wait state -------------------------------------------------------

#[test]
fn rqp_engine_stop_while_the_lookup_waits() {
    let mut engine = RqpEngine::new(engine_config(config()));
    let (id, _) = engine.open(at(0), open_with(URL, Some(nonce())));
    let effects = engine.stop(at(1), id, ErrorCode::AuthPartitionChanged);
    assert_eq!(effects, stopped(ErrorCode::AuthPartitionChanged));
    assert_gone(&mut engine, id);
}

#[test]
fn rqp_engine_stop_while_the_head_waits() {
    let s = scoped(NOT_MODIFIED);
    let answer = lookup(Some(entry_of(&s, &[])), None);
    let (mut engine, id, _) = sent(config(), Some(nonce()), answer);
    let effects = engine.stop(at(1), id, ErrorCode::AuthPartitionChanged);
    // A usable S does not make a stop a replace.
    assert_eq!(effects, stopped(ErrorCode::AuthPartitionChanged));
    // A late response shows nothing and writes nothing (FSM-07).
    assert_eq!(
        respond(&mut engine, id, 2, 0, 200, &fields(STORED), &body(STORED)),
        []
    );
    assert_gone(&mut engine, id);
}

#[test]
fn rqp_engine_stop_while_the_body_waits() {
    let (mut engine, id, _) = sent(config(), Some(nonce()), lookup(None, None));
    let document = body(STORED);
    engine.handle(at(1), id, head(0, 200, &fields(STORED)));
    assert_eq!(
        engine.handle(at(1), id, chunk(0, &document[..document.len() / 2])),
        []
    );
    let effects = engine.stop(at(2), id, ErrorCode::AuthPartitionChanged);
    assert_eq!(effects, stopped(ErrorCode::AuthPartitionChanged));
    assert!(shown(&effects).is_none() && writes(&effects).is_empty());
    assert_eq!(
        engine.handle(at(3), id, chunk(0, &document[document.len() / 2..])),
        []
    );
    assert_gone(&mut engine, id);
}

#[test]
fn rqp_engine_stop_while_the_fallback_load_waits() {
    let s = scoped(DELTA_ORDER);
    let answer = lookup(Some(entry_of(&s, &[])), None);
    let (mut engine, id, _) = sent(config(), Some(nonce_of(DELTA_ORDER)), answer);
    let effects = respond(
        &mut engine,
        id,
        1,
        0,
        200,
        &fields(DELTA_ORDER),
        &body(DELTA_ORDER),
    );
    assert!(sends(&effects)[0].fallback, "{effects:?}");
    // The result of the rejected delta was given; the stop gives the last
    // result of the navigation.
    let effects = engine.stop(at(2), id, ErrorCode::AuthPartitionChanged);
    assert_eq!(effects, stopped(ErrorCode::AuthPartitionChanged));
    assert_eq!(
        respond(&mut engine, id, 3, 1, 200, &fields(STORED), &body(STORED)),
        []
    );
    assert_gone(&mut engine, id);
}

#[test]
fn rqp_engine_stop_gives_the_code_of_the_call() {
    for code in [
        ErrorCode::AuthPartitionChanged,
        ErrorCode::StorageUnavailable,
        ErrorCode::InternalError,
    ] {
        let (mut engine, id, _) = sent(config(), None, lookup(None, None));
        assert_eq!(engine.stop(at(1), id, code), stopped(code), "{code:?}");
    }
}

// --- unknown, twice, after the close ---------------------------------------

#[test]
fn rqp_engine_stop_unknown_id_gives_no_effect() {
    let mut engine = RqpEngine::new(engine_config(config()));
    assert_eq!(
        engine.stop(at(0), SessionId(0), ErrorCode::AuthPartitionChanged),
        []
    );
    // The id of an open that the engine refused names no session.
    let (refused, effects) = engine.open(at(0), open_with("https://pay.example.net/", None));
    assert_eq!(effects, [RqpEffect::LoadUrl, RqpEffect::Closed]);
    assert_eq!(
        engine.stop(at(0), refused, ErrorCode::AuthPartitionChanged),
        []
    );
    assert_eq!(
        engine.stop(at(0), SessionId(u64::MAX), ErrorCode::AuthPartitionChanged),
        []
    );
}

#[test]
fn rqp_engine_stop_twice_gives_no_effect_the_second_time() {
    let (mut engine, id, _) = sent(config(), None, lookup(None, None));
    assert_eq!(
        engine.stop(at(1), id, ErrorCode::AuthPartitionChanged),
        stopped(ErrorCode::AuthPartitionChanged)
    );
    assert_eq!(engine.stop(at(1), id, ErrorCode::AuthPartitionChanged), []);
}

#[test]
fn rqp_engine_stop_after_closed_gives_no_effect() {
    // Closed by a decision, by `Destroy`, by a failure and by a partition
    // change.
    let (mut decided, a, _) = sent(config(), Some(nonce()), lookup(None, None));
    let effects = respond(&mut decided, a, 1, 0, 200, &fields(STORED), &body(STORED));
    assert_eq!(effects.last(), Some(&RqpEffect::Closed));
    assert_eq!(decided.stop(at(2), a, ErrorCode::AuthPartitionChanged), []);

    let mut engine = RqpEngine::new(engine_config(config()));
    let (b, _) = engine.open(at(0), open_with(URL, None));
    assert_eq!(
        engine.handle(at(1), b, RqpInput::Destroy).last(),
        Some(&RqpEffect::Closed)
    );
    assert_eq!(engine.stop(at(2), b, ErrorCode::AuthPartitionChanged), []);

    let (c, _) = engine.open(at(0), open_with(URL, None));
    let timeout = engine.handle(at(1_000_000), c, RqpInput::Tick);
    assert_eq!(timeout.last(), Some(&RqpEffect::Closed));
    assert_eq!(engine.stop(at(2), c, ErrorCode::AuthPartitionChanged), []);

    let (d, _) = engine.open(at(0), open_in(P, None));
    assert_eq!(engine.partition_changed(at(1), P).len(), 1);
    assert_eq!(engine.stop(at(2), d, ErrorCode::AuthPartitionChanged), []);
}

#[test]
fn rqp_engine_stop_stops_only_its_session_and_frees_its_place() {
    let mut engine = RqpEngine::new(engine_config(config()));
    let max = engine.config().max_sessions;
    let ids: Vec<SessionId> = (0..max)
        .map(|_| engine.open(at(0), open_in(P, None)).0)
        .collect();
    let (over, effects) = engine.open(at(0), open_in(P, None));
    assert_eq!(effects, [RqpEffect::LoadUrl, RqpEffect::Closed], "full");
    assert_eq!(
        engine.stop(at(0), over, ErrorCode::AuthPartitionChanged),
        []
    );
    assert_eq!(
        engine.stop(at(1), ids[0], ErrorCode::AuthPartitionChanged),
        stopped(ErrorCode::AuthPartitionChanged)
    );
    // The other sessions of the same partition go on.
    let effects = engine.handle(at(2), ids[1], lookup(None, None));
    assert_eq!(sends(&effects).len(), 1);
    // The stopped session freed its place.
    let (_, effects) = engine.open(at(3), open_in(P, None));
    assert!(
        matches!(effects[0], RqpEffect::Lookup { .. }),
        "{effects:?}"
    );
}

#[test]
fn rqp_engine_stop_is_the_stop_of_a_partition_change() {
    // `partition_changed` gives, for each session of the partition, what
    // `stop` with AUTH_PARTITION_CHANGED gives for it.
    let build = || {
        let mut engine = RqpEngine::new(engine_config(config()));
        let (a, _) = engine.open(at(0), open_in(P, None));
        let (b, _) = engine.open(at(0), open_in(Q, None));
        let (c, _) = engine.open(at(0), open_in(P, None));
        engine.handle(at(0), c, lookup(None, None));
        (engine, [a, b, c])
    };
    let (mut by_partition, [a, _, c]) = build();
    let (mut by_call, _) = build();
    let want: Vec<_> = [a, c]
        .into_iter()
        .map(|id| (id, by_call.stop(at(1), id, ErrorCode::AuthPartitionChanged)))
        .collect();
    assert_eq!(by_partition.partition_changed(at(1), P), want);
}

// --- replaced (DL-238 CR-3) -------------------------------------------------

fn scoped(id: &str) -> rivqen_session::rqp::types::StoredRqp {
    snapshot(id, Partition::Scoped(P))
}

/// The last `Result` of `effects` as (outcome, error, replaced).
fn last_result(effects: &[RqpEffect]) -> (RqpOutcome, Option<ErrorCode>, bool) {
    effects
        .iter()
        .rev()
        .find_map(|e| match e {
            RqpEffect::Result {
                outcome,
                error,
                replaced,
            } => Some((*outcome, *error, *replaced)),
            _ => None,
        })
        .expect("a result")
}

/// The full document F of [`STORED`] after the lookup `answer` with the
/// navigation settings `navigation`.
fn full_document_after(
    navigation: rivqen_session::rqp::types::RqpConfig,
    answer: RqpInput,
) -> Vec<RqpEffect> {
    let (mut engine, id, _) = sent(navigation, Some(nonce()), answer);
    respond(&mut engine, id, 1, 0, 200, &fields(STORED), &body(STORED))
}

#[test]
fn rqp_engine_result_replaced_only_for_usable_s() {
    // A full document over a usable S of the request partition, and of
    // `public` when the session asked for it: replaced.
    let s = scoped(NOT_MODIFIED);
    let effects = full_document_after(config(), lookup(Some(entry_of(&s, &[])), None));
    assert_eq!(last_result(&effects), (RqpOutcome::Stored, None, true));
    let shared = snapshot(PUBLIC_304, Partition::Public);
    let effects = full_document_after(public_config(), lookup(None, Some(entry_of(&shared, &[]))));
    assert_eq!(last_result(&effects), (RqpOutcome::Stored, None, true));

    // No entry, an entry that does not read back, an entry of another
    // partition, a `public` entry that the session did not ask for: not S,
    // so not replaced.
    let mut damaged = entry_of(&s, &[]);
    let mut page = damaged.body.page.as_slice().to_vec();
    page.extend_from_slice(b"<!-- x -->");
    damaged.body.page = rivqen_model::safe::PageBytes::new(page);
    let other = entry_of(&snapshot(NOT_MODIFIED, Partition::Scoped(Q)), &[]);
    for (what, answer) in [
        ("none", lookup(None, None)),
        ("damaged", lookup(Some(damaged), None)),
        ("other partition", lookup(Some(other), None)),
        (
            "public not asked",
            lookup(None, Some(entry_of(&shared, &[]))),
        ),
    ] {
        let effects = full_document_after(config(), answer);
        assert_eq!(
            last_result(&effects),
            (RqpOutcome::Stored, None, false),
            "{what}"
        );
    }
}

#[test]
fn rqp_engine_result_replaced_for_the_fallback_load_over_s() {
    // The fallback load sends no S, but the opening lookup gave one: the
    // stored F replaces it. The result of the rejected delta is not one.
    let s = scoped(DELTA_ORDER);
    let answer = lookup(Some(entry_of(&s, &[])), None);
    let (mut engine, id, _) = sent(config(), Some(nonce_of(DELTA_ORDER)), answer);
    let rejected = respond(
        &mut engine,
        id,
        1,
        0,
        200,
        &fields(DELTA_ORDER),
        &body(DELTA_ORDER),
    );
    assert_eq!(
        last_result(&rejected),
        (RqpOutcome::Rejected, Some(ErrorCode::PatchInvalid), false)
    );
    let effects = respond(&mut engine, id, 2, 1, 200, &fields(STORED), &body(STORED));
    assert_eq!(last_result(&effects), (RqpOutcome::Stored, None, true));
}

#[test]
fn rqp_engine_result_not_replaced_for_other_outcomes_over_s() {
    // A patch, a `304` and a normal page over a usable S.
    let delta = scoped(DELTA);
    let (mut engine, id, _) = sent(
        config(),
        Some(nonce_of(DELTA)),
        lookup(Some(entry_of(&delta, &[])), None),
    );
    let effects = respond(&mut engine, id, 1, 0, 200, &fields(DELTA), &body(DELTA));
    assert_eq!(last_result(&effects), (RqpOutcome::Patched, None, false));

    let s = scoped(NOT_MODIFIED);
    let etag = lines(&[("etag", &format!("\"{}\"", s.meta.page_revision))]);
    let (mut engine, id, _) = sent(
        config(),
        Some(nonce()),
        lookup(Some(entry_of(&s, &[])), None),
    );
    let effects = respond(&mut engine, id, 1, 0, 304, &etag, b"");
    assert_eq!(
        last_result(&effects),
        (RqpOutcome::NotModified, None, false)
    );

    let plain = lines(&[("content-type", "text/html; charset=utf-8")]);
    let (mut engine, id, _) = sent(
        config(),
        Some(nonce()),
        lookup(Some(entry_of(&s, &[])), None),
    );
    let effects = respond(&mut engine, id, 1, 0, 200, &plain, b"<p>hi</p>");
    assert_eq!(last_result(&effects), (RqpOutcome::Normal, None, false));

    // A failure and `Destroy` over a usable S.
    let (mut engine, id, _) = sent(
        config(),
        Some(nonce()),
        lookup(Some(entry_of(&s, &[])), None),
    );
    let effects = engine.handle(at(1_000_000), id, RqpInput::Tick);
    assert_eq!(
        last_result(&effects),
        (
            RqpOutcome::Rejected,
            Some(ErrorCode::TimeoutFirstByte),
            false
        )
    );
    let (mut engine, id, _) = sent(
        config(),
        Some(nonce()),
        lookup(Some(entry_of(&s, &[])), None),
    );
    let effects = engine.handle(at(1), id, RqpInput::Destroy);
    assert_eq!(last_result(&effects), (RqpOutcome::Normal, None, false));
}
