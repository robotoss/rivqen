// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! The request of an RQP navigation (negotiation sections 6.1 and 6.2;
//! WP-08 S3 T-01): `rqp_navigation_request_*`.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects
)]

mod rqp_navigation_support;

use rivqen_cache::key::Partition;
use rivqen_model::http::FieldLine;
use rivqen_session::rqp::navigation::plan_request;
use rivqen_session::rqp::types::{Build, RqpConfig};
use rivqen_url::UrlError;
use rqp_navigation_support::{
    NONCE_TEXT, ORIGIN, P, Q, URL, config, lines, nonce, nonce_of, plan, public_config,
    request_lines, snapshot, url,
};

/// The fields of a request without a usable snapshot (section 6.2).
fn first_visit_lines() -> Vec<FieldLine> {
    lines(&[
        ("rq-version", "1"),
        ("rq-capabilities", "(block-patch)"),
        ("accept", "text/html"),
    ])
}

#[test]
fn rqp_navigation_request_first_visit() {
    let plan = plan(None, Some(nonce()), false);
    assert_eq!(plan.fields, first_visit_lines());
    assert_eq!(
        plan.fields,
        request_lines("FX-RQ-C05-TYPE-UPPERCASE"),
        "the request lines of a first-visit fixture"
    );
    assert!(plan.rqp);
    assert!(!plan.offered_delta);
    assert_eq!(plan.nonce, None, "no nonce without a delta offer");
    assert_eq!(plan.if_none_match, None);
    assert!(!plan.fallback);
}

#[test]
fn rqp_navigation_request_delta_offer_from_a_usable_snapshot() {
    let id = "FX-RQ-C32-NONCE-ACCEPTED";
    let s = snapshot(id, Partition::Scoped(P));
    let plan = plan(Some(&s), Some(nonce_of(id)), false);
    assert_eq!(plan.fields, request_lines(id), "byte for byte");
    assert!(plan.rqp);
    assert!(plan.offered_delta);
    assert_eq!(plan.nonce, Some(nonce_of(id)));
    assert_eq!(plan.if_none_match, Some(s.meta.page_revision));
}

/// Section 3.9: without a nonce, no delta offer; `If-None-Match` stays.
#[test]
fn rqp_navigation_request_without_a_nonce_keeps_only_if_none_match() {
    let s = snapshot("FX-RQ-C32-NONCE-ACCEPTED", Partition::Scoped(P));
    let plan = plan(Some(&s), None, false);
    let revision = format!("\"{}\"", s.meta.page_revision);
    let mut expected = first_visit_lines();
    expected.push(FieldLine::new("if-none-match", revision));
    assert_eq!(plan.fields, expected);
    assert!(plan.rqp);
    assert!(!plan.offered_delta);
    assert_eq!(plan.nonce, None);
    assert_eq!(plan.if_none_match, Some(s.meta.page_revision));
}

/// Section 6.3 item 5: no `Rq-Have`, no `Rq-Nonce`, no RQP
/// `If-None-Match`, no delta media type.
#[test]
fn rqp_navigation_request_fallback_load_has_no_validators() {
    let id = "FX-RQ-C18-FALLBACK-DELTA";
    let s = snapshot(id, Partition::Scoped(P));
    let plan = plan(Some(&s), Some(nonce()), true);
    assert_eq!(plan.fields, first_visit_lines());
    assert_eq!(plan.fields, request_lines(id));
    assert!(plan.rqp);
    assert!(plan.fallback);
    assert!(!plan.offered_delta);
    assert_eq!(plan.nonce, None);
    assert_eq!(plan.if_none_match, None);
    // Also without a snapshot.
    let plan = rqp_navigation_support::plan(None, None, true);
    assert_eq!(plan.fields, first_visit_lines());
    assert!(plan.fallback);
}

/// Rule 1 (DL-038): the serialized origin matches an entry exactly.
#[test]
fn rqp_navigation_request_allowlist_is_an_exact_origin_match() {
    let config = config();
    for allowed in [
        "https://shop.example.com/catalog",
        "https://SHOP.example.com/catalog",
        "https://shop.example.com:443/catalog",
        "https://shop.example.com/other?q=1#f",
    ] {
        let plan = plan_request(&config, &url(allowed), P, None, None, false);
        assert!(plan.rqp, "{allowed}");
        assert_eq!(plan.fields, first_visit_lines(), "{allowed}");
    }
    for other in [
        "https://shop.example.com.attacker.net/catalog",
        "https://www.shop.example.com/catalog",
        "https://shop.example.com:8443/catalog",
        "https://pay.example.net/catalog",
    ] {
        let plan = plan_request(&config, &url(other), P, None, Some(nonce()), false);
        assert!(!plan.rqp, "{other}");
        assert!(plan.fields.is_empty(), "{other}");
        assert!(!plan.offered_delta && plan.nonce.is_none() && plan.if_none_match.is_none());
    }
}

/// H-69: an entry that is not its own serialized origin never matches.
#[test]
fn rqp_navigation_request_entry_in_another_form_never_matches() {
    for entry in [
        "https://shop.example.com/",
        "https://Shop.example.com",
        "https://shop.example.com:443",
        "shop.example.com",
        "*",
        "",
    ] {
        let config = RqpConfig {
            allowlist: vec![entry.to_owned()],
            ..config()
        };
        let plan = plan_request(&config, &url(URL), P, None, None, false);
        assert!(!plan.rqp, "{entry}");
    }
    let empty = RqpConfig {
        allowlist: Vec::new(),
        ..config()
    };
    assert!(!plan_request(&empty, &url(URL), P, None, None, false).rqp);
}

/// Rule 5 (H-49): `http` only in a debug build with the app flag.
#[test]
fn rqp_navigation_request_http_only_in_a_debug_build_with_the_flag() {
    let http = "http://shop.example.com/catalog";
    let base = RqpConfig {
        allowlist: vec!["http://shop.example.com".to_owned(), ORIGIN.to_owned()],
        ..config()
    };
    for (build, allow_http, rqp) in [
        (Build::Release, false, false),
        (Build::Release, true, false),
        (Build::Debug, false, false),
        (Build::Debug, true, true),
    ] {
        let config = RqpConfig {
            build,
            allow_http,
            ..base.clone()
        };
        let plan = plan_request(&config, &url(http), P, None, None, false);
        assert_eq!(plan.rqp, rqp, "{build:?} {allow_http}");
        assert_eq!(plan.fields.is_empty(), !rqp);
        // `https` is allowed in every build.
        assert!(plan_request(&config, &url(URL), P, None, None, false).rqp);
    }
}

/// Rule 6 (H-68) and H-159: such a URL has no `ParsedUrl`, so no plan has
/// RQP fields for it; the adapter loads it normally.
#[test]
fn rqp_navigation_request_url_that_the_parser_rejects_has_no_plan() {
    assert_eq!(
        rivqen_url::parse("https://user:secret@shop.example.com/catalog").unwrap_err(),
        UrlError::UserInfo
    );
    assert_eq!(
        rivqen_url::parse("https://faß.example/catalog").unwrap_err(),
        UrlError::Host
    );
    assert_eq!(
        rivqen_url::parse("https://xn--fa-hia.example/catalog").unwrap_err(),
        UrlError::Host
    );
}

/// Rule 3 and H-81: S of another partition, or in `public` with the
/// setting off, is no snapshot.
#[test]
fn rqp_navigation_request_snapshot_of_another_partition_is_not_offered() {
    let id = "FX-RQ-C32-NONCE-ACCEPTED";
    for partition in [Partition::Scoped(Q), Partition::Public] {
        let s = snapshot(id, partition);
        let plan = plan(Some(&s), Some(nonce()), false);
        assert_eq!(plan.fields, first_visit_lines(), "{partition:?}");
        assert!(!plan.offered_delta);
        assert_eq!(plan.if_none_match, None);
    }
    // A public S with the setting on is offered.
    let s = snapshot(id, Partition::Public);
    let plan = plan_request(
        &public_config(),
        &url(URL),
        P,
        Some(&s),
        Some(nonce()),
        false,
    );
    assert!(plan.offered_delta);
    assert_eq!(plan.if_none_match, Some(s.meta.page_revision));
}

/// Rule 3: S of another cache key (another query, another path) is not
/// offered.
#[test]
fn rqp_navigation_request_snapshot_of_another_url_is_not_offered() {
    let s = snapshot("FX-RQ-C32-NONCE-ACCEPTED", Partition::Scoped(P));
    for other in [
        "https://shop.example.com/catalog?page=2",
        "https://shop.example.com/catalog/",
        "https://shop.example.com/other",
    ] {
        let plan = plan_request(&config(), &url(other), P, Some(&s), Some(nonce()), false);
        assert_eq!(plan.fields, first_visit_lines(), "{other}");
        assert!(!plan.offered_delta);
        assert_eq!(plan.if_none_match, None);
    }
    // The fragment is not part of the key.
    let plan = plan_request(
        &config(),
        &url("https://shop.example.com/catalog#top"),
        P,
        Some(&s),
        Some(nonce()),
        false,
    );
    assert!(plan.offered_delta);
}

/// A snapshot that breaks its invariant (more than 256 blocks) gives a
/// request without RQP fields (fail closed), never a partial offer.
#[test]
fn rqp_navigation_request_broken_snapshot_gives_a_normal_load() {
    let mut s = snapshot("FX-RQ-C32-NONCE-ACCEPTED", Partition::Scoped(P));
    let block = s.meta.blocks.first().cloned().unwrap();
    s.meta.blocks = vec![block; 257];
    let plan = plan(Some(&s), Some(nonce()), false);
    assert!(!plan.rqp);
    assert_eq!(plan.fields, Vec::new());
    assert!(!plan.offered_delta && plan.nonce.is_none() && plan.if_none_match.is_none());
    // Without a nonce the block list is not sent, so the request still has
    // its `If-None-Match`.
    let plan = rqp_navigation_support::plan(Some(&s), None, false);
    assert!(plan.rqp);
    assert_eq!(plan.if_none_match, Some(s.meta.page_revision));
}

#[test]
fn rqp_navigation_request_debug_has_no_field_value() {
    let id = "FX-RQ-C32-NONCE-ACCEPTED";
    let s = snapshot(id, Partition::Scoped(P));
    let plan = plan(Some(&s), Some(nonce_of(id)), false);
    let text = format!("{plan:?} {:?}", config());
    for secret in [
        s.meta.page_revision.to_string(),
        "8PHy8".to_owned(),
        NONCE_TEXT.to_owned(),
        "shop.example.com".to_owned(),
        "block-patch".to_owned(),
    ] {
        assert!(!text.contains(&secret), "{text}");
    }
}

/// DL-233 L-4: the plan keeps U of the request URL (without the
/// fragment), also for a request without RQP fields and for the fallback
/// load; `Debug` does not write it.
#[test]
fn rqp_navigation_request_plan_keeps_u_of_the_request() {
    let config = config();
    let s = snapshot("FX-RQ-C32-NONCE-ACCEPTED", Partition::Scoped(P));
    for (text, u) in [
        (URL, URL),
        (
            "https://SHOP.example.com:443/catalog?b=2#frag",
            "https://shop.example.com/catalog?b=2",
        ),
        ("https://pay.example.net/a#f", "https://pay.example.net/a"),
        (
            "http://shop.example.com/catalog",
            "http://shop.example.com/catalog",
        ),
    ] {
        for fallback in [false, true] {
            let plan = plan_request(&config, &url(text), P, Some(&s), Some(nonce()), fallback);
            assert_eq!(plan.url, u, "{text} {fallback}");
            assert!(!format!("{plan:?}").contains("example"), "{text}");
        }
    }
    // A snapshot that breaks its invariant gives a request without RQP
    // fields, with U.
    let mut broken = s;
    let block = broken.meta.blocks.first().cloned().unwrap();
    broken.meta.blocks = vec![block; 257];
    let plan = plan(Some(&broken), Some(nonce()), false);
    assert!(!plan.rqp);
    assert_eq!(plan.url, URL);
}
