// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! A full document of an RQP navigation (negotiation section 6.3 item 3;
//! manifest and patch sections 1.4, 1.7 and 1.8; H-61 to H-64, H-67,
//! H-150, DL-177; WP-08 S3 T-01): `rqp_navigation_full_*`.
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
use rivqen_model::http::FieldLine;
use rivqen_session::rqp::navigation::{decide, plan_request};
use rivqen_session::rqp::types::{Build, Decision, Next, ResponseView, RqpConfig, RqpOutcome};
use rqp_navigation_support::{
    P, URL, body, config, expected_snapshot_member, fields, lines, nonce, plan, public_config,
    sha256_b64u, url, view,
};

const STORED: &str = "FX-RQ-C05-TYPE-UPPERCASE";
const PUBLIC: &str = "FX-RQ-C24-PUBLIC-NO-CREDENTIALS";

fn run(config: &RqpConfig, response: &ResponseView<'_>) -> Decision {
    let plan = plan_request(config, &url(URL), P, None, Some(nonce()), false);
    assert!(plan.rqp);
    decide(config, &plan, P, None, response)
}

fn assert_invalid(d: &Decision) {
    assert_eq!(d.outcome, RqpOutcome::Rejected);
    assert_eq!(d.error, Some(ErrorCode::ManifestInvalid));
    assert_eq!(d.next, Next::Show, "the document is shown as a normal page");
    assert!(!d.metric);
    assert!(
        d.snapshot.is_none() && !d.stored && d.patch.is_none(),
        "nothing stored"
    );
}

fn assert_normal(d: &Decision) {
    assert_eq!(d.outcome, RqpOutcome::Normal);
    assert_eq!(d.error, None);
    assert_eq!(d.next, Next::Show);
    assert!(!d.metric && d.snapshot.is_none() && !d.stored && d.patch.is_none());
}

#[test]
fn rqp_navigation_full_stored() {
    let (body, fields) = (body(STORED), fields(STORED));
    let d = run(&config(), &view(200, &fields, &body));
    assert_eq!(d.outcome, RqpOutcome::Stored);
    assert_eq!(d.error, None);
    assert_eq!(d.next, Next::Show);
    assert!(!d.metric && d.patch.is_none());
    assert!(d.stored, "no credentials: stored");
    let new = d.snapshot.expect("the protocol result");
    assert_eq!(new.partition, Partition::Scoped(P));
    assert_eq!(new.url, expected_snapshot_member(STORED, "url"));
    assert_eq!(
        new.meta.page_revision.to_string(),
        expected_snapshot_member(STORED, "page_revision")
    );
    assert_eq!(
        new.meta.template_revision.to_string(),
        expected_snapshot_member(STORED, "template_revision")
    );
    assert_eq!(
        sha256_b64u(&new.original),
        expected_snapshot_member(STORED, "document_sha256"),
        "O: F without the manifest element"
    );
    assert_eq!(new.meta.blocks.len(), new.analysis.blocks.len());
    assert_eq!(new.analysis.template_revision, new.meta.template_revision);
}

/// U of the snapshot is the final URL without the fragment (H-58).
#[test]
fn rqp_navigation_full_snapshot_has_the_key_of_the_final_url() {
    let (body, fields) = (body(STORED), fields(STORED));
    let d = run(
        &config(),
        &ResponseView {
            final_url: "https://SHOP.example.com:443/catalog?b=2#frag",
            redirected: true,
            ..view(200, &fields, &body)
        },
    );
    assert_eq!(d.outcome, RqpOutcome::Stored);
    assert_eq!(
        d.snapshot.unwrap().url,
        "https://shop.example.com/catalog?b=2"
    );
}

/// H-62: `Rq-Version: 1` and a final request with RQP fields.
#[test]
fn rqp_navigation_full_needs_rq_version_1_and_an_allowed_final_url() {
    let body = body(STORED);
    let without = lines(&[("content-type", "text/html; charset=utf-8")]);
    for version in ["2", "1.0", "\"1\"", "1, 1", "?1"] {
        let fields = lines(&[
            ("content-type", "text/html; charset=utf-8"),
            ("rq-version", version),
        ]);
        assert_normal(&run(&config(), &view(200, &fields, &body)));
    }
    assert_normal(&run(&config(), &view(200, &without, &body)));
    // Parameters are ignored (section 3.2).
    let param = lines(&[
        ("content-type", "text/html; charset=utf-8"),
        ("Rq-Version", "1;x=2"),
    ]);
    assert_eq!(
        run(&config(), &view(200, &param, &body)).outcome,
        RqpOutcome::Stored
    );
    let fields = fields(STORED);
    for final_url in [
        "https://pay.example.net/catalog",
        "https://shop.example.com.attacker.net/catalog",
        "http://shop.example.com/catalog",
        "https://user:secret@shop.example.com/catalog",
        "https://attacker.example\\@shop.example.com/catalog",
        "https://xn--fa-hia.example/catalog",
        "",
    ] {
        let d = run(
            &config(),
            &ResponseView {
                final_url,
                redirected: true,
                ..view(200, &fields, &body)
            },
        );
        assert_normal(&d);
    }
}

/// H-49: an `http` final URL in a debug build with the app flag.
#[test]
fn rqp_navigation_full_http_final_url_in_a_debug_build() {
    let (body, fields) = (body(STORED), fields(STORED));
    let debug = RqpConfig {
        allowlist: vec![
            "https://shop.example.com".to_owned(),
            "http://shop.example.com".to_owned(),
        ],
        build: Build::Debug,
        allow_http: true,
        ..config()
    };
    let response = ResponseView {
        final_url: "http://shop.example.com/catalog",
        redirected: true,
        ..view(200, &fields, &body)
    };
    // The manifest names the `https` origin: a manifest error.
    assert_invalid(&run(&debug, &response));
    let release = RqpConfig {
        build: Build::Release,
        ..debug
    };
    assert_normal(&run(&release, &response));
}

/// Manifest and patch section 1.7 item 6 (H-62, DL-038, DL-177): UTF-8
/// from the byte order mark or the `Content-Type`, before the manifest.
#[test]
fn rqp_navigation_full_utf8_check_comes_first() {
    for id in [
        "FX-RQ-C26-NO-CHARSET",
        "FX-RQ-C26-CHARSET-ISO-2022-JP",
        "FX-RQ-C26-TWO-CONTENT-TYPE-LINES",
    ] {
        let (body, fields) = (body(id), fields(id));
        assert_invalid(&run(&config(), &view(200, &fields, &body)));
    }
    for id in [
        "FX-RQ-C26-BOM-NO-CHARSET",
        "FX-RQ-C26-BOM-CHARSET-ISO-2022-JP",
    ] {
        let (body, fields) = (body(id), fields(id));
        let d = run(&config(), &view(200, &fields, &body));
        assert_eq!(d.outcome, RqpOutcome::Stored, "{id}");
        let new = d.snapshot.unwrap();
        assert!(
            new.original.starts_with(&[0xef, 0xbb, 0xbf]),
            "the BOM stays"
        );
    }
    // A valid F with a charset that is not UTF-8.
    let body = body(STORED);
    let latin = lines(&[
        ("content-type", "text/html; charset=iso-8859-1"),
        ("rq-version", "1"),
    ]);
    assert_invalid(&run(&config(), &view(200, &latin, &body)));
}

#[test]
fn rqp_navigation_full_manifest_invalid_shows_the_page_and_stores_nothing() {
    for id in [
        "FX-RQ-C13-TWO-MANIFESTS",
        "FX-RQ-C11-MANIFEST-OTHER-PAGE",
        "FX-RQ-C12-MANIFEST-IN-BODY",
        "FX-RQ-C21-HEAD-WHITESPACE",
        "FX-RQ-C17-MANIFEST-DUPLICATE-MEMBER",
    ] {
        let (body, fields) = (body(id), fields(id));
        let d = run(&config(), &view(200, &fields, &body));
        assert_invalid(&d);
    }
    // A body that is not a document.
    let fields = fields(STORED);
    for body in [&b""[..], b"\xff\xfe<html>", b"<html><head></head></html>"] {
        assert_invalid(&run(&config(), &view(200, &fields, body)));
    }
}

/// Manifest and patch section 1.4 (H-61 to H-64, H-67, H-81, DL-038).
#[test]
fn rqp_navigation_full_public_partition_only_under_every_condition() {
    let (body, fields) = (body(PUBLIC), fields(PUBLIC));
    let config = public_config();
    let d = run(&config, &view(200, &fields, &body));
    assert_eq!(d.snapshot.unwrap().partition, Partition::Public);
    assert_eq!(expected_snapshot_member(PUBLIC, "partition"), "public");

    let with = |extra: &[(&str, &str)]| -> Vec<FieldLine> {
        let mut out = fields.clone();
        out.extend(lines(extra));
        out
    };
    let cookie = with(&[("set-cookie", "a=1")]);
    let cookie2 = with(&[("SET-COOKIE2", "")]);
    let private = with(&[("cache-control", "private")]);
    let base = view(200, &fields, &body);
    for (name, response) in [
        (
            "redirect",
            ResponseView {
                redirected: true,
                ..base
            },
        ),
        (
            "hidden fields",
            ResponseView {
                fields_visible: false,
                ..base
            },
        ),
        (
            "unknown credentials",
            ResponseView {
                credentials: Credentials::Unknown,
                ..base
            },
        ),
        (
            "credentials",
            ResponseView {
                credentials: Credentials::Present,
                ..base
            },
        ),
        (
            "set-cookie",
            ResponseView {
                fields: &cookie,
                ..base
            },
        ),
        (
            "set-cookie2",
            ResponseView {
                fields: &cookie2,
                ..base
            },
        ),
        (
            "private",
            ResponseView {
                fields: &private,
                ..base
            },
        ),
    ] {
        let d = run(&config, &response);
        assert_eq!(d.outcome, RqpOutcome::Stored, "{name}");
        // DL-231 (a): the partition of the protocol result also when the
        // store rules do not allow the write.
        let new = d.snapshot.unwrap();
        assert_eq!(new.partition, Partition::Scoped(P), "{name}");
    }
    // The setting off (H-81), the origin not declared public, a manifest
    // without `"mode": "public"`.
    for config in [
        rqp_navigation_support::config(),
        RqpConfig {
            public_origins: Vec::new(),
            ..public_config()
        },
    ] {
        let d = run(&config, &base);
        assert_eq!(d.snapshot.unwrap().partition, Partition::Scoped(P));
    }
    let (private_body, private_fields) = (
        rqp_navigation_support::body(STORED),
        rqp_navigation_support::fields(STORED),
    );
    let d = run(&config, &view(200, &private_fields, &private_body));
    assert_eq!(d.snapshot.unwrap().partition, Partition::Scoped(P));
}

/// H-61: an explicit `Cache-Control: public` replaces known absent
/// credentials, but never a `Set-Cookie` (H-63).
#[test]
fn rqp_navigation_full_explicit_public_with_credentials() {
    let body = body(PUBLIC);
    let explicit = lines(&[
        ("content-type", "text/html; charset=utf-8"),
        ("rq-version", "1"),
        ("cache-control", "public, max-age=60"),
    ]);
    let config = RqpConfig {
        authenticated_cache: true,
        ..public_config()
    };
    let d = run(
        &config,
        &ResponseView {
            credentials: Credentials::Present,
            ..view(200, &explicit, &body)
        },
    );
    assert_eq!(d.snapshot.unwrap().partition, Partition::Public);
    // `public` with an argument or a syntax error is no explicit public;
    // `private` wins.
    for value in ["public=1", "public, max-age=\"x", "public, private"] {
        let other = lines(&[
            ("content-type", "text/html; charset=utf-8"),
            ("rq-version", "1"),
            ("cache-control", value),
        ]);
        let d = run(
            &config,
            &ResponseView {
                credentials: Credentials::Present,
                ..view(200, &other, &body)
            },
        );
        assert_eq!(d.outcome, RqpOutcome::Stored, "{value}");
        let new = d.snapshot.unwrap();
        assert_eq!(new.partition, Partition::Scoped(P), "{value}");
    }
}

/// H-150, DL-207: a credentialed RQP response is stored only with the
/// consent of the app and a valid `private` or `public` of the server.
#[test]
fn rqp_navigation_full_store_decision_with_the_consent_of_h150() {
    let body = body(STORED);
    let head = |cc: &str| {
        lines(&[
            ("content-type", "text/html; charset=utf-8"),
            ("rq-version", "1"),
            ("cache-control", cc),
        ])
    };
    let consent = RqpConfig {
        authenticated_cache: true,
        ..config()
    };
    let cases = [
        // (app consent, credentials, Cache-Control, stored)
        (false, Credentials::Absent, "no-cache", true),
        (false, Credentials::Unknown, "no-cache", false),
        (false, Credentials::Present, "private", false),
        (true, Credentials::Present, "no-cache", false),
        (true, Credentials::Unknown, "max-age=60", false),
        (true, Credentials::Present, "private", true),
        (true, Credentials::Unknown, "public", true),
        (true, Credentials::Present, "private, max-age=\"x", false),
        (true, Credentials::Absent, "no-store", false),
        (false, Credentials::Absent, "private, no-store", false),
    ];
    for (app, credentials, cc, stored) in cases {
        let config = if app { consent.clone() } else { config() };
        let fields = head(cc);
        let d = run(
            &config,
            &ResponseView {
                credentials,
                ..view(200, &fields, &body)
            },
        );
        assert_eq!(d.outcome, RqpOutcome::Stored, "{cc}");
        assert_eq!(d.error, None);
        // DL-231 (a): the snapshot is the protocol result; `stored` is the
        // store decision.
        assert!(d.snapshot.is_some(), "{cc}");
        assert_eq!(d.stored, stored, "{app} {credentials:?} {cc}");
    }
    // A `Set-Cookie` or hidden fields are credentials (H-62, H-64).
    let mut cookie = head("no-cache");
    cookie.push(FieldLine::new("Set-Cookie", "a=1"));
    let d = run(&config(), &view(200, &cookie, &body));
    assert!(d.snapshot.is_some() && !d.stored);
    let fields = head("no-cache");
    let d = run(
        &config(),
        &ResponseView {
            fields_visible: false,
            ..view(200, &fields, &body)
        },
    );
    assert!(d.snapshot.is_some() && !d.stored);
    // `Vary: *` is never stored.
    let mut vary = head("no-cache");
    vary.push(FieldLine::new("vary", "*"));
    let d = run(&config(), &view(200, &vary, &body));
    assert!(d.snapshot.is_some() && !d.stored);
    let mut vary = head("no-cache");
    vary.push(FieldLine::new("vary", "accept-language"));
    let d = run(&config(), &view(200, &vary, &body));
    assert!(d.snapshot.is_some() && d.stored);
}

/// Cache identity rule 4: a partition change cancels the session; the page
/// of the old partition is not shown and nothing is stored.
#[test]
fn rqp_navigation_full_partition_changed() {
    let (body, fields) = (body(STORED), fields(STORED));
    let d = run(
        &config(),
        &ResponseView {
            partition_changed: true,
            ..view(200, &fields, &body)
        },
    );
    assert_eq!(d.outcome, RqpOutcome::Rejected);
    assert_eq!(d.error, Some(ErrorCode::AuthPartitionChanged));
    assert_eq!(d.next, Next::WebviewLoad);
    assert!(d.snapshot.is_none() && !d.stored && d.patch.is_none());
    assert!(!d.metric);
}

/// DL-231 (g): the partition check of a full document comes before the
/// UTF-8 check and the manifest checks, so a document that would fail them
/// also gives `AUTH_PARTITION_CHANGED` and a web view load.
#[test]
fn rqp_navigation_full_partition_changed_comes_before_the_document_checks() {
    let fields = fields(STORED);
    let latin = lines(&[
        ("content-type", "text/html; charset=iso-8859-1"),
        ("rq-version", "1"),
    ]);
    let good = body(STORED);
    for (fields, body) in [
        (&fields, &b"<html><head></head></html>"[..]),
        (&latin, &good[..]),
    ] {
        let d = run(
            &config(),
            &ResponseView {
                partition_changed: true,
                ..view(200, fields, body)
            },
        );
        assert_eq!(d.outcome, RqpOutcome::Rejected);
        assert_eq!(d.error, Some(ErrorCode::AuthPartitionChanged));
        assert_eq!(d.next, Next::WebviewLoad);
        assert!(d.snapshot.is_none() && !d.stored);
    }
    // Without the change the same inputs are MANIFEST_INVALID.
    let d = run(&config(), &view(200, &latin, &good));
    assert_eq!(d.error, Some(ErrorCode::ManifestInvalid));
}

/// A full document needs the status `200`.
#[test]
fn rqp_navigation_full_needs_status_200() {
    let (body, fields) = (body(STORED), fields(STORED));
    for status in [201, 203, 206, 404, 500] {
        assert_normal(&run(&config(), &view(status, &fields, &body)));
    }
}

/// The fallback load accepts a full document (section 6.3 item 5).
#[test]
fn rqp_navigation_full_on_the_fallback_load() {
    let (body, fields) = (body(STORED), fields(STORED));
    let fallback = plan(None, None, true);
    let d = decide(&config(), &fallback, P, None, &view(200, &fields, &body));
    assert_eq!(d.outcome, RqpOutcome::Stored);
    assert!(d.snapshot.is_some() && d.stored);
}

/// DL-233 L-4 (H-67): a final U that is not U of the request is a redirect,
/// also when the adapter does not say so; the snapshot goes to the request
/// partition. A final URL with the same U (another form, a fragment) is no
/// redirect. L-5: the snapshot of a full document is not from a delta.
#[test]
fn rqp_navigation_full_final_u_other_than_the_request_u_is_a_redirect() {
    let (body, fields) = (body(PUBLIC), fields(PUBLIC));
    let config = public_config();
    let at = |final_url| ResponseView {
        final_url,
        redirected: false,
        ..view(200, &fields, &body)
    };
    for final_url in [
        "https://shop.example.com/catalog?b=2",
        "https://shop.example.com/catalog?",
    ] {
        let d = run(&config, &at(final_url));
        assert_eq!(d.outcome, RqpOutcome::Stored, "{final_url}");
        let new = d.snapshot.unwrap();
        assert_eq!(new.partition, Partition::Scoped(P), "{final_url}");
        assert!(!new.from_delta);
    }
    for final_url in [URL, "https://SHOP.example.com:443/catalog#frag"] {
        let new = run(&config, &at(final_url)).snapshot.unwrap();
        assert_eq!(new.partition, Partition::Public, "{final_url}");
        assert!(!new.from_delta, "a full document");
    }
    // The U of the plan is the input of the comparison.
    let mut plan = plan_request(&config, &url(URL), P, None, Some(nonce()), false);
    plan.url = "https://shop.example.com/other".to_owned();
    let d = decide(&config, &plan, P, None, &view(200, &fields, &body));
    assert_eq!(d.snapshot.unwrap().partition, Partition::Scoped(P));
}
