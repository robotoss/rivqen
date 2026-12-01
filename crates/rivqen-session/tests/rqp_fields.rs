// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! The page fields of an RQP document (WP-09 S1, H-169): the filter of
//! legacy CL-21 without `Content-Type` (one test per refused kind), the
//! update by name of a `304`, the head gate, and (feature `legacy`) the
//! same answers as the legacy filter.

#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects
)]

use proptest::prelude::*;
use rivqen_model::http::FieldLine;
use rivqen_session::rqp::fields::{
    CL21_FIELDS, PROTECTED_FIELD_PREFIX, PROTECTED_FIELDS, RQP_ONLY_FIELDS, head_limits,
    is_protected_field, is_valid_field_line, merge_page_fields, page_fields, within_head_limits,
};

fn line(name: &str, value: &str) -> FieldLine {
    FieldLine::new(name, value)
}

fn pairs(fields: &[FieldLine]) -> Vec<(&str, &str)> {
    fields
        .iter()
        .map(|l| (l.name.as_str(), l.value.as_str()))
        .collect()
}

/// `name` in three spellings: as given, upper case, and mixed case.
fn spellings(name: &str) -> [String; 3] {
    let mixed: String = name
        .chars()
        .enumerate()
        .map(|(i, c)| {
            if i % 2 == 0 {
                c.to_ascii_uppercase()
            } else {
                c
            }
        })
        .collect();
    [name.to_owned(), name.to_ascii_uppercase(), mixed]
}

/// Only `x-keep` stays when `name` is refused.
fn assert_refused(name: &str) {
    for spelled in spellings(name) {
        let fields = [line(&spelled, "v"), line("x-keep", "k")];
        assert_eq!(pairs(&page_fields(&fields)), [("x-keep", "k")], "{spelled}");
    }
}

#[test]
fn rqp_fields_refuse_set_cookie() {
    assert_refused("set-cookie");
    assert_refused("set-cookie2");
}

#[test]
fn rqp_fields_refuse_hop_by_hop_fields() {
    for name in [
        "connection",
        "keep-alive",
        "proxy-connection",
        "te",
        "trailer",
        "transfer-encoding",
        "upgrade",
    ] {
        assert_refused(name);
    }
}

#[test]
fn rqp_fields_refuse_cache_fields() {
    for name in [
        "cache-control",
        "expires",
        "etag",
        "vary",
        "cdn-cache-control",
        "surrogate-control",
    ] {
        assert_refused(name);
    }
}

#[test]
fn rqp_fields_refuse_content_coding_and_length() {
    assert_refused("content-encoding");
    assert_refused("content-length");
}

#[test]
fn rqp_fields_refuse_content_type() {
    // H-66: the adapter sets `text/html` with `utf-8`.
    assert_refused("content-type");
}

#[test]
fn rqp_fields_refuse_the_legacy_control_fields() {
    for name in [
        "sonic-etag-key",
        "template-tag",
        "template-change",
        "cache-offline",
    ] {
        assert_refused(name);
    }
}

#[test]
fn rqp_fields_refuse_the_action_fields() {
    for name in [
        "clear-site-data",
        "refresh",
        "www-authenticate",
        "authentication-info",
    ] {
        assert_refused(name);
    }
}

#[test]
fn rqp_fields_refuse_every_listed_name() {
    for name in CL21_FIELDS.iter().chain(&RQP_ONLY_FIELDS) {
        assert_refused(name);
    }
}

#[test]
fn rqp_fields_refuse_the_names_that_connection_lists() {
    let fields = [
        line("Connection", " X-Hop ,\tx-other,, "),
        line("connection", "x-third"),
        line("X-Hop", "1"),
        line("x-other", "2"),
        line("X-THIRD", "3"),
        line("x-keep", "4"),
    ];
    assert_eq!(pairs(&page_fields(&fields)), [("x-keep", "4")]);
}

#[test]
fn rqp_fields_connection_never_refuses_a_protected_field() {
    let fields = [
        line(
            "Connection",
            "content-security-policy, Cross-Origin-Opener-Policy, x-hop",
        ),
        line("Content-Security-Policy", "default-src 'self'"),
        line("Cross-Origin-Opener-Policy", "same-origin"),
        line("x-hop", "1"),
    ];
    assert_eq!(
        pairs(&page_fields(&fields)),
        [
            ("content-security-policy", "default-src 'self'"),
            ("cross-origin-opener-policy", "same-origin"),
        ]
    );
}

/// DL-258: the security fields that the protected list got after the
/// security review of the S1 close.
const DL_258_FIELDS: [&str; 7] = [
    "feature-policy",
    "origin-agent-cluster",
    "document-policy",
    "document-isolation-policy",
    "integrity-policy",
    "x-xss-protection",
    "reporting-endpoints",
];

#[test]
fn rqp_fields_connection_never_refuses_the_dl_258_fields() {
    for name in DL_258_FIELDS {
        assert!(PROTECTED_FIELDS.contains(&name), "{name}");
        for spelled in spellings(name) {
            let fields = [
                line("Connection", &format!("x-hop, {spelled}")),
                line(&spelled, "v"),
                line("x-hop", "1"),
            ];
            assert_eq!(pairs(&page_fields(&fields)), [(name, "v")], "{spelled}");
        }
    }
}

#[test]
fn rqp_fields_sonic_etag_key_is_not_a_pointer() {
    // CL-21 drops the field that `sonic-etag-key` names; RQP drops the line
    // itself and keeps the named field.
    let fields = [line("sonic-etag-key", "x-tag"), line("x-tag", "1")];
    assert_eq!(pairs(&page_fields(&fields)), [("x-tag", "1")]);
}

#[test]
fn rqp_fields_refuse_a_line_that_is_not_a_valid_field_line() {
    for (name, value) in [
        ("", "v"),
        ("x bad", "v"),
        ("x:bad", "v"),
        ("x-\u{e9}", "v"),
        ("x-ok", "a\rb"),
        ("x-ok", "a\nb"),
        ("x-ok", "a\0b"),
        ("x-ok", "a\u{7f}b"),
    ] {
        let fields = [line(name, value), line("x-keep", "k")];
        assert_eq!(
            pairs(&page_fields(&fields)),
            [("x-keep", "k")],
            "{name:?}: {value:?}"
        );
    }
    assert!(is_valid_field_line(&line("x-ok", "a\tb \u{e9}")));
}

#[test]
fn rqp_fields_keep_the_security_fields() {
    let fields = [
        line("Content-Security-Policy", "default-src 'self'"),
        line("Content-Security-Policy-Report-Only", "default-src *"),
        line("Referrer-Policy", "no-referrer"),
        line("Permissions-Policy", "camera=()"),
        line("Cross-Origin-Embedder-Policy", "require-corp"),
        line("Cross-Origin-Resource-Policy", "same-origin"),
        line("X-Frame-Options", "DENY"),
        line("X-Content-Type-Options", "nosniff"),
        line("Strict-Transport-Security", "max-age=60"),
        line("Link", "</a.css>; rel=preload"),
    ];
    assert_eq!(page_fields(&fields).len(), fields.len());
}

#[test]
fn rqp_fields_lower_case_names_in_a_stable_order_by_name() {
    let fields = [
        line("X-B", "1"),
        line("x-a", "2"),
        line("x-b", "3"),
        line("X-A", "4"),
    ];
    assert_eq!(
        pairs(&page_fields(&fields)),
        [("x-a", "2"), ("x-a", "4"), ("x-b", "1"), ("x-b", "3")]
    );
}

#[test]
fn rqp_fields_protected_names() {
    for name in PROTECTED_FIELDS {
        assert!(is_protected_field(name), "{name}");
        assert!(is_protected_field(&name.to_ascii_uppercase()), "{name}");
    }
    assert!(is_protected_field("Cross-Origin-Opener-Policy"));
    assert!(is_protected_field(PROTECTED_FIELD_PREFIX));
    for name in [
        "cross-origin",
        "x-cross-origin-a",
        "content-type",
        " referrer-policy",
    ] {
        assert!(!is_protected_field(name), "{name}");
    }
}

#[test]
fn rqp_fields_merge_replaces_each_name_of_the_304() {
    let stored = [
        line("content-security-policy", "script-src 'nonce-a'"),
        line("content-security-policy", "img-src *"),
        line("referrer-policy", "no-referrer"),
    ];
    let response = [
        line("Content-Security-Policy", "script-src 'nonce-b'"),
        line("ETag", "\"r\""),
        line("Content-Type", "text/plain"),
        line("X-New", "1"),
    ];
    assert_eq!(
        pairs(&merge_page_fields(&stored, &response)),
        [
            ("content-security-policy", "script-src 'nonce-b'"),
            ("referrer-policy", "no-referrer"),
            ("x-new", "1"),
        ]
    );
}

#[test]
fn rqp_fields_merge_without_the_name_keeps_the_stored_lines() {
    let stored = [line("content-security-policy", "script-src 'nonce-a'")];
    assert_eq!(
        merge_page_fields(&stored, &[line("etag", "\"r\"")]),
        stored.to_vec()
    );
}

#[test]
fn rqp_fields_merge_filters_the_stored_lines_again() {
    // A damaged or old record: a stored line that never goes to the web
    // view or that is not a valid field line is dropped.
    let stored = [
        line("Set-Cookie", "a=1"),
        line("content-type", "text/html"),
        line("x-bad", "a\nb"),
        line("X-Keep", "k"),
    ];
    assert_eq!(pairs(&merge_page_fields(&stored, &[])), [("x-keep", "k")]);
}

#[test]
fn rqp_fields_head_gate_is_the_top_of_the_safe_range() {
    let (line_max, total_max) = head_limits();
    assert_eq!((line_max, total_max), (64 * 1024, 256 * 1024));
    // A line counts its name and its value.
    let at_line = line("x", &"v".repeat(line_max - 1));
    assert!(within_head_limits(std::slice::from_ref(&at_line)));
    let over_line = line("x", &"v".repeat(line_max));
    assert!(!within_head_limits(&[over_line]));
    let quarter = "v".repeat(total_max / 4 - 1);
    let mut at_total: Vec<FieldLine> = ["a", "b", "c", "d"]
        .iter()
        .map(|n| line(n, &quarter))
        .collect();
    assert!(within_head_limits(&at_total));
    at_total.push(line("e", ""));
    assert!(!within_head_limits(&at_total));
    assert!(within_head_limits(&[]));
}

/// Field names: the CL-21 names, the RQP names, the protected names and
/// others, in several spellings; also names that are not tokens.
fn name() -> impl Strategy<Value = String> {
    let mut known: Vec<&'static str> = CL21_FIELDS.to_vec();
    known.extend(RQP_ONLY_FIELDS);
    known.extend(PROTECTED_FIELDS);
    known.extend(["cross-origin-opener-policy", "x-a", "x-b", "link", "date"]);
    prop_oneof![
        3 => (prop::sample::select(known), any::<bool>()).prop_map(|(n, upper)| {
            if upper { n.to_ascii_uppercase() } else { n.to_owned() }
        }),
        1 => "[a-zA-Z: -]{0,6}",
    ]
}

fn value() -> impl Strategy<Value = String> {
    prop_oneof![
        3 => "[a-z0-9 ,'=-]{0,12}",
        1 => "[a-z\r\n\t\u{7f}]{0,4}",
        1 => (prop::sample::select(
                  vec!["x-a", "x-b", "content-security-policy", "etag", "reporting-endpoints"]),
              prop::sample::select(vec!["x-b", "link", "x-a"]))
            .prop_map(|(a, b)| format!("{a}, {b}")),
    ]
}

fn field_lines() -> impl Strategy<Value = Vec<FieldLine>> {
    prop::collection::vec((name(), value()), 0..12).prop_map(|lines| {
        lines
            .into_iter()
            .map(|(n, v)| FieldLine::new(n, v))
            .collect()
    })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    /// The output is valid, lower case, sorted, never a refused name, never
    /// longer than the input, and the filter of its own output is itself.
    #[test]
    fn rqp_fields_prop_page_fields_rules(fields in field_lines()) {
        let out = page_fields(&fields);
        prop_assert!(out.len() <= fields.len());
        for pair in out.windows(2) {
            prop_assert!(pair[0].name <= pair[1].name);
        }
        for l in &out {
            prop_assert!(is_valid_field_line(l));
            prop_assert_eq!(&l.name, &l.name.to_ascii_lowercase());
            prop_assert!(!CL21_FIELDS.contains(&l.name.as_str()));
            prop_assert!(!RQP_ONLY_FIELDS.contains(&l.name.as_str()));
        }
        prop_assert_eq!(page_fields(&out), out.clone());
        // Every valid protected line of the input stays.
        let protected = fields
            .iter()
            .filter(|l| is_valid_field_line(l) && is_protected_field(&l.name))
            .count();
        let kept = out.iter().filter(|l| is_protected_field(&l.name)).count();
        prop_assert_eq!(protected, kept);
    }

    /// The merge: every name of the page fields of the `304` has exactly
    /// its lines of the `304`; every other name has its stored lines.
    #[test]
    fn rqp_fields_prop_merge_by_name(stored in field_lines(), response in field_lines()) {
        let stored = page_fields(&stored);
        let update = page_fields(&response);
        let merged = merge_page_fields(&stored, &response);
        prop_assert!(merged.len() <= stored.len() + update.len());
        let of = |fields: &[FieldLine], name: &str| -> Vec<String> {
            fields.iter().filter(|l| l.name == name).map(|l| l.value.clone()).collect()
        };
        for l in &merged {
            let name = l.name.as_str();
            if update.iter().any(|u| u.name == name) {
                prop_assert_eq!(of(&merged, name), of(&update, name));
            } else {
                prop_assert_eq!(of(&merged, name), of(&stored, name));
            }
        }
        prop_assert_eq!(page_fields(&merged), merged);
    }
}

/// The same answers as the legacy filter of CL-21, without `Content-Type`,
/// the `sonic-etag-key` pointer and the protected names of DL-258 (module
/// documentation of `rqp::fields`): the two lists cannot drift apart while
/// both exist, other than by the names of DL-258.
#[cfg(feature = "legacy")]
mod legacy_equivalence {
    use proptest::prelude::*;
    use rivqen_model::http::FieldLine;
    use rivqen_session::rqp::fields as rqp;

    use super::{DL_258_FIELDS, field_lines};

    #[test]
    fn rqp_fields_lists_are_the_lists_of_cl_21() {
        use rivqen_proto_legacy::fields as legacy;
        assert_eq!(rqp::CL21_FIELDS, legacy::NOT_PAGE_FIELDS);
        // The legacy list, then the names of DL-258 (RQP only).
        let (cl21, dl258) = rqp::PROTECTED_FIELDS.split_at(legacy::PROTECTED_FIELDS.len());
        assert_eq!(cl21, legacy::PROTECTED_FIELDS);
        assert_eq!(dl258, DL_258_FIELDS);
        assert_eq!(rqp::PROTECTED_FIELD_PREFIX, legacy::PROTECTED_FIELD_PREFIX);
    }

    /// A name of DL-258 (protected in RQP only), ASCII case-insensitive.
    fn is_dl_258(name: &str) -> bool {
        DL_258_FIELDS.iter().any(|n| name.eq_ignore_ascii_case(n))
    }

    fn without_content_type(fields: Vec<FieldLine>) -> Vec<FieldLine> {
        fields
            .into_iter()
            .filter(|l| l.name != "content-type")
            .collect()
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(512))]

        #[test]
        fn rqp_fields_prop_same_as_the_legacy_filter(fields in field_lines()) {
            use rivqen_proto_legacy::fields as legacy;
            let fields: Vec<FieldLine> = fields
                .into_iter()
                .filter(|l| !l.is("sonic-etag-key") && !is_dl_258(&l.name))
                .collect();
            prop_assert_eq!(
                rqp::page_fields(&fields),
                without_content_type(legacy::page_fields(&fields))
            );
            for l in &fields {
                prop_assert_eq!(rqp::is_valid_field_line(l), legacy::is_valid_field_line(l));
                prop_assert_eq!(
                    rqp::is_protected_field(&l.name),
                    legacy::is_protected_field(&l.name)
                );
            }
        }
    }
}
