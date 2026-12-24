// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! The page fields of a shown or stored RQP document (WP-09 S1, H-169)
//! through the public API of `rqp::engine`: F gives and stores the filtered
//! fields of its response, P (DL-256) and S after a `304` the stored fields
//! of S updated by name; the merge over the head gate and a line that is
//! not a valid field line (DL-257) load normally and remove S (fail
//! closed). Inputs come from the RQP client fixtures.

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
use rivqen_cache::partition::Credentials;
use rivqen_cache::txn::{Expect, TxnOp};
use rivqen_model::http::FieldLine;
use rivqen_session::common::ExchangeId;
use rivqen_session::rqp::engine::{RqpEffect, RqpInput, RqpResponseHead};
use rivqen_session::rqp::fields::page_fields;
use rivqen_session::rqp::types::{RqpOutcome, StoredRqp};
use rqp_engine_support::{
    VERSION, apply, at, end, entry_of, lookup, respond, results, sent, shown, writes,
};
use rqp_navigation_support::{P, URL, body, config, fields, nonce, nonce_of, snapshot};

/// A full document that the client stores.
const STORED: &str = "FX-RQ-C05-TYPE-UPPERCASE";
/// A `304` without an `ETag` on a scoped S.
const NOT_MODIFIED: &str = "FX-RQ-C22-304-NO-ETAG";
/// A delta that passes every check.
const DELTA: &str = "FX-RQ-C32-NONCE-ACCEPTED";

/// The value of a CSP with a nonce: the test looks for it in `Debug`.
const NONCE_CSP: &str = "script-src 'nonce-c2VjcmV0'";

fn line(name: &str, value: &str) -> FieldLine {
    FieldLine::new(name, value)
}

fn scoped(id: &str) -> StoredRqp {
    snapshot(id, Partition::Scoped(P))
}

/// The `304` field lines that confirm S of `id` with its strong tag.
fn confirm(id: &str) -> Vec<FieldLine> {
    vec![line(
        "etag",
        &format!("\"{}\"", scoped(id).meta.page_revision),
    )]
}

/// The security fields of a page and the fields that never go with it.
fn security_fields() -> Vec<FieldLine> {
    vec![
        line("Content-Security-Policy", NONCE_CSP),
        line("Referrer-Policy", "no-referrer"),
        line("Permissions-Policy", "camera=()"),
        line("Cross-Origin-Opener-Policy", "same-origin"),
        line("X-Frame-Options", "DENY"),
    ]
}

/// The fields of the one `Show` effect.
fn shown_fields(effects: &[RqpEffect]) -> Vec<FieldLine> {
    effects
        .iter()
        .find_map(|e| match e {
            RqpEffect::Show { fields, .. } => Some(fields.clone()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no Show: {effects:?}"))
}

/// The fields of the one replace of `effects`.
fn stored_fields(effects: &[RqpEffect]) -> Vec<FieldLine> {
    let [txn] = writes(effects)[..] else {
        panic!("{effects:?}");
    };
    apply(txn, VERSION).expect("a replace").body.fields
}

fn names(fields: &[FieldLine]) -> Vec<&str> {
    fields.iter().map(|l| l.name.as_str()).collect()
}

#[test]
fn rqp_engine_page_fields_full_document_gives_and_stores_the_filtered_fields() {
    let (mut engine, id, _) = sent(config(), Some(nonce()), lookup(None, None));
    let mut head = fields(STORED);
    head.extend(security_fields());
    let effects = respond(&mut engine, id, 1, 0, 200, &head, &body(STORED));
    assert_eq!(results(&effects), [(RqpOutcome::Stored, None)]);
    let shown = shown_fields(&effects);
    assert_eq!(shown, page_fields(&head));
    for name in [
        "content-security-policy",
        "referrer-policy",
        "permissions-policy",
        "cross-origin-opener-policy",
        "x-frame-options",
    ] {
        assert!(names(&shown).contains(&name), "{name}: {shown:?}");
    }
    assert!(
        !shown.iter().any(|l| l.is("content-type")),
        "H-66 sets the type"
    );
    assert_eq!(stored_fields(&effects), shown, "the entry stores them");
}

#[test]
fn rqp_engine_page_fields_full_document_without_a_write_still_has_its_fields() {
    // A `Set-Cookie` stops the write (H-63); the shown F still has its CSP
    // and never the cookie.
    let (mut engine, id, _) = sent(config(), Some(nonce()), lookup(None, None));
    let mut head = fields(STORED);
    head.push(line("Set-Cookie", "session=1"));
    head.push(line("Content-Security-Policy", NONCE_CSP));
    let effects = respond(&mut engine, id, 1, 0, 200, &head, &body(STORED));
    assert_eq!(shown(&effects), Some(body(STORED).as_slice()));
    let shown = shown_fields(&effects);
    assert!(shown.iter().any(|l| l.is("content-security-policy")));
    assert!(!shown.iter().any(|l| l.is("set-cookie")));
    assert_eq!(writes(&effects).len(), 0, "{effects:?}");
}

#[test]
fn rqp_engine_page_fields_patched_document_takes_the_new_csp_of_the_delta() {
    // DL-256: P takes the fields of S updated by name with the delta, as a
    // `304` does; the web view gets the lines that the entry stores (I1).
    let s = scoped(DELTA);
    let stored = entry_of(
        &s,
        &[
            line("Content-Security-Policy", "default-src 'self'"),
            line("Referrer-Policy", "no-referrer"),
        ],
    );
    let (mut engine, id, _) = sent(config(), Some(nonce_of(DELTA)), lookup(Some(stored), None));
    let mut delta = fields(DELTA);
    delta.push(line("Content-Security-Policy", "default-src 'none'"));
    delta.push(line("X-Delta-Only", "1"));
    let effects = respond(&mut engine, id, 1, 0, 200, &delta, &body(DELTA));
    assert_eq!(results(&effects), [(RqpOutcome::Patched, None)]);
    let shown = shown_fields(&effects);
    let of = |name: &str| -> Vec<&str> {
        shown
            .iter()
            .filter(|l| l.name == name)
            .map(|l| l.value.as_str())
            .collect()
    };
    assert_eq!(of("content-security-policy"), ["default-src 'none'"]);
    assert_eq!(of("referrer-policy"), ["no-referrer"], "kept from S");
    assert_eq!(of("x-delta-only"), ["1"]);
    assert!(!shown.iter().any(|l| l.is("content-type")), "H-66");
    assert_eq!(stored_fields(&effects), shown, "the entry stores them");
}

#[test]
fn rqp_engine_page_fields_patched_document_without_a_csp_keeps_the_csp_of_s() {
    let s = scoped(DELTA);
    let stored = entry_of(&s, &[line("Content-Security-Policy", NONCE_CSP)]);
    let (mut engine, id, _) = sent(config(), Some(nonce_of(DELTA)), lookup(Some(stored), None));
    let effects = respond(&mut engine, id, 1, 0, 200, &fields(DELTA), &body(DELTA));
    assert_eq!(results(&effects), [(RqpOutcome::Patched, None)]);
    let shown = shown_fields(&effects);
    let csp: Vec<&FieldLine> = shown
        .iter()
        .filter(|l| l.is("content-security-policy"))
        .collect();
    assert_eq!(csp, [&line("content-security-policy", NONCE_CSP)]);
    assert_eq!(stored_fields(&effects), shown, "the entry stores them");
}

#[test]
fn rqp_engine_page_fields_304_updates_the_stored_fields_by_name() {
    let s = scoped(NOT_MODIFIED);
    let stored = entry_of(
        &s,
        &[
            line("cache-control", "max-age=60"),
            line("Content-Security-Policy", "script-src 'nonce-b2xk'"),
            line("Referrer-Policy", "no-referrer"),
        ],
    );
    let (mut engine, id, _) = sent(config(), Some(nonce()), lookup(Some(stored), None));
    let mut head = confirm(NOT_MODIFIED);
    head.push(line("Content-Security-Policy", "script-src 'nonce-bmV3'"));
    head.push(line("Content-Type", "text/plain"));
    let effects = respond(&mut engine, id, 1, 0, 304, &head, b"");
    assert_eq!(shown(&effects), Some(s.original.as_slice()), "S");
    let want = vec![
        line("content-security-policy", "script-src 'nonce-bmV3'"),
        line("referrer-policy", "no-referrer"),
    ];
    assert_eq!(shown_fields(&effects), want);
    assert_eq!(stored_fields(&effects), want);
}

#[test]
fn rqp_engine_page_fields_304_without_the_field_repeats_the_stored_csp_nonce() {
    // As an HTTP cache: S keeps its stored CSP, with its nonce, until a new
    // F or a `304` with a new field replaces it (session FSM section 6.3).
    let s = scoped(NOT_MODIFIED);
    let stored = entry_of(
        &s,
        &[
            line("cache-control", "max-age=60"),
            line("Content-Security-Policy", NONCE_CSP),
        ],
    );
    let (mut engine, id, _) = sent(config(), Some(nonce()), lookup(Some(stored), None));
    let effects = respond(&mut engine, id, 1, 0, 304, &confirm(NOT_MODIFIED), b"");
    let want = vec![line("content-security-policy", NONCE_CSP)];
    assert_eq!(shown_fields(&effects), want);
    assert_eq!(stored_fields(&effects), want);
}

#[test]
fn rqp_engine_page_fields_304_without_a_write_still_gives_the_merged_fields() {
    // A credentialed `304` without the consent of H-150 writes nothing; the
    // shown S still gets the fields updated by name.
    let s = scoped(NOT_MODIFIED);
    let stored = entry_of(&s, &[line("Referrer-Policy", "no-referrer")]);
    let (mut engine, id, _) = sent(config(), Some(nonce()), lookup(Some(stored), None));
    let mut fields = confirm(NOT_MODIFIED);
    fields.push(line("Permissions-Policy", "camera=()"));
    let head = RqpInput::ResponseHead(Box::new(RqpResponseHead {
        exchange: ExchangeId(0),
        status: 304,
        fields,
        final_url: URL.to_owned(),
        redirected: false,
        fields_visible: true,
        credentials: Credentials::Unknown,
    }));
    engine.handle(at(1), id, head);
    let effects = engine.handle(at(1), id, end(0));
    assert_eq!(writes(&effects).len(), 0, "{effects:?}");
    assert_eq!(
        shown_fields(&effects),
        [
            line("permissions-policy", "camera=()"),
            line("referrer-policy", "no-referrer"),
        ]
    );
}

#[test]
fn rqp_engine_page_fields_304_over_the_head_gate_loads_normally_and_removes_s() {
    // Four stored lines of 60 000 bytes (240 000 bytes, under the 256 KiB
    // gate) and a `304` that adds a fifth name: the merge is over the gate.
    let s = scoped(NOT_MODIFIED);
    let big = "v".repeat(60_000);
    let mut lines = vec![line("cache-control", "max-age=60")];
    for name in ["x-a", "x-b", "x-c", "x-d"] {
        lines.push(line(name, &big));
    }
    let stored = entry_of(&s, &lines);
    assert_eq!(
        stored.body.fields.len(),
        4,
        "the stored lines pass the gate"
    );
    let (mut engine, id, _) = sent(config(), Some(nonce()), lookup(Some(stored), None));
    let mut head = confirm(NOT_MODIFIED);
    head.push(line("x-e", &"w".repeat(30_000)));
    let effects = respond(&mut engine, id, 1, 0, 304, &head, b"");
    assert!(
        !effects.iter().any(|e| matches!(e, RqpEffect::Show { .. })),
        "{effects:?}"
    );
    assert!(effects.contains(&RqpEffect::LoadUrl));
    assert_eq!(results(&effects), [(RqpOutcome::NotModified, None)]);
    let [txn] = writes(&effects)[..] else {
        panic!("{effects:?}");
    };
    assert!(matches!(txn.op, TxnOp::Remove { .. }), "{:?}", txn.op);
    assert_eq!(txn.pre.entry, Expect::Version(VERSION));
}

#[test]
fn rqp_engine_page_fields_304_that_replaces_a_name_stays_under_the_gate() {
    // The same stored lines; a `304` that replaces one of their names keeps
    // the size: S is shown with the new value.
    let s = scoped(NOT_MODIFIED);
    let big = "v".repeat(60_000);
    let mut lines = vec![line("cache-control", "max-age=60")];
    for name in ["x-a", "x-b", "x-c", "x-d"] {
        lines.push(line(name, &big));
    }
    let stored = entry_of(&s, &lines);
    let (mut engine, id, _) = sent(config(), Some(nonce()), lookup(Some(stored), None));
    let mut head = confirm(NOT_MODIFIED);
    head.push(line("x-a", "short"));
    let effects = respond(&mut engine, id, 1, 0, 304, &head, b"");
    let shown = shown_fields(&effects);
    assert_eq!(names(&shown), ["x-a", "x-b", "x-c", "x-d"]);
    assert_eq!(shown[0].value, "short");
}

/// DL-257: lines that are not valid field lines: a protected field with a
/// control byte, another field with a line break, a name that is not a
/// token.
fn invalid_lines() -> [FieldLine; 3] {
    [
        line("Content-Security-Policy", "default-src 'self'\u{1}"),
        line("X-Note", "a\r\nb"),
        line("X Bad", "1"),
    ]
}

/// No `Show`, a normal load, the result `outcome` with no code, and one
/// write: the removal of the entry that the lookup saw (`expect`).
fn assert_loads_normally_and_removes(effects: &[RqpEffect], outcome: RqpOutcome, expect: Expect) {
    assert!(
        !effects.iter().any(|e| matches!(e, RqpEffect::Show { .. })),
        "{effects:?}"
    );
    assert!(effects.contains(&RqpEffect::LoadUrl), "{effects:?}");
    assert_eq!(results(effects), [(outcome, None)]);
    let [txn] = writes(effects)[..] else {
        panic!("{effects:?}");
    };
    assert!(matches!(txn.op, TxnOp::Remove { .. }), "{:?}", txn.op);
    assert_eq!(txn.pre.entry, expect);
}

#[test]
fn rqp_engine_page_fields_invalid_line_of_f_loads_normally() {
    // DL-257: dropping the line could drop the CSP; a normal load keeps the
    // policy of the server. The lookup saw no entry: the write is the
    // removal under `Absent` (it changes nothing).
    for bad in invalid_lines() {
        let (mut engine, id, _) = sent(config(), Some(nonce()), lookup(None, None));
        let mut head = fields(STORED);
        head.push(line("Referrer-Policy", "no-referrer"));
        head.push(bad);
        let effects = respond(&mut engine, id, 1, 0, 200, &head, &body(STORED));
        assert_loads_normally_and_removes(&effects, RqpOutcome::Stored, Expect::Absent);
    }
}

#[test]
fn rqp_engine_page_fields_invalid_line_of_the_delta_loads_normally_and_removes_s() {
    for bad in invalid_lines() {
        let s = scoped(DELTA);
        let stored = entry_of(&s, &[line("Content-Security-Policy", "default-src 'self'")]);
        let (mut engine, id, _) = sent(config(), Some(nonce_of(DELTA)), lookup(Some(stored), None));
        let mut delta = fields(DELTA);
        delta.push(bad);
        let effects = respond(&mut engine, id, 1, 0, 200, &delta, &body(DELTA));
        assert_loads_normally_and_removes(&effects, RqpOutcome::Patched, Expect::Version(VERSION));
    }
}

#[test]
fn rqp_engine_page_fields_invalid_line_of_a_304_loads_normally_and_removes_s() {
    for bad in invalid_lines() {
        let s = scoped(NOT_MODIFIED);
        let stored = entry_of(
            &s,
            &[
                line("cache-control", "max-age=60"),
                line("Content-Security-Policy", NONCE_CSP),
            ],
        );
        let (mut engine, id, _) = sent(config(), Some(nonce()), lookup(Some(stored), None));
        let mut head = confirm(NOT_MODIFIED);
        head.push(bad);
        let effects = respond(&mut engine, id, 1, 0, 304, &head, b"");
        assert_loads_normally_and_removes(
            &effects,
            RqpOutcome::NotModified,
            Expect::Version(VERSION),
        );
    }
}

#[test]
fn rqp_engine_page_fields_damaged_stored_line_loads_normally_and_removes_s() {
    // A damaged record: S has a stored line that a commit never writes. P
    // and S after a `304` would show the page without it.
    for bad in invalid_lines() {
        // P.
        let s = scoped(DELTA);
        let mut stored = entry_of(&s, &[line("Content-Security-Policy", "default-src 'self'")]);
        stored.body.fields.push(bad.clone());
        let (mut engine, id, _) = sent(config(), Some(nonce_of(DELTA)), lookup(Some(stored), None));
        let effects = respond(&mut engine, id, 1, 0, 200, &fields(DELTA), &body(DELTA));
        assert_loads_normally_and_removes(&effects, RqpOutcome::Patched, Expect::Version(VERSION));
        // S after a `304`.
        let s = scoped(NOT_MODIFIED);
        let mut stored = entry_of(&s, &[line("cache-control", "max-age=60")]);
        stored.body.fields.push(bad);
        let (mut engine, id, _) = sent(config(), Some(nonce()), lookup(Some(stored), None));
        let effects = respond(&mut engine, id, 1, 0, 304, &confirm(NOT_MODIFIED), b"");
        assert_loads_normally_and_removes(
            &effects,
            RqpOutcome::NotModified,
            Expect::Version(VERSION),
        );
    }
}

#[test]
fn rqp_engine_page_fields_debug_writes_no_field_value() {
    let (mut engine, id, _) = sent(config(), Some(nonce()), lookup(None, None));
    let mut head = fields(STORED);
    head.push(line("Content-Security-Policy", NONCE_CSP));
    let effects = respond(&mut engine, id, 1, 0, 200, &head, &body(STORED));
    let text = format!("{effects:?} {engine:?}");
    assert!(text.contains("Show { len: "), "{text}");
    assert!(!text.contains("nonce-c2VjcmV0"), "{text}");
}
