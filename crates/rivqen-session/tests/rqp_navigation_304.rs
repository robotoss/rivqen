// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! A `304` of an RQP navigation (negotiation section 6.3 item 1; H-58,
//! DL-036, H-65, H-81; WP-08 S3 T-01): `rqp_navigation_304_*`.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects
)]

mod rqp_navigation_support;

use rivqen_cache::key::Partition;
use rivqen_cache::partition::Credentials;
use rivqen_model::error::ErrorCode;
use rivqen_session::rqp::navigation::{decide, plan_request};
use rivqen_session::rqp::types::{Decision, Next, RequestPlan, RqpOutcome, StoredRqp};
use rqp_navigation_support::{
    P, Q, URL, config, lines, nonce, plan, public_config, snapshot, url, view,
};

const ID: &str = "FX-RQ-C22-304-NO-ETAG";

fn s() -> StoredRqp {
    snapshot(ID, Partition::Scoped(P))
}

fn etag(s: &StoredRqp) -> String {
    format!("\"{}\"", s.meta.page_revision)
}

fn decide_304(plan: &RequestPlan, s: Option<&StoredRqp>, etag: Option<&str>) -> Decision {
    let fields = etag.map_or_else(Vec::new, |e| lines(&[("etag", e)]));
    decide(&config(), plan, P, s, &view(304, &fields, b""))
}

fn assert_keep(d: &Decision) {
    assert_eq!(d.outcome, RqpOutcome::NotModified);
    assert_eq!(d.next, Next::Keep);
    assert_eq!(d.error, None);
    assert!(!d.metric);
    assert!(d.snapshot.is_none() && d.patch.is_none());
}

fn assert_not_for_s(d: &Decision) {
    assert_eq!(d.outcome, RqpOutcome::Normal);
    assert_eq!(d.next, Next::WebviewLoad);
    assert_eq!(d.error, None, "not an error code");
    assert!(!d.metric);
    assert!(d.snapshot.is_none() && d.patch.is_none());
}

#[test]
fn rqp_navigation_304_keeps_s() {
    let s = s();
    let strong = etag(&s);
    let weak = format!("W/{strong}");
    for tag in [None, Some(strong.as_str()), Some(weak.as_str())] {
        // With and without a delta offer: both requests send `If-None-Match`.
        for nonce in [Some(nonce()), None] {
            assert_keep(&decide_304(&plan(Some(&s), nonce, false), Some(&s), tag));
        }
    }
}

/// Sub-item 3: another `ETag` is a `304` of another page.
#[test]
fn rqp_navigation_304_other_etag_does_not_belong_to_s() {
    let s = s();
    let plan = plan(Some(&s), Some(nonce()), false);
    for tag in [
        "\"r1.AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA\"".to_owned(),
        s.meta.page_revision.to_string(),
        format!("w/{}", etag(&s)),
        format!("{}, {}", etag(&s), etag(&s)),
        "*".to_owned(),
    ] {
        assert_not_for_s(&decide_304(&plan, Some(&s), Some(&tag)));
    }
}

/// Sub-item 1: no `If-None-Match` of S (no S, the fallback load, the
/// validator of another revision).
#[test]
fn rqp_navigation_304_without_the_validator_of_s() {
    let s = s();
    let tag = etag(&s);
    assert_not_for_s(&decide_304(
        &plan(None, Some(nonce()), false),
        Some(&s),
        None,
    ));
    assert_not_for_s(&decide_304(&plan(None, None, false), None, Some(&tag)));
    assert_not_for_s(&decide_304(
        &plan(Some(&s), Some(nonce()), true),
        Some(&s),
        None,
    ));
    // A plan of S with another page revision.
    let mut other = plan(Some(&s), Some(nonce()), false);
    other.if_none_match = Some(
        snapshot("FX-RQ-C19-POLICY-CHANGED", Partition::Scoped(P))
            .meta
            .page_revision,
    );
    assert_ne!(other.if_none_match, Some(s.meta.page_revision));
    assert_not_for_s(&decide_304(&other, Some(&s), None));
    // A plan that claims the fallback load is never matched to S.
    let mut fallback = plan(Some(&s), Some(nonce()), false);
    fallback.fallback = true;
    assert_not_for_s(&decide_304(&fallback, Some(&s), None));
}

/// Sub-item 2: the final URL has the cache key of S.
#[test]
fn rqp_navigation_304_final_url_of_another_key() {
    let s = s();
    let plan = plan(Some(&s), Some(nonce()), false);
    for final_url in [
        "https://shop.example.com/catalog?page=2",
        "https://shop.example.com/other",
        "https://user:secret@shop.example.com/catalog",
        "http://shop.example.com/catalog",
        "https://pay.example.net/catalog",
        "not a url",
    ] {
        let d = decide(
            &config(),
            &plan,
            P,
            Some(&s),
            &rivqen_session::rqp::types::ResponseView {
                final_url,
                redirected: true,
                ..view(304, &[], b"")
            },
        );
        assert_not_for_s(&d);
    }
    // The same key after a redirect: kept (the fragment is not in the key).
    let d = decide(
        &config(),
        &plan,
        P,
        Some(&s),
        &rivqen_session::rqp::types::ResponseView {
            final_url: "https://SHOP.example.com:443/catalog#x",
            redirected: true,
            ..view(304, &[], b"")
        },
    );
    assert_keep(&d);
}

/// Sub-item 4 (DL-036): a partition change stops the session.
#[test]
fn rqp_navigation_304_partition_changed() {
    let s = s();
    let plan = plan(Some(&s), Some(nonce()), false);
    let d = decide(
        &config(),
        &plan,
        P,
        Some(&s),
        &rivqen_session::rqp::types::ResponseView {
            partition_changed: true,
            ..view(304, &[], b"")
        },
    );
    assert_eq!(d.outcome, RqpOutcome::Rejected);
    assert_eq!(d.error, Some(ErrorCode::AuthPartitionChanged));
    assert_eq!(d.next, Next::WebviewLoad);
    assert!(!d.metric && d.snapshot.is_none() && d.patch.is_none());
    // A `304` of another page with a partition change: sub-items 1 to 3
    // come first, and it does not belong to S.
    let fields = lines(&[("etag", "\"r1.AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA\"")]);
    let d = decide(
        &config(),
        &plan,
        P,
        Some(&s),
        &rivqen_session::rqp::types::ResponseView {
            partition_changed: true,
            ..view(304, &fields, b"")
        },
    );
    assert_not_for_s(&d);
}

/// Sub-item 4 and H-81: S of another partition, or in `public` with the
/// setting off, is no snapshot.
#[test]
fn rqp_navigation_304_snapshot_the_request_may_not_read() {
    let scoped = s();
    let plan = plan(Some(&scoped), Some(nonce()), false);
    for partition in [Partition::Scoped(Q), Partition::Public] {
        let other = snapshot(ID, partition);
        assert_not_for_s(&decide_304(&plan, Some(&other), None));
    }
}

/// H-65: a `304` on S in `public` keeps S, also with a `Set-Cookie`,
/// `Cache-Control: private` or unknown credentials.
#[test]
fn rqp_navigation_304_public_snapshot_stays() {
    let s = snapshot("FX-RQ-C27-PUBLIC-SNAPSHOT-304", Partition::Public);
    let config = public_config();
    let plan = plan_request(&config, &url(URL), P, Some(&s), Some(nonce()), false);
    assert!(plan.offered_delta);
    let fields = lines(&[("set-cookie", "a=1"), ("cache-control", "private")]);
    let d = decide(
        &config,
        &plan,
        P,
        Some(&s),
        &rivqen_session::rqp::types::ResponseView {
            credentials: Credentials::Unknown,
            fields_visible: false,
            redirected: true,
            ..view(304, &fields, b"")
        },
    );
    assert_keep(&d);
}

/// A `304` to a request without RQP fields is a normal response.
#[test]
fn rqp_navigation_304_without_rqp_fields() {
    let s = s();
    let plan = plan_request(
        &config(),
        &url("https://pay.example.net/catalog"),
        P,
        Some(&s),
        Some(nonce()),
        false,
    );
    assert!(!plan.rqp);
    let d = decide_304(&plan, Some(&s), None);
    assert_eq!(d.outcome, RqpOutcome::Normal);
    assert_eq!(d.next, Next::Show);
    assert_eq!(d.error, None);
}
