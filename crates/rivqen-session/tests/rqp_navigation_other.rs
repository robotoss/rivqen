// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! Other responses of an RQP navigation (negotiation section 6.3 item 4,
//! H-62, DL-153; WP-08 S3 T-01): `rqp_navigation_other_*`.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects
)]

mod rqp_navigation_support;

use rivqen_cache::key::Partition;
use rivqen_model::error::ErrorCode;
use rivqen_model::http::FieldLine;
use rivqen_session::rqp::navigation::{decide, plan_request};
use rivqen_session::rqp::types::{Decision, Next, RqpOutcome};
use rqp_navigation_support::{
    P, body, config, fields, lines, nonce, nonce_of, plan, snapshot, url, view,
};

fn assert_normal(d: &Decision) {
    assert_eq!(d.outcome, RqpOutcome::Normal);
    assert_eq!(d.error, None);
    assert_eq!(d.next, Next::Show);
    assert!(!d.metric && d.snapshot.is_none() && d.patch.is_none());
}

#[test]
fn rqp_navigation_other_responses_are_normal() {
    let plan = plan(None, Some(nonce()), false);
    for (status, content_type) in [
        (200, "application/json"),
        (200, "text/plain"),
        (200, "application/xhtml+xml"),
        (200, ""),
        (404, "text/html; charset=utf-8"),
        (301, "text/html"),
        (500, "application/vnd.rivqen.delta+json"),
        (204, "text/html"),
    ] {
        let fields = lines(&[("content-type", content_type), ("rq-version", "1")]);
        let d = decide(
            &config(),
            &plan,
            P,
            None,
            &view(status, &fields, b"<p>x</p>"),
        );
        assert_normal(&d);
    }
    // No `Content-Type` at all.
    let d = decide(&config(), &plan, P, None, &view(200, &[], b"<p>x</p>"));
    assert_normal(&d);
}

/// H-62: a request without RQP fields gets no RQP for any response, also a
/// valid full document or delta.
#[test]
fn rqp_navigation_other_request_without_rqp_fields() {
    let id = "FX-RQ-C32-NONCE-ACCEPTED";
    let s = snapshot(id, Partition::Scoped(P));
    let outside = url("https://pay.example.net/catalog");
    let plan = plan_request(&config(), &outside, P, Some(&s), Some(nonce_of(id)), false);
    assert!(!plan.rqp);
    for fixture in [id, "FX-RQ-C05-TYPE-UPPERCASE"] {
        let (body, fields) = (body(fixture), fields(fixture));
        let d = decide(&config(), &plan, P, Some(&s), &view(200, &fields, &body));
        assert_normal(&d);
    }
    // The flags of a plan without RQP fields never open RQP.
    let mut forged = rqp_navigation_support::plan(Some(&s), Some(nonce_of(id)), false);
    forged.rqp = false;
    let (body, fields) = (body(id), fields(id));
    assert_normal(&decide(
        &config(),
        &forged,
        P,
        Some(&s),
        &view(200, &fields, &body),
    ));
}

/// DL-153: a head over the top of the safe range of `maxHeaderBytes` is
/// `DOCUMENT_TOO_LARGE` and a web view load; a head at the limit passes.
#[test]
fn rqp_navigation_other_head_over_the_limit() {
    let id = "FX-RQ-C05-TYPE-UPPERCASE";
    let (body, mut at_limit) = (body(id), fields(id));
    let plan = plan(None, Some(nonce()), false);
    // One line of 64 KiB (name and value).
    let line = FieldLine::new("x-a", "a".repeat(64 * 1024 - 3));
    at_limit.push(line.clone());
    let d = decide(&config(), &plan, P, None, &view(200, &at_limit, &body));
    assert_eq!(d.outcome, RqpOutcome::Stored);
    let mut over_line = fields(id);
    over_line.push(FieldLine::new("x-a", "a".repeat(64 * 1024 - 2)));
    // Five lines of 64 KiB: over the total of 256 KiB.
    let mut over_total = fields(id);
    over_total.extend(std::iter::repeat_n(line, 4));
    for fields in [over_line, over_total] {
        let d = decide(&config(), &plan, P, None, &view(200, &fields, &body));
        assert_eq!(d.outcome, RqpOutcome::Rejected);
        assert_eq!(d.error, Some(ErrorCode::DocumentTooLarge));
        assert_eq!(d.next, Next::WebviewLoad);
        assert!(d.snapshot.is_none() && d.patch.is_none() && !d.metric);
    }
}

/// No URL, nonce, revision, block id or page byte in `Debug`.
#[test]
fn rqp_navigation_other_debug_has_no_content() {
    let id = "FX-RQ-C32-NONCE-ACCEPTED";
    let s = snapshot(id, Partition::Scoped(P));
    let plan = plan(Some(&s), Some(nonce_of(id)), false);
    let (body, fields) = (body(id), fields(id));
    let response = view(200, &fields, &body);
    let d = decide(&config(), &plan, P, Some(&s), &response);
    assert_eq!(d.outcome, RqpOutcome::Patched);
    let new = d.snapshot.as_ref().unwrap();
    let text = format!("{d:?} {response:?} {s:?} {plan:?}");
    let mut secrets = vec![
        "shop.example.com".to_owned(),
        "catalog".to_owned(),
        s.meta.page_revision.to_string(),
        new.meta.page_revision.to_string(),
        s.meta.template_revision.to_string(),
        "price".to_owned(),
        "130.00".to_owned(),
        "8PHy8".to_owned(),
    ];
    secrets.extend(s.meta.blocks.iter().map(|b| b.id.to_string()));
    for secret in secrets {
        assert!(!text.contains(&secret), "{secret} in {text}");
    }
    // DL-231 (a): the store decision is in Debug.
    assert!(format!("{d:?}").contains("stored: true"), "{d:?}");
}

/// The exact `Debug` texts of the contract types: kinds, codes, counts and
/// lengths only.
#[test]
fn rqp_navigation_other_debug_texts_are_exact() {
    let id = "FX-RQ-C32-NONCE-ACCEPTED";
    let s = snapshot(id, Partition::Scoped(P));
    let plan = plan(Some(&s), Some(nonce_of(id)), false);
    let (body, fields) = (body(id), fields(id));
    let response = view(200, &fields, &body);
    let d = decide(&config(), &plan, P, Some(&s), &response);
    let new = d.snapshot.as_ref().unwrap();
    assert_eq!(
        format!("{:?}", config()),
        "RqpConfig { allowlist: 1, build: Release, allow_http: false, \
         public_enabled: false, public_origins: 0, authenticated_cache: false, .. }"
    );
    assert_eq!(
        format!("{plan:?}"),
        "RequestPlan { fields: 6, rqp: true, offered_delta: true, nonce: true, \
         if_none_match: true, fallback: false, .. }"
    );
    assert_eq!(
        format!("{response:?}"),
        "ResponseView { redirected: false, status: 200, fields: 3, body_len: 115, \
         fields_visible: true, credentials: Absent, partition_changed: false, .. }"
    );
    assert_eq!(
        format!("{new:?}"),
        "NewSnapshot { partition: Scoped(PartitionId(01010101)), from_delta: true, \
         original_len: 266, blocks: 3, .. }"
    );
}
