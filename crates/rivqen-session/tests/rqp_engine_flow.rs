// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! The event loop of the RQP session through the public API of
//! `rqp::engine` (WP-08 S4 T-01): the open, the lookup of S, the response,
//! the delivery, the cache write, the deadlines (FSM-05), the failures
//! (FSM-06), `Destroy` (FSM-04) and the partition change. Inputs come from
//! the RQP client fixtures.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::too_many_lines
)]

mod rqp_engine_support;
mod rqp_navigation_support;

use rivqen_cache::key::Partition;
use rivqen_cache::partition::Credentials;
use rivqen_cache::policy::Expires;
use rivqen_cache::txn::{Expect, TxnOp};
use rivqen_diff::rqp::PatchLimits;
use rivqen_model::error::ErrorCode;
use rivqen_model::time::{Instant, UnixTime};
use rivqen_session::common::{ExchangeId, TransportError};
use rivqen_session::rqp::engine::{RqpEffect, RqpEngine, RqpInput, RqpResponseHead};
use rivqen_session::rqp::fields::{merge_page_fields, page_fields};
use rivqen_session::rqp::navigation::plan_request;
use rivqen_session::rqp::record::{RequestValues, entry_key, stored_snapshot};
use rivqen_session::rqp::types::{Build, RqpOutcome};
use rivqen_template::limits::TemplateLimits;
use rqp_engine_support::{
    HEAD_MS, PUBLIC_EPOCH, REQUEST_EPOCH, SITE_EPOCH, TOTAL_MS, VERSION, WALL, apply,
    assert_lookup_opened, assert_request_writer, at, chunk, end, engine_config, entry_of, head,
    lookup, open_in, open_with, respond, results, sends, sent, shown, vary_key, writes,
};
use rqp_navigation_support::{
    ORIGIN, P, Q, URL, body, config, fields, lines, nonce, nonce_of, public_config, snapshot, url,
};

/// A full document that the client stores.
const STORED: &str = "FX-RQ-C05-TYPE-UPPERCASE";
/// A full document for the `public` partition.
const PUBLIC: &str = "FX-RQ-C24-PUBLIC-NO-CREDENTIALS";
/// A `304` without an `ETag` on a scoped S.
const NOT_MODIFIED: &str = "FX-RQ-C22-304-NO-ETAG";
/// A public S and its `304`.
const PUBLIC_304: &str = "FX-RQ-C27-PUBLIC-SNAPSHOT-304";
/// A delta that passes every check.
const DELTA: &str = "FX-RQ-C32-NONCE-ACCEPTED";
/// A delta with a script: `PATCH_CONTENT_REJECTED`, counts for the metric.
const SCRIPT: &str = "FX-RQ-C08-SCRIPT";

fn values() -> RequestValues<'static> {
    RequestValues {
        session_fields: &[],
        platform_fields: &[],
    }
}

fn scoped(id: &str) -> rivqen_session::rqp::types::StoredRqp {
    snapshot(id, Partition::Scoped(P))
}

/// The `304` field lines that confirm S of `id` with its strong tag.
fn confirm(id: &str) -> Vec<rivqen_model::http::FieldLine> {
    let s = scoped(id);
    lines(&[("etag", &format!("\"{}\"", s.meta.page_revision))])
}

fn closed_with(effects: &[RqpEffect], outcome: RqpOutcome, error: Option<ErrorCode>) {
    assert_eq!(
        effects.last(),
        Some(&RqpEffect::Closed),
        "the session closes: {effects:?}"
    );
    assert_eq!(
        results(effects).last(),
        Some(&(outcome, error)),
        "{effects:?}"
    );
}

// --- open -----------------------------------------------------------------

#[test]
fn rqp_engine_open_outside_the_allowlist_loads_normally() {
    let mut engine = RqpEngine::new(engine_config(config()));
    for text in [
        "https://pay.example.net/catalog",
        "http://shop.example.com/catalog",
        "https://www.shop.example.com/catalog",
    ] {
        let (id, effects) = engine.open(at(0), open_with(text, Some(nonce())));
        assert_eq!(effects, [RqpEffect::LoadUrl, RqpEffect::Closed], "{text}");
        assert_eq!(engine.handle(at(0), id, lookup(None, None)), []);
    }
}

#[test]
fn rqp_engine_open_http_only_in_a_debug_build_with_the_flag() {
    let http = "http://shop.example.com/catalog";
    let navigation = |build, allow_http| rivqen_session::rqp::types::RqpConfig {
        allowlist: vec!["http://shop.example.com".to_owned()],
        build,
        allow_http,
        ..config()
    };
    for (build, allow, opens) in [
        (Build::Release, true, false),
        (Build::Debug, false, false),
        (Build::Debug, true, true),
    ] {
        let mut engine = RqpEngine::new(engine_config(navigation(build, allow)));
        let (_, effects) = engine.open(at(0), open_with(http, None));
        assert_eq!(
            matches!(
                effects.as_slice(),
                [RqpEffect::Lookup { .. }, RqpEffect::ScheduleTimer(_)]
            ),
            opens,
            "{build:?} {allow}: {effects:?}"
        );
    }
}

#[test]
fn rqp_engine_open_gives_the_lookup_of_the_request_key() {
    let mut engine = RqpEngine::new(engine_config(config()));
    let (_, effects) = engine.open(at(0), open_with(URL, Some(nonce())));
    let request = Partition::Scoped(P);
    assert_eq!(
        effects,
        [
            RqpEffect::Lookup {
                request: (request, entry_key(request, &url(URL))),
                public: None,
            },
            RqpEffect::ScheduleTimer(Instant(HEAD_MS)),
        ]
    );
}

#[test]
fn rqp_engine_open_with_public_enabled_also_asks_for_the_public_key() {
    let mut engine = RqpEngine::new(engine_config(public_config()));
    let (_, effects) = engine.open(at(0), open_with(URL, Some(nonce())));
    let request = Partition::Scoped(P);
    assert_eq!(
        effects,
        [
            RqpEffect::Lookup {
                request: (request, entry_key(request, &url(URL))),
                public: Some((Partition::Public, entry_key(Partition::Public, &url(URL)))),
            },
            RqpEffect::ScheduleTimer(Instant(HEAD_MS)),
        ]
    );
}

#[test]
fn rqp_engine_open_over_max_sessions_loads_normally() {
    let mut engine = RqpEngine::new(engine_config(config()));
    let max = engine.config().max_sessions;
    let mut ids = Vec::new();
    for _ in 0..max {
        let (id, effects) = engine.open(at(0), open_with(URL, None));
        assert_lookup_opened(&effects, at(0));
        ids.push(id);
    }
    let (over, effects) = engine.open(at(0), open_with(URL, None));
    assert_eq!(effects, [RqpEffect::LoadUrl, RqpEffect::Closed]);
    assert!(!ids.contains(&over), "the id is new");
    assert_eq!(engine.handle(at(0), over, lookup(None, None)), []);
    // A closed session frees its place.
    let closed = engine.handle(at(0), ids[0], RqpInput::Destroy);
    assert_eq!(closed.last(), Some(&RqpEffect::Closed));
    let (_, effects) = engine.open(at(0), open_with(URL, None));
    assert_lookup_opened(&effects, at(0));
}

#[test]
fn rqp_engine_open_ids_are_never_used_again() {
    let mut engine = RqpEngine::new(engine_config(config()));
    let (a, _) = engine.open(at(0), open_with("https://pay.example.net/", None));
    let (b, _) = engine.open(at(0), open_with(URL, None));
    let (c, _) = engine.open(at(0), open_with(URL, None));
    assert!(a < b && b < c);
}

#[test]
fn rqp_engine_open_debug_writes_no_url_or_field_value() {
    let mut engine = RqpEngine::new(engine_config(config()));
    let mut open = open_with(URL, Some(nonce()));
    open.platform_fields = lines(&[("x-secret", "value-1234")]);
    let (id, _) = engine.open(at(0), open.clone());
    let effects = engine.handle(at(0), id, lookup(None, None));
    let text = format!("{engine:?} {open:?} {effects:?}");
    for secret in ["shop.example", "catalog", "value-1234", "x-secret", "rq-"] {
        assert!(!text.contains(secret), "{secret} in {text}");
    }
}

// --- lookup ---------------------------------------------------------------

#[test]
fn rqp_engine_lookup_without_s_sends_a_first_visit() {
    let (_, _, effects) = sent(config(), Some(nonce()), lookup(None, None));
    let plan = plan_request(&config(), &url(URL), P, None, Some(nonce()), false);
    assert_eq!(effects.len(), 2, "{effects:?}");
    let RqpEffect::Send(request) = &effects[0] else {
        panic!("{effects:?}");
    };
    assert_eq!(request.exchange, ExchangeId(0));
    assert_eq!(request.fields, plan.fields);
    assert!(!request.fallback);
    assert_eq!(effects[1], RqpEffect::ScheduleTimer(Instant(HEAD_MS)));
}

#[test]
fn rqp_engine_lookup_sends_the_validators_of_s() {
    let s = scoped(DELTA);
    let entry = entry_of(&s, &[]);
    let (_, _, effects) = sent(config(), Some(nonce_of(DELTA)), lookup(Some(entry), None));
    let plan = plan_request(
        &config(),
        &url(URL),
        P,
        Some(&s),
        Some(nonce_of(DELTA)),
        false,
    );
    assert!(plan.offered_delta);
    assert_eq!(sends(&effects)[0].fields, plan.fields);
}

#[test]
fn rqp_engine_lookup_sends_also_for_a_fresh_s() {
    // DL-234 (b): S4 always revalidates.
    let s = scoped(DELTA);
    let entry = entry_of(&s, &lines(&[("cache-control", "max-age=86400")]));
    let (_, _, effects) = sent(config(), Some(nonce_of(DELTA)), lookup(Some(entry), None));
    assert_eq!(sends(&effects).len(), 1);
    assert!(shown(&effects).is_none());
}

#[test]
fn rqp_engine_lookup_prefers_the_entry_of_the_request_partition() {
    let mine = scoped(NOT_MODIFIED);
    let shared = snapshot(PUBLIC_304, Partition::Public);
    assert_ne!(mine.meta.page_revision, shared.meta.page_revision);
    let answer = lookup(Some(entry_of(&mine, &[])), Some(entry_of(&shared, &[])));
    let (_, _, effects) = sent(public_config(), Some(nonce()), answer);
    let plan = plan_request(
        &public_config(),
        &url(URL),
        P,
        Some(&mine),
        Some(nonce()),
        false,
    );
    assert_eq!(sends(&effects)[0].fields, plan.fields);
}

#[test]
fn rqp_engine_lookup_uses_the_public_entry_without_a_request_entry() {
    let shared = snapshot(PUBLIC_304, Partition::Public);
    let answer = lookup(None, Some(entry_of(&shared, &[])));
    let (_, _, effects) = sent(public_config(), Some(nonce()), answer);
    let plan = plan_request(
        &public_config(),
        &url(URL),
        P,
        Some(&shared),
        Some(nonce()),
        false,
    );
    assert!(plan.if_none_match.is_some());
    assert_eq!(sends(&effects)[0].fields, plan.fields);
}

#[test]
fn rqp_engine_lookup_ignores_a_public_entry_that_it_did_not_ask_for() {
    let shared = snapshot(PUBLIC_304, Partition::Public);
    let answer = lookup(None, Some(entry_of(&shared, &[])));
    let (_, _, effects) = sent(config(), Some(nonce()), answer);
    let plan = plan_request(&config(), &url(URL), P, None, Some(nonce()), false);
    assert_eq!(sends(&effects)[0].fields, plan.fields);
}

#[test]
fn rqp_engine_lookup_an_entry_that_does_not_read_back_is_not_s() {
    let s = scoped(DELTA);
    let mut damaged = entry_of(&s, &[]);
    let mut page = damaged.body.page.as_slice().to_vec();
    page.extend_from_slice(b"<!-- x -->");
    damaged.body.page = rivqen_model::safe::PageBytes::new(page);
    // Another partition than the one of the session is not S either.
    let other = entry_of(&snapshot(DELTA, Partition::Scoped(Q)), &[]);
    for entry in [damaged, other] {
        let (_, _, effects) = sent(config(), Some(nonce()), lookup(Some(entry), None));
        let plan = plan_request(&config(), &url(URL), P, None, Some(nonce()), false);
        assert_eq!(sends(&effects)[0].fields, plan.fields, "a first visit");
    }
}

#[test]
fn rqp_engine_lookup_later_with_other_epochs_stops_the_session() {
    for (request, public, site) in [
        (REQUEST_EPOCH.0 + 1, PUBLIC_EPOCH.0, SITE_EPOCH.0),
        (REQUEST_EPOCH.0, PUBLIC_EPOCH.0, SITE_EPOCH.0 + 1),
    ] {
        let (mut engine, id, _) = sent(config(), None, lookup(None, None));
        let later = RqpInput::Lookup(Box::new(rivqen_session::rqp::engine::RqpLookup {
            request: None,
            public: None,
            request_epoch: rivqen_cache::txn::Epoch(request),
            public_epoch: rivqen_cache::txn::Epoch(public),
            site_epoch: rivqen_cache::txn::Epoch(site),
        }));
        let effects = engine.handle(at(10), id, later);
        assert_eq!(
            effects,
            [
                RqpEffect::LoadUrl,
                RqpEffect::Result {
                    outcome: RqpOutcome::Rejected,
                    error: Some(ErrorCode::AuthPartitionChanged),
                    replaced: false,
                },
                RqpEffect::Closed,
            ]
        );
        // No write after the stop.
        let body = body(STORED);
        assert_eq!(
            respond(&mut engine, id, 20, 0, 200, &fields(STORED), &body),
            []
        );
    }
}

#[test]
fn rqp_engine_lookup_later_with_the_same_epochs_changes_nothing() {
    let (mut engine, id, _) = sent(config(), None, lookup(None, None));
    assert_eq!(engine.handle(at(10), id, lookup(None, None)), []);
    let effects = respond(&mut engine, id, 20, 0, 200, &fields(STORED), &body(STORED));
    closed_with(&effects, RqpOutcome::Stored, None);
    assert_eq!(writes(&effects).len(), 1);
}

#[test]
fn rqp_engine_lookup_public_epoch_counts_only_with_the_public_lookup() {
    let other_public = || {
        RqpInput::Lookup(Box::new(rivqen_session::rqp::engine::RqpLookup {
            request: None,
            public: None,
            request_epoch: REQUEST_EPOCH,
            public_epoch: rivqen_cache::txn::Epoch(PUBLIC_EPOCH.0 + 1),
            site_epoch: SITE_EPOCH,
        }))
    };
    let (mut engine, id, _) = sent(config(), None, lookup(None, None));
    assert_eq!(engine.handle(at(10), id, other_public()), []);
    let (mut engine, id, _) = sent(public_config(), None, lookup(None, None));
    let effects = engine.handle(at(10), id, other_public());
    closed_with(
        &effects,
        RqpOutcome::Rejected,
        Some(ErrorCode::AuthPartitionChanged),
    );
}

// --- response -------------------------------------------------------------

#[test]
fn rqp_engine_response_full_document_shows_f() {
    let (mut engine, id, _) = sent(config(), Some(nonce()), lookup(None, None));
    let body = body(STORED);
    let effects = respond(&mut engine, id, 100, 0, 200, &fields(STORED), &body);
    assert_eq!(effects[0], RqpEffect::ScheduleTimer(Instant(TOTAL_MS)));
    assert_eq!(shown(&effects), Some(body.as_slice()), "F as it arrived");
    closed_with(&effects, RqpOutcome::Stored, None);
    assert!(!effects.contains(&RqpEffect::LoadUrl));
    assert_eq!(sends(&effects).len(), 0);
}

/// F of [`STORED`] with a manifest for `final_url` (its origin and path),
/// so that `decide` stores it from that URL.
fn document_for(final_url: &str) -> Vec<u8> {
    let text = String::from_utf8(body(STORED)).unwrap();
    let Ok(target) = rivqen_url::parse(final_url) else {
        return text.into_bytes();
    };
    let from = format!(r#""origin":"{ORIGIN}","path":"/catalog""#);
    assert!(text.contains(&from), "the manifest of {STORED}");
    let to = format!(
        r#""origin":"{}","path":"{}""#,
        target.origin(),
        target.path()
    );
    text.replace(&from, &to).into_bytes()
}

/// The effects of a full document from `final_url` with the redirect flag
/// `redirected` (its manifest names `final_url`), for a session to [`URL`]
/// with an allowlist of two origins.
fn full_document_from(final_url: &str, redirected: bool) -> Vec<RqpEffect> {
    let navigation = rivqen_session::rqp::types::RqpConfig {
        allowlist: vec![ORIGIN.to_owned(), OTHER_ORIGIN.to_owned()],
        ..config()
    };
    let (mut engine, id, _) = sent(navigation, Some(nonce()), lookup(None, None));
    let input = RqpInput::ResponseHead(Box::new(RqpResponseHead {
        exchange: ExchangeId(0),
        status: 200,
        fields: fields(STORED),
        final_url: final_url.to_owned(),
        redirected,
        fields_visible: true,
        credentials: Credentials::Absent,
    }));
    let mut effects = engine.handle(at(1), id, input);
    effects.extend(engine.handle(at(1), id, chunk(0, &document_for(final_url))));
    effects.extend(engine.handle(at(2), id, end(0)));
    effects
}

/// Another allowlisted origin.
const OTHER_ORIGIN: &str = "https://other.example.com";

#[test]
fn rqp_engine_response_redirected_full_document_is_not_shown() {
    // DL-238 M-1: F is shown with the URL of the session as its base URL,
    // so only F of that URL without a redirect is shown. Else the web view
    // loads the URL itself and follows the redirect with the real origin;
    // the result of the decision stays.
    for (final_url, redirected) in [
        (URL.to_owned(), true),                    // same URL, through a redirect
        (format!("{ORIGIN}/other"), true),         // same origin
        (format!("{OTHER_ORIGIN}/catalog"), true), // cross origin
        (format!("{ORIGIN}/other"), false),        // another final U, no flag
        ("not a url".to_owned(), false),           // a final URL that does not parse
    ] {
        let effects = full_document_from(&final_url, redirected);
        assert!(
            shown(&effects).is_none(),
            "{final_url} {redirected}: {effects:?}"
        );
        assert!(effects.contains(&RqpEffect::LoadUrl), "{effects:?}");
        assert_eq!(effects.last(), Some(&RqpEffect::Closed));
        let parses = rivqen_url::parse(&final_url).is_ok();
        let want = if parses {
            (RqpOutcome::Stored, None)
        } else {
            (RqpOutcome::Normal, None)
        };
        assert_eq!(results(&effects), [want], "{final_url} {redirected}");
    }
    // The same document of the URL of the session without a redirect is
    // shown.
    let effects = full_document_from(URL, false);
    assert_eq!(shown(&effects), Some(body(STORED).as_slice()));
    assert!(!effects.contains(&RqpEffect::LoadUrl));
}

#[test]
fn rqp_engine_response_body_in_chunks_is_the_whole_body() {
    let (mut engine, id, _) = sent(config(), Some(nonce()), lookup(None, None));
    let body = body(STORED);
    engine.handle(at(1), id, head(0, 200, &fields(STORED)));
    for part in body.chunks(7) {
        assert_eq!(engine.handle(at(2), id, chunk(0, part)), []);
    }
    let effects = engine.handle(at(3), id, end(0));
    assert_eq!(shown(&effects), Some(body.as_slice()));
}

#[test]
fn rqp_engine_response_of_another_exchange_gives_no_effect() {
    let (mut engine, id, _) = sent(config(), Some(nonce()), lookup(None, None));
    let body = body(STORED);
    assert_eq!(
        respond(&mut engine, id, 1, 5, 200, &fields(STORED), &body),
        [],
        "no exchange 5"
    );
    assert_eq!(
        engine.handle(
            at(1),
            id,
            RqpInput::TransportFailed {
                exchange: ExchangeId(5),
                error: TransportError::Read,
            }
        ),
        []
    );
    let effects = respond(&mut engine, id, 2, 0, 200, &fields(STORED), &body);
    closed_with(&effects, RqpOutcome::Stored, None);
}

#[test]
fn rqp_engine_response_bytes_before_the_head_and_a_second_head_give_no_effect() {
    let (mut engine, id, _) = sent(config(), Some(nonce()), lookup(None, None));
    let body = body(STORED);
    assert_eq!(engine.handle(at(1), id, chunk(0, b"junk")), []);
    assert_eq!(engine.handle(at(1), id, end(0)), [], "no head yet");
    let first = engine.handle(at(1), id, head(0, 200, &fields(STORED)));
    assert_eq!(first, [RqpEffect::ScheduleTimer(Instant(TOTAL_MS))]);
    assert_eq!(engine.handle(at(2), id, head(0, 304, &[])), []);
    engine.handle(at(2), id, chunk(0, &body));
    let effects = engine.handle(at(3), id, end(0));
    assert_eq!(shown(&effects), Some(body.as_slice()));
}

/// The engine configuration whose template limits have the document limit
/// `max_document_bytes` (the F limit is that plus 65 593 bytes, H-158).
fn with_document_limit(max_document_bytes: usize) -> rivqen_session::rqp::engine::RqpEngineConfig {
    let mut navigation = config();
    let t = *navigation.limits.template();
    navigation.limits = PatchLimits::new(
        navigation.limits.max_patch_bytes(),
        TemplateLimits::new(
            max_document_bytes,
            t.max_blocks(),
            t.max_block_bytes(),
            t.max_name_bytes(),
            t.max_open_elements(),
        ),
    );
    engine_config(navigation)
}

#[test]
fn rqp_engine_response_body_over_the_f_limit_loads_normally() {
    // DL-253: the engine buffers up to `max_full_bytes`; at the limit the
    // chunk gives no effect, one byte over ends the session at once.
    let config = with_document_limit(1_024);
    let limit = config.navigation.limits.template().max_full_bytes();
    assert_eq!(limit, 1_024 + 65_593);
    for (len, fits) in [(limit, true), (limit + 1, false)] {
        let mut engine = RqpEngine::new(config.clone());
        let (id, _) = engine.open(at(0), open_with(URL, Some(nonce())));
        engine.handle(at(0), id, lookup(None, None));
        engine.handle(at(1), id, head(0, 200, &fields(STORED)));
        // Two chunks: the check is on the sum, before the copy.
        let first = engine.handle(at(1), id, chunk(0, &vec![b'a'; len - 1]));
        assert_eq!(first, [], "under the limit");
        let effects = engine.handle(at(1), id, chunk(0, b"a"));
        if fits {
            assert_eq!(effects, [], "at the limit the session buffers");
        } else {
            assert_eq!(
                effects,
                [
                    RqpEffect::LoadUrl,
                    RqpEffect::Result {
                        outcome: RqpOutcome::Rejected,
                        error: Some(ErrorCode::DocumentTooLarge),
                        replaced: false,
                    },
                    RqpEffect::Closed,
                ]
            );
        }
    }
}

#[test]
fn rqp_engine_response_body_over_max_document_bytes_is_still_buffered() {
    // DL-253: `RqpEngineConfig::max_document_bytes` is not the buffer
    // limit: a valid F longer than it is stored and shown.
    let body = body(STORED);
    let mut config = engine_config(config());
    config.max_document_bytes = body.len() - 1;
    let mut engine = RqpEngine::new(config);
    let (id, _) = engine.open(at(0), open_with(URL, Some(nonce())));
    engine.handle(at(0), id, lookup(None, None));
    let effects = respond(&mut engine, id, 1, 0, 200, &fields(STORED), &body);
    closed_with(&effects, RqpOutcome::Stored, None);
    assert_eq!(shown(&effects), Some(body.as_slice()));
}

#[test]
fn rqp_engine_response_304_shows_s() {
    let s = scoped(NOT_MODIFIED);
    let (mut engine, id, _) = sent(
        config(),
        Some(nonce()),
        lookup(Some(entry_of(&s, &[])), None),
    );
    let effects = respond(&mut engine, id, 1, 0, 304, &confirm(NOT_MODIFIED), b"");
    assert_eq!(shown(&effects), Some(s.original.as_slice()), "S");
    closed_with(&effects, RqpOutcome::NotModified, None);
}

#[test]
fn rqp_engine_response_304_that_does_not_belong_to_s_loads_normally() {
    // No S: the request sent no `If-None-Match`.
    let (mut engine, id, _) = sent(config(), Some(nonce()), lookup(None, None));
    let effects = respond(&mut engine, id, 1, 0, 304, &[], b"");
    assert_eq!(
        effects[1..],
        [
            RqpEffect::LoadUrl,
            RqpEffect::Result {
                outcome: RqpOutcome::Normal,
                error: None,
                replaced: false,
            },
            RqpEffect::Closed,
        ]
    );
}

#[test]
fn rqp_engine_response_normal_page_and_invalid_manifest_load_normally() {
    let plain = lines(&[("content-type", "text/html; charset=utf-8")]);
    let mut no_version = fields(STORED);
    no_version.retain(|line| !line.is("rq-version"));
    for (fields, body, result) in [
        (plain, b"<p>hi</p>".to_vec(), (RqpOutcome::Normal, None)),
        (no_version, body(STORED), (RqpOutcome::Normal, None)),
        (
            fields("FX-RQ-C13-TWO-MANIFESTS"),
            body("FX-RQ-C13-TWO-MANIFESTS"),
            (RqpOutcome::Rejected, Some(ErrorCode::ManifestInvalid)),
        ),
    ] {
        let (mut engine, id, _) = sent(config(), Some(nonce()), lookup(None, None));
        let effects = respond(&mut engine, id, 1, 0, 200, &fields, &body);
        assert!(effects.contains(&RqpEffect::LoadUrl), "{effects:?}");
        assert!(shown(&effects).is_none());
        assert_eq!(writes(&effects).len(), 0);
        closed_with(&effects, result.0, result.1);
    }
}

#[test]
fn rqp_engine_response_delta_shows_p() {
    let s = scoped(DELTA);
    let answer = lookup(Some(entry_of(&s, &[])), None);
    let (mut engine, id, _) = sent(config(), Some(nonce_of(DELTA)), answer);
    let effects = respond(&mut engine, id, 1, 0, 200, &fields(DELTA), &body(DELTA));
    let document = shown(&effects).expect("P");
    assert_eq!(
        rqp_navigation_support::sha256_b64u(document),
        rqp_navigation_support::expected_snapshot_member(DELTA, "document_sha256")
    );
    closed_with(&effects, RqpOutcome::Patched, None);
}

#[test]
fn rqp_engine_response_rejected_delta_does_one_fallback_load() {
    let s = scoped("FX-RQ-C30-DELTA-ORDER");
    let answer = lookup(Some(entry_of(&s, &[])), None);
    let id_nonce = nonce_of("FX-RQ-C30-DELTA-ORDER");
    let (mut engine, id, _) = sent(config(), Some(id_nonce), answer);
    let delta_fields = fields("FX-RQ-C30-DELTA-ORDER");
    let delta_body = body("FX-RQ-C30-DELTA-ORDER");
    let effects = respond(&mut engine, id, 300, 0, 200, &delta_fields, &delta_body);
    let fallback = plan_request(&config(), &url(URL), P, None, None, true);
    assert_eq!(
        effects[1..],
        [
            RqpEffect::Result {
                outcome: RqpOutcome::Rejected,
                error: Some(ErrorCode::PatchInvalid),
                replaced: false,
            },
            RqpEffect::Send(rivqen_session::rqp::engine::RqpRequest {
                exchange: ExchangeId(1),
                fields: fallback.fields,
                fallback: true,
            }),
            RqpEffect::ScheduleTimer(Instant(300 + HEAD_MS)),
        ]
    );
    // A delta on the fallback load: `PATCH_INVALID`, a web view load, no
    // third send.
    let effects = respond(&mut engine, id, 400, 1, 200, &delta_fields, &delta_body);
    assert_eq!(sends(&effects).len(), 0);
    assert_eq!(
        effects[1..],
        [
            RqpEffect::LoadUrl,
            RqpEffect::Result {
                outcome: RqpOutcome::Rejected,
                error: Some(ErrorCode::PatchInvalid),
                replaced: false,
            },
            RqpEffect::Closed,
        ]
    );
}

#[test]
fn rqp_engine_response_fallback_load_full_document_shows_f() {
    let s = scoped("FX-RQ-C30-DELTA-ORDER");
    let answer = lookup(Some(entry_of(&s, &[])), None);
    let (mut engine, id, _) = sent(config(), Some(nonce_of("FX-RQ-C30-DELTA-ORDER")), answer);
    respond(
        &mut engine,
        id,
        1,
        0,
        200,
        &fields("FX-RQ-C30-DELTA-ORDER"),
        &body("FX-RQ-C30-DELTA-ORDER"),
    );
    // The older exchange gives no effect.
    assert_eq!(respond(&mut engine, id, 2, 0, 304, &[], b""), []);
    let body = body(STORED);
    let effects = respond(&mut engine, id, 3, 1, 200, &fields(STORED), &body);
    assert_eq!(shown(&effects), Some(body.as_slice()));
    closed_with(&effects, RqpOutcome::Stored, None);
}

#[test]
fn rqp_engine_response_metric_for_rejected_patch_content() {
    let s = scoped(SCRIPT);
    let answer = lookup(Some(entry_of(&s, &[])), None);
    let (mut engine, id, _) = sent(config(), Some(nonce_of(SCRIPT)), answer);
    let effects = respond(&mut engine, id, 1, 0, 200, &fields(SCRIPT), &body(SCRIPT));
    assert_eq!(
        effects[1..3],
        [
            RqpEffect::Metric(ErrorCode::PatchContentRejected),
            RqpEffect::Result {
                outcome: RqpOutcome::Rejected,
                error: Some(ErrorCode::PatchContentRejected),
                replaced: false,
            },
        ]
    );
    assert!(sends(&effects)[0].fallback);
    // No metric for another rejected delta.
    let s = scoped("FX-RQ-C30-DELTA-ORDER");
    let answer = lookup(Some(entry_of(&s, &[])), None);
    let (mut engine, id, _) = sent(config(), Some(nonce_of("FX-RQ-C30-DELTA-ORDER")), answer);
    let effects = respond(
        &mut engine,
        id,
        1,
        0,
        200,
        &fields("FX-RQ-C30-DELTA-ORDER"),
        &body("FX-RQ-C30-DELTA-ORDER"),
    );
    assert!(!effects.iter().any(|e| matches!(e, RqpEffect::Metric(_))));
}

// --- cache ----------------------------------------------------------------

#[test]
fn rqp_engine_cache_full_document_commit() {
    let (mut engine, id, _) = sent(config(), Some(nonce()), lookup(None, None));
    let body = body(STORED);
    let effects = respond(&mut engine, id, 2_000, 0, 200, &fields(STORED), &body);
    let [txn] = writes(&effects)[..] else {
        panic!("{effects:?}");
    };
    assert_request_writer(txn, Partition::Scoped(P));
    assert_eq!(txn.pre.entry, Expect::Absent, "no entry at the lookup");
    let entry = apply(txn, VERSION).expect("a replace");
    assert_eq!(entry.meta.policy.request_time, WALL, "the send time");
    assert_eq!(entry.meta.policy.response_time, UnixTime(WALL.0 + 2));
    // H-169: the page fields of the response (CL-21 without
    // `Content-Type`), the same lines that `Show` gives.
    assert_eq!(entry.body.fields, page_fields(&fields(STORED)));
    assert!(!entry.body.fields.iter().any(|l| l.is("content-type")));
    let Some(RqpEffect::Show { fields: shown, .. }) =
        effects.iter().find(|e| matches!(e, RqpEffect::Show { .. }))
    else {
        panic!("{effects:?}");
    };
    assert_eq!(*shown, entry.body.fields);
    let read = stored_snapshot(
        &entry,
        Partition::Scoped(P),
        &url(URL),
        &values(),
        &vary_key(),
        config().limits.template(),
    );
    assert!(read.is_some(), "the commit reads back as S");
}

#[test]
fn rqp_engine_cache_replace_expects_the_version_of_the_lookup() {
    let s = scoped(NOT_MODIFIED);
    let answer = lookup(Some(entry_of(&s, &[])), None);
    let (mut engine, id, _) = sent(config(), Some(nonce()), answer);
    let effects = respond(&mut engine, id, 1, 0, 200, &fields(STORED), &body(STORED));
    let [txn] = writes(&effects)[..] else {
        panic!("{effects:?}");
    };
    assert_eq!(txn.pre.entry, Expect::Version(VERSION));
}

#[test]
fn rqp_engine_cache_no_write_when_the_store_rules_refuse() {
    let mut no_store = fields(STORED);
    no_store.push(rivqen_model::http::FieldLine::new(
        "cache-control",
        "no-store",
    ));
    let (mut engine, id, _) = sent(config(), Some(nonce()), lookup(None, None));
    let effects = respond(&mut engine, id, 1, 0, 200, &no_store, &body(STORED));
    closed_with(&effects, RqpOutcome::Stored, None);
    assert!(shown(&effects).is_some());
    assert_eq!(writes(&effects).len(), 0);
}

#[test]
fn rqp_engine_cache_public_result_has_the_public_epoch() {
    let (mut engine, id, _) = sent(public_config(), Some(nonce()), lookup(None, None));
    let effects = respond(&mut engine, id, 1, 0, 200, &fields(PUBLIC), &body(PUBLIC));
    let [txn] = writes(&effects)[..] else {
        panic!("{effects:?}");
    };
    let TxnOp::Replace { meta, .. } = &txn.op else {
        panic!("a replace");
    };
    assert_eq!(meta.partition, Partition::Public);
    assert_request_writer(txn, Partition::Public);
}

#[test]
fn rqp_engine_cache_no_write_for_a_final_u_other_than_the_request_u() {
    let (mut engine, id, _) = sent(config(), Some(nonce()), lookup(None, None));
    let input = RqpInput::ResponseHead(Box::new(RqpResponseHead {
        exchange: ExchangeId(0),
        status: 200,
        fields: fields(STORED),
        final_url: format!("{ORIGIN}/other"),
        redirected: true,
        fields_visible: true,
        credentials: Credentials::Absent,
    }));
    engine.handle(at(1), id, input);
    engine.handle(at(1), id, chunk(0, &body(STORED)));
    let effects = engine.handle(at(1), id, end(0));
    assert!(writes(&effects).is_empty(), "the lookup read another key");
}

#[test]
fn rqp_engine_cache_patched_commit_on_the_base_of_s() {
    let s = scoped(DELTA);
    let base = entry_of(&s, &lines(&[("cache-control", "max-age=60")]));
    let answer = lookup(Some(base.clone()), None);
    let (mut engine, id, _) = sent(config(), Some(nonce_of(DELTA)), answer);
    let effects = respond(&mut engine, id, 3_000, 0, 200, &fields(DELTA), &body(DELTA));
    let [txn] = writes(&effects)[..] else {
        panic!("{effects:?}");
    };
    assert_request_writer(txn, Partition::Scoped(P));
    assert_eq!(txn.pre.entry, Expect::Version(VERSION));
    let entry = apply(txn, VERSION).expect("a replace");
    assert_eq!(
        entry.meta.policy.cache_control, base.meta.policy.cache_control,
        "H-157: the directives of S"
    );
    assert_eq!(entry.meta.policy.response_time, UnixTime(WALL.0 + 3));
    assert_ne!(entry.body.page, base.body.page, "P");
}

#[test]
fn rqp_engine_cache_304_refreshes_s() {
    let s = scoped(NOT_MODIFIED);
    let base = entry_of(&s, &lines(&[("cache-control", "max-age=60")]));
    let answer = lookup(Some(base.clone()), None);
    let (mut engine, id, _) = sent(config(), Some(nonce()), answer);
    let mut confirm = confirm(NOT_MODIFIED);
    confirm.push(rivqen_model::http::FieldLine::new(
        "date",
        "Sun, 06 Nov 1994 08:49:37 GMT",
    ));
    let effects = respond(&mut engine, id, 4_000, 0, 304, &confirm, b"");
    let [txn] = writes(&effects)[..] else {
        panic!("{effects:?}");
    };
    assert_request_writer(txn, Partition::Scoped(P));
    assert_eq!(txn.pre.entry, Expect::Version(VERSION));
    let entry = apply(txn, VERSION).expect("a replace");
    assert_eq!(entry.body.page, base.body.page, "the content stays");
    assert_eq!(entry.body.template, base.body.template);
    assert_eq!(entry.body.data, base.body.data);
    // H-169: the page fields of the `304` update the stored ones by name.
    assert_eq!(
        entry.body.fields,
        merge_page_fields(&base.body.fields, &confirm)
    );
    assert_eq!(entry.meta.validators, base.meta.validators);
    assert_eq!(entry.meta.vary, base.meta.vary);
    let policy = entry.meta.policy;
    assert_eq!(policy.cache_control, base.meta.policy.cache_control);
    assert_eq!(policy.expires, Expires::Absent);
    assert_eq!(policy.date, Some(UnixTime(784_111_777)));
    assert_eq!(policy.request_time, WALL);
    assert_eq!(policy.response_time, UnixTime(WALL.0 + 4));
}

#[test]
fn rqp_engine_cache_304_that_the_store_rules_refuse_removes_s() {
    let s = scoped(NOT_MODIFIED);
    let answer = lookup(Some(entry_of(&s, &[])), None);
    let (mut engine, id, _) = sent(config(), Some(nonce()), answer);
    let mut confirm = confirm(NOT_MODIFIED);
    confirm.push(rivqen_model::http::FieldLine::new(
        "cache-control",
        "no-store",
    ));
    let effects = respond(&mut engine, id, 1, 0, 304, &confirm, b"");
    assert_eq!(
        shown(&effects),
        Some(s.original.as_slice()),
        "S is still shown"
    );
    let [txn] = writes(&effects)[..] else {
        panic!("{effects:?}");
    };
    assert!(matches!(txn.op, TxnOp::Remove { .. }), "{:?}", txn.op);
    assert_eq!(txn.pre.entry, Expect::Version(VERSION));
    assert_request_writer(txn, Partition::Scoped(P));
}

/// The whole response of exchange 0 with the facts `visible` and
/// `credentials`: the effects of the head, the body and the end.
fn respond_facts(
    engine: &mut RqpEngine,
    id: rivqen_session::common::SessionId,
    status: u16,
    fields: &[rivqen_model::http::FieldLine],
    body: &[u8],
    visible: bool,
    credentials: Credentials,
) -> Vec<RqpEffect> {
    let input = RqpInput::ResponseHead(Box::new(RqpResponseHead {
        exchange: ExchangeId(0),
        status,
        fields: fields.to_vec(),
        final_url: URL.to_owned(),
        redirected: false,
        fields_visible: visible,
        credentials,
    }));
    let mut out = engine.handle(at(1), id, input);
    if !body.is_empty() {
        out.extend(engine.handle(at(1), id, chunk(0, body)));
    }
    out.extend(engine.handle(at(1), id, end(0)));
    out
}

#[test]
fn rqp_engine_cache_patched_result_that_the_store_rules_refuse_writes_nothing() {
    let s = scoped(DELTA);
    let answer = lookup(Some(entry_of(&s, &[])), None);
    let (mut engine, id, _) = sent(config(), Some(nonce_of(DELTA)), answer);
    // Credentials of an unknown kind and no consent of the app: P is shown
    // but not stored.
    let effects = respond_facts(
        &mut engine,
        id,
        200,
        &fields(DELTA),
        &body(DELTA),
        true,
        Credentials::Unknown,
    );
    assert!(shown(&effects).is_some(), "{effects:?}");
    closed_with(&effects, RqpOutcome::Patched, None);
    assert_eq!(writes(&effects).len(), 0, "{effects:?}");
}

#[test]
fn rqp_engine_cache_304_with_set_cookie_writes_nothing() {
    let s = scoped(NOT_MODIFIED);
    let answer = lookup(Some(entry_of(&s, &[])), None);
    let (mut engine, id, _) = sent(config(), Some(nonce()), answer);
    let mut fields = confirm(NOT_MODIFIED);
    fields.push(rivqen_model::http::FieldLine::new("set-cookie", "a=1"));
    let effects = respond_facts(
        &mut engine,
        id,
        304,
        &fields,
        b"",
        true,
        Credentials::Absent,
    );
    assert_eq!(shown(&effects), Some(s.original.as_slice()));
    closed_with(&effects, RqpOutcome::NotModified, None);
    assert_eq!(writes(&effects).len(), 0, "{effects:?}");
}

#[test]
fn rqp_engine_cache_304_with_hidden_fields_writes_nothing() {
    let s = scoped(NOT_MODIFIED);
    let answer = lookup(Some(entry_of(&s, &[])), None);
    let (mut engine, id, _) = sent(config(), Some(nonce()), answer);
    let fields = confirm(NOT_MODIFIED);
    let effects = respond_facts(
        &mut engine,
        id,
        304,
        &fields,
        b"",
        false,
        Credentials::Absent,
    );
    assert_eq!(shown(&effects), Some(s.original.as_slice()));
    closed_with(&effects, RqpOutcome::NotModified, None);
    assert_eq!(writes(&effects).len(), 0, "{effects:?}");
}

#[test]
fn rqp_engine_cache_credentialed_304_without_consent_writes_nothing() {
    let s = scoped(NOT_MODIFIED);
    let answer = lookup(Some(entry_of(&s, &[])), None);
    let (mut engine, id, _) = sent(config(), Some(nonce()), answer);
    let input = RqpInput::ResponseHead(Box::new(RqpResponseHead {
        exchange: ExchangeId(0),
        status: 304,
        fields: confirm(NOT_MODIFIED),
        final_url: URL.to_owned(),
        redirected: false,
        fields_visible: true,
        credentials: Credentials::Unknown,
    }));
    engine.handle(at(1), id, input);
    let effects = engine.handle(at(1), id, end(0));
    assert_eq!(shown(&effects), Some(s.original.as_slice()));
    closed_with(&effects, RqpOutcome::NotModified, None);
    assert_eq!(writes(&effects).len(), 0, "S stays as it is");
}

#[test]
fn rqp_engine_cache_304_on_a_public_s_writes_only_under_rqp25() {
    let shared = snapshot(PUBLIC_304, Partition::Public);
    let etag = format!("\"{}\"", shared.meta.page_revision);
    for (extra, writes_s) in [
        (None, true),
        (Some(("set-cookie", "a=1")), false),
        (Some(("cache-control", "private")), false),
    ] {
        let answer = lookup(None, Some(entry_of(&shared, &[])));
        let (mut engine, id, _) = sent(public_config(), Some(nonce()), answer);
        let mut fields = lines(&[("etag", &etag)]);
        if let Some((name, value)) = extra {
            fields.push(rivqen_model::http::FieldLine::new(name, value));
        }
        let effects = respond(&mut engine, id, 1, 0, 304, &fields, b"");
        assert_eq!(
            shown(&effects),
            Some(shared.original.as_slice()),
            "{extra:?}"
        );
        closed_with(&effects, RqpOutcome::NotModified, None);
        let txns = writes(&effects);
        assert_eq!(txns.len(), usize::from(writes_s), "{extra:?}: {effects:?}");
        for txn in txns {
            let TxnOp::Replace { meta, .. } = &txn.op else {
                panic!("a replace");
            };
            assert_eq!(meta.partition, Partition::Public, "a 304 never moves S");
            assert_request_writer(txn, Partition::Public);
        }
    }
}

#[test]
fn rqp_engine_cache_304_on_a_public_s_after_a_redirect_writes_nothing() {
    let shared = snapshot(PUBLIC_304, Partition::Public);
    let etag = format!("\"{}\"", shared.meta.page_revision);
    let answer = lookup(None, Some(entry_of(&shared, &[])));
    let (mut engine, id, _) = sent(public_config(), Some(nonce()), answer);
    let input = RqpInput::ResponseHead(Box::new(RqpResponseHead {
        exchange: ExchangeId(0),
        status: 304,
        fields: lines(&[("etag", &etag)]),
        final_url: URL.to_owned(),
        redirected: true,
        fields_visible: true,
        credentials: Credentials::Absent,
    }));
    engine.handle(at(1), id, input);
    let effects = engine.handle(at(1), id, end(0));
    closed_with(&effects, RqpOutcome::NotModified, None);
    assert_eq!(writes(&effects).len(), 0);
}

// --- deadlines ------------------------------------------------------------

#[test]
fn rqp_engine_deadline_of_the_head() {
    let (mut engine, id, effects) = sent(config(), None, lookup(None, None));
    assert_eq!(effects[1], RqpEffect::ScheduleTimer(Instant(HEAD_MS)));
    assert_eq!(engine.handle(at(HEAD_MS - 1), id, RqpInput::Tick), []);
    let effects = engine.handle(at(HEAD_MS), id, RqpInput::Tick);
    assert_eq!(
        effects,
        [
            RqpEffect::LoadUrl,
            RqpEffect::Result {
                outcome: RqpOutcome::Rejected,
                error: Some(ErrorCode::TimeoutFirstByte),
                replaced: false,
            },
            RqpEffect::Closed,
        ]
    );
    assert_eq!(engine.handle(at(HEAD_MS + 1), id, RqpInput::Tick), []);
}

#[test]
fn rqp_engine_deadline_of_the_body() {
    let (mut engine, id, _) = sent(config(), None, lookup(None, None));
    let effects = engine.handle(at(10), id, head(0, 200, &fields(STORED)));
    assert_eq!(effects, [RqpEffect::ScheduleTimer(Instant(TOTAL_MS))]);
    assert_eq!(
        engine.handle(at(HEAD_MS + 10), id, RqpInput::Tick),
        [],
        "the head deadline no longer counts"
    );
    assert_eq!(engine.handle(at(TOTAL_MS - 1), id, RqpInput::Tick), []);
    let effects = engine.handle(at(TOTAL_MS), id, RqpInput::Tick);
    assert_eq!(
        effects,
        [
            RqpEffect::LoadUrl,
            RqpEffect::Result {
                outcome: RqpOutcome::Rejected,
                error: Some(ErrorCode::TimeoutTotal),
                replaced: false,
            },
            RqpEffect::Closed,
        ]
    );
}

#[test]
fn rqp_engine_deadline_counts_from_the_send_of_the_fallback_load() {
    let s = scoped("FX-RQ-C30-DELTA-ORDER");
    let answer = lookup(Some(entry_of(&s, &[])), None);
    let (mut engine, id, _) = sent(config(), Some(nonce_of("FX-RQ-C30-DELTA-ORDER")), answer);
    let effects = respond(
        &mut engine,
        id,
        700,
        0,
        200,
        &fields("FX-RQ-C30-DELTA-ORDER"),
        &body("FX-RQ-C30-DELTA-ORDER"),
    );
    assert_eq!(
        effects.last(),
        Some(&RqpEffect::ScheduleTimer(Instant(700 + HEAD_MS)))
    );
    assert_eq!(engine.handle(at(700 + HEAD_MS - 1), id, RqpInput::Tick), []);
    let effects = engine.handle(at(700 + HEAD_MS), id, RqpInput::Tick);
    closed_with(
        &effects,
        RqpOutcome::Rejected,
        Some(ErrorCode::TimeoutFirstByte),
    );
}

// DL-238 L-2: the lookup deadline.

#[test]
fn rqp_engine_deadline_lookup_is_scheduled_at_the_open() {
    let mut engine = RqpEngine::new(engine_config(config()));
    let (_, effects) = engine.open(at(250), open_with(URL, None));
    assert_eq!(effects[1], RqpEffect::ScheduleTimer(Instant(250 + HEAD_MS)));
    // The end of the clock saturates.
    let end = rivqen_session::common::Now {
        mono: Instant(u64::MAX - 1),
        wall: WALL,
    };
    let (_, effects) = engine.open(end, open_with(URL, None));
    assert_eq!(effects[1], RqpEffect::ScheduleTimer(Instant(u64::MAX)));
}

#[test]
fn rqp_engine_deadline_lookup_tick_before_it_gives_nothing() {
    let mut engine = RqpEngine::new(engine_config(config()));
    let (id, _) = engine.open(at(100), open_with(URL, None));
    assert_eq!(engine.handle(at(100), id, RqpInput::Tick), []);
    assert_eq!(engine.handle(at(100 + HEAD_MS - 1), id, RqpInput::Tick), []);
    // The session still waits for its lookup.
    let effects = engine.handle(at(100 + HEAD_MS - 1), id, lookup(None, None));
    assert_eq!(sends(&effects).len(), 1, "{effects:?}");
}

#[test]
fn rqp_engine_deadline_lookup_tick_at_or_after_it_loads_normally() {
    for late in [0, 1, 60_000] {
        let mut engine = RqpEngine::new(engine_config(config()));
        let (id, _) = engine.open(at(100), open_with(URL, Some(nonce())));
        let effects = engine.handle(at(100 + HEAD_MS + late), id, RqpInput::Tick);
        assert_eq!(
            effects,
            [
                RqpEffect::LoadUrl,
                RqpEffect::Result {
                    outcome: RqpOutcome::Rejected,
                    error: Some(ErrorCode::StorageUnavailable),
                    replaced: false,
                },
                RqpEffect::Closed,
            ],
            "{late}"
        );
        // The session is closed: a late answer and every other input
        // give no effect.
        assert_eq!(engine.handle(at(200 + HEAD_MS), id, lookup(None, None)), []);
        assert_eq!(engine.handle(at(200 + HEAD_MS), id, RqpInput::Tick), []);
    }
}

#[test]
fn rqp_engine_deadline_lookup_no_longer_counts_after_the_answer() {
    // The answer replaces the lookup deadline with the head deadline of
    // the send.
    let mut engine = RqpEngine::new(engine_config(config()));
    let (id, _) = engine.open(at(0), open_with(URL, None));
    let effects = engine.handle(at(HEAD_MS / 2), id, lookup(None, None));
    assert_eq!(
        effects[1],
        RqpEffect::ScheduleTimer(Instant(HEAD_MS / 2 + HEAD_MS))
    );
    assert_eq!(engine.handle(at(HEAD_MS), id, RqpInput::Tick), []);
}

#[test]
fn rqp_engine_deadline_at_the_end_of_the_clock_saturates() {
    let mut engine = RqpEngine::new(engine_config(config()));
    let (id, _) = engine.open(at(0), open_with(URL, None));
    let start = rivqen_session::common::Now {
        mono: Instant(u64::MAX - 1),
        wall: WALL,
    };
    let effects = engine.handle(start, id, lookup(None, None));
    assert_eq!(effects[1], RqpEffect::ScheduleTimer(Instant(u64::MAX)));
}

// --- failures -------------------------------------------------------------

fn failed(error: TransportError) -> RqpInput {
    RqpInput::TransportFailed {
        exchange: ExchangeId(0),
        error,
    }
}

#[test]
fn rqp_engine_failure_before_the_head_loads_normally() {
    for (error, code) in [
        (TransportError::Refused, ErrorCode::TransportDisconnected),
        (TransportError::Connection, ErrorCode::TransportDisconnected),
        (TransportError::Read, ErrorCode::TransportDisconnected),
        (TransportError::Tls, ErrorCode::TlsError),
    ] {
        let (mut engine, id, _) = sent(config(), None, lookup(None, None));
        let effects = engine.handle(at(1), id, failed(error));
        assert_eq!(
            effects,
            [
                RqpEffect::LoadUrl,
                RqpEffect::Result {
                    outcome: RqpOutcome::Rejected,
                    error: Some(code),
                    replaced: false,
                },
                RqpEffect::Closed,
            ]
        );
    }
}

#[test]
fn rqp_engine_failure_after_the_head_loads_normally() {
    let (mut engine, id, _) = sent(config(), None, lookup(None, None));
    engine.handle(at(1), id, head(0, 200, &fields(STORED)));
    engine.handle(at(1), id, chunk(0, b"<!DOCTYPE html>"));
    let effects = engine.handle(at(2), id, failed(TransportError::Read));
    assert!(shown(&effects).is_none() && writes(&effects).is_empty());
    closed_with(
        &effects,
        RqpOutcome::Rejected,
        Some(ErrorCode::TransportDisconnected),
    );
    assert_eq!(effects[0], RqpEffect::LoadUrl);
}

#[test]
fn rqp_engine_failure_on_the_fallback_load_loads_normally() {
    let s = scoped("FX-RQ-C30-DELTA-ORDER");
    let answer = lookup(Some(entry_of(&s, &[])), None);
    let (mut engine, id, _) = sent(config(), Some(nonce_of("FX-RQ-C30-DELTA-ORDER")), answer);
    respond(
        &mut engine,
        id,
        1,
        0,
        200,
        &fields("FX-RQ-C30-DELTA-ORDER"),
        &body("FX-RQ-C30-DELTA-ORDER"),
    );
    assert_eq!(
        engine.handle(at(2), id, failed(TransportError::Read)),
        [],
        "the first exchange ended"
    );
    let effects = engine.handle(
        at(2),
        id,
        RqpInput::TransportFailed {
            exchange: ExchangeId(1),
            error: TransportError::Tls,
        },
    );
    assert_eq!(effects[0], RqpEffect::LoadUrl);
    closed_with(&effects, RqpOutcome::Rejected, Some(ErrorCode::TlsError));
}

// --- Destroy and the partition change --------------------------------------

#[test]
fn rqp_engine_partition_destroy_gives_the_result_then_closed() {
    let mut engine = RqpEngine::new(engine_config(config()));
    let (id, _) = engine.open(at(0), open_with(URL, None));
    let effects = engine.handle(at(1), id, RqpInput::Destroy);
    assert_eq!(
        effects,
        [
            RqpEffect::Result {
                outcome: RqpOutcome::Normal,
                error: None,
                replaced: false,
            },
            RqpEffect::Closed,
        ]
    );
    for input in [lookup(None, None), RqpInput::Tick, RqpInput::Destroy] {
        assert_eq!(engine.handle(at(2), id, input), []);
    }
}

#[test]
fn rqp_engine_partition_destroy_after_a_result_gives_only_closed() {
    let s = scoped("FX-RQ-C30-DELTA-ORDER");
    let answer = lookup(Some(entry_of(&s, &[])), None);
    let (mut engine, id, _) = sent(config(), Some(nonce_of("FX-RQ-C30-DELTA-ORDER")), answer);
    respond(
        &mut engine,
        id,
        1,
        0,
        200,
        &fields("FX-RQ-C30-DELTA-ORDER"),
        &body("FX-RQ-C30-DELTA-ORDER"),
    );
    assert_eq!(
        engine.handle(at(2), id, RqpInput::Destroy),
        [RqpEffect::Closed]
    );
    assert_eq!(
        respond(&mut engine, id, 3, 1, 200, &fields(STORED), &body(STORED)),
        []
    );
}

#[test]
fn rqp_engine_partition_changed_stops_every_session_of_the_partition() {
    let mut engine = RqpEngine::new(engine_config(config()));
    let (a, _) = engine.open(at(0), open_in(P, None));
    let (b, _) = engine.open(at(0), open_in(Q, None));
    let (c, _) = engine.open(at(0), open_in(P, None));
    engine.handle(at(0), c, lookup(None, None));
    let stopped = engine.partition_changed(at(1), P);
    let stop = vec![
        RqpEffect::LoadUrl,
        RqpEffect::Result {
            outcome: RqpOutcome::Rejected,
            error: Some(ErrorCode::AuthPartitionChanged),
            replaced: false,
        },
        RqpEffect::Closed,
    ];
    assert_eq!(stopped, [(a, stop.clone()), (c, stop)]);
    assert_eq!(engine.handle(at(2), a, lookup(None, None)), []);
    assert_eq!(
        respond(&mut engine, c, 2, 0, 200, &fields(STORED), &body(STORED)),
        []
    );
    assert_eq!(engine.partition_changed(at(3), P), []);
    // The session of Q goes on.
    let effects = engine.handle(at(2), b, lookup(None, None));
    assert_eq!(sends(&effects).len(), 1);
}
