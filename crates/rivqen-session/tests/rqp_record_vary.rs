// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! The `Vary` entries of the RQP record (H-160, DL-231 (f); WP-08 S3
//! T-04): a full document stores the entries of its response with keyed
//! digests, a patched snapshot keeps the entries of S, `Vary: *` stores
//! nothing, and an entry is S only for a request with the same values.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects
)]

use hmac::{Hmac, KeyInit, Mac};
use proptest::prelude::*;
use rivqen_cache::key::{Partition, VaryDigest, VaryEntry};
use rivqen_cache::txn::{
    CacheTransaction, EntryMeta, EntryVersion, Epoch, Expect, SnapshotBody, StoredEntry, TxnOp,
};
use rivqen_model::http::FieldLine;
use rivqen_model::ids::PartitionId;
use rivqen_model::safe::Secret;
use rivqen_model::time::UnixTime;
use rivqen_session::rqp::record::{
    Freshness, RequestValues, VaryKey, WriteBasis, commit, entry_key, stored_snapshot,
};
use rivqen_session::rqp::types::NewSnapshot;
use rivqen_template::limits::TemplateLimits;
use rivqen_template::rqp::split_rqp;
use sha2::Sha256;

const PAGE: &str = "<!DOCTYPE html>\n<html>\n<head>\n  <title data-rq-block=\"title\">Shop</title>\n</head>\n<body>\n  <p data-rq-block=\"price\">120.00</p>\n</body>\n</html>\n";
const URL: &str = "https://shop.example/catalog?id=7";
const HOST: &str = "shop.example";
const NOW: UnixTime = UnixTime(1_800_000_000);

fn key_bytes() -> [u8; 32] {
    core::array::from_fn(|n| u8::try_from(n).unwrap())
}

fn vary_key() -> VaryKey {
    VaryKey(Secret::new(key_bytes()))
}

fn me() -> Partition {
    Partition::Scoped(PartitionId::from_bytes([1; 32]))
}

fn url() -> rivqen_url::ParsedUrl {
    rivqen_url::parse(URL).unwrap()
}

fn line(name: &str, value: &str) -> FieldLine {
    FieldLine::new(name, value)
}

fn values<'a>(session: &'a [FieldLine], platform: &'a [FieldLine]) -> RequestValues<'a> {
    RequestValues {
        session_fields: session,
        platform_fields: platform,
    }
}

fn snapshot() -> NewSnapshot {
    let analysis = split_rqp(PAGE.as_bytes(), &TemplateLimits::default()).unwrap();
    let meta = rivqen_proto::types::SnapshotMeta {
        template_revision: analysis.template_revision,
        page_revision: analysis.page_revision(None, None),
        blocks: analysis
            .blocks
            .iter()
            .map(|block| block.descriptor.clone())
            .collect(),
        policy: None,
        limits: None,
    };
    NewSnapshot {
        partition: me(),
        url: url().binding_url().to_owned(),
        original: PAGE.as_bytes().to_vec(),
        analysis,
        meta,
        from_delta: false,
    }
}

/// The snapshot as the result of a delta (DL-233 L-5).
fn patched_snapshot() -> NewSnapshot {
    NewSnapshot {
        from_delta: true,
        ..snapshot()
    }
}

fn basis() -> WriteBasis {
    WriteBasis {
        request_partition: PartitionId::from_bytes([1; 32]),
        target: me(),
        key: entry_key(me(), &url()),
        request_epoch: Epoch(1),
        target_epoch: Epoch(1),
        site_epoch: Epoch(1),
        expect: Expect::Any,
    }
}

fn full(fields: &[FieldLine]) -> Freshness<'_> {
    Freshness::Response {
        fields,
        request_time: NOW,
        response_time: NOW.plus(1),
    }
}

fn replaced(txn: Option<CacheTransaction>) -> (EntryMeta, SnapshotBody) {
    match txn.expect("a transaction").op {
        TxnOp::Replace { meta, body } => (*meta, *body),
        other => panic!("not a replace: {other:?}"),
    }
}

fn is_removal(txn: Option<&CacheTransaction>) -> bool {
    matches!(
        txn,
        Some(CacheTransaction {
            op: TxnOp::Remove { .. },
            ..
        })
    )
}

/// The entry that a commit of a full document with `response` writes for
/// a request with `values`.
fn stored_for(response: &[FieldLine], values: &RequestValues<'_>) -> StoredEntry {
    let (meta, body) = replaced(commit(
        &basis(),
        &snapshot(),
        HOST,
        &[],
        full(response),
        values,
        &vary_key(),
    ));
    StoredEntry {
        meta,
        version: EntryVersion(3),
        body,
    }
}

fn read(entry: &StoredEntry, values: &RequestValues<'_>) -> bool {
    stored_snapshot(
        entry,
        me(),
        &url(),
        values,
        &vary_key(),
        &TemplateLimits::default(),
    )
    .is_some()
}

/// The digest of `value` for `name` by the formula of the crate module
/// `vary`, with an HMAC made from the 32-byte key as a slice.
fn expected_digest(name: &str, value: &[u8]) -> VaryDigest {
    let tag = b"rivqen-vary-v1";
    let mut mac = Hmac::<Sha256>::new_from_slice(&key_bytes()).unwrap();
    mac.update(&(tag.len() as u64).to_be_bytes());
    mac.update(tag);
    mac.update(&(name.len() as u64).to_be_bytes());
    mac.update(name.as_bytes());
    mac.update(value);
    VaryDigest::from_bytes(mac.finalize().into_bytes().into())
}

#[test]
fn rqp_record_vary_full_document_stores_the_keyed_entries() {
    let response = [line("Vary", "Cookie, Accept-Language"), line("vary", "x-a")];
    let session = [line("cookie", "a=1")];
    let platform = [
        line("Accept-Language", "de"),
        line("accept-language", "en;q=0.5"),
    ];
    let entry = stored_for(&response, &values(&session, &platform));
    assert_eq!(
        entry.meta.vary,
        vec![
            VaryEntry {
                name: "accept-language".to_owned(),
                value: Some(expected_digest("accept-language", b"de, en;q=0.5")),
            },
            VaryEntry {
                name: "cookie".to_owned(),
                value: Some(expected_digest("cookie", b"a=1")),
            },
            VaryEntry {
                name: "x-a".to_owned(),
                value: None,
            },
        ]
    );
}

#[test]
fn rqp_record_vary_names_set_by_the_navigation_never_count() {
    // `plan_request` sets these fields, and F does not depend on them
    // (RQP-08).
    let response = [line(
        "vary",
        "Accept, If-None-Match, Rq-Nonce, rq-have, RQ-VERSION, Accept-Language",
    )];
    let session = [
        line("accept", "text/html"),
        line("if-none-match", "\"r1.x\""),
        line("rq-nonce", ":AA==:"),
    ];
    let entry = stored_for(&response, &values(&session, &[]));
    let names: Vec<&str> = entry.meta.vary.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names, ["accept-language"]);
    // The legacy names are field names for RQP.
    let legacy = [line("vary", "accept-diff, template-tag")];
    let entry = stored_for(&legacy, &values(&[], &[]));
    let names: Vec<&str> = entry.meta.vary.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names, ["accept-diff", "template-tag"]);
}

#[test]
fn rqp_record_vary_star_stores_nothing() {
    for value in ["*", "accept-language, *", "a b"] {
        let response = [line("vary", value)];
        let txn = commit(
            &basis(),
            &snapshot(),
            HOST,
            &[],
            full(&response),
            &values(&[], &[]),
            &vary_key(),
        );
        assert!(is_removal(txn.as_ref()), "{value}");
    }
}

#[test]
fn rqp_record_vary_entry_is_s_only_for_the_same_values() {
    let response = [line("vary", "accept-language, cookie")];
    let platform = [line("accept-language", "de")];
    let session = [line("cookie", "a=1")];
    let entry = stored_for(&response, &values(&session, &platform));
    assert!(read(&entry, &values(&session, &platform)));
    // The names match ASCII case-insensitively; a session field and a
    // platform field of one name join in that order.
    let upper = [line("ACCEPT-LANGUAGE", "de")];
    assert!(read(&entry, &values(&session, &upper)));
    // Other values, an absent field, an empty value, another order.
    let other = [line("accept-language", "fr")];
    assert!(!read(&entry, &values(&session, &other)));
    assert!(!read(&entry, &values(&session, &[])));
    let empty = [line("accept-language", "")];
    assert!(!read(&entry, &values(&session, &empty)));
    let two = [line("accept-language", "de"), line("accept-language", "en")];
    assert!(!read(&entry, &values(&session, &two)));
    // Another key gives other digests.
    let other_key = VaryKey(Secret::new([7; 32]));
    let back = stored_snapshot(
        &entry,
        me(),
        &url(),
        &values(&session, &platform),
        &other_key,
        &TemplateLimits::default(),
    );
    assert!(back.is_none());
    // An entry of an absent field is S only without that field.
    let absent = stored_for(&[line("vary", "x-a")], &values(&[], &[]));
    assert!(read(&absent, &values(&[], &[])));
    assert!(!read(&absent, &values(&[line("x-a", "")], &[])));
}

/// A change of the stored `Vary` entries.
type Change = fn(&mut Vec<VaryEntry>);

#[test]
fn rqp_record_vary_read_rejects_entries_of_another_form() {
    let response = [line("vary", "accept-language, cookie")];
    let session = [line("cookie", "a=1")];
    let platform = [line("accept-language", "de")];
    let v = values(&session, &platform);
    let good = stored_for(&response, &v);
    assert!(read(&good, &v));
    let changes: [(&str, Change); 5] = [
        ("upper case", |vary| {
            vary[0].name = "Accept-Language".to_owned();
        }),
        ("out of order", |vary| vary.swap(0, 1)),
        ("a name twice", |vary| {
            let first = vary[0].clone();
            vary.insert(0, first);
        }),
        ("a name that never counts", |vary| {
            vary.insert(
                0,
                VaryEntry {
                    name: "accept".to_owned(),
                    value: None,
                },
            );
        }),
        ("an empty name", |vary| {
            vary.insert(
                0,
                VaryEntry {
                    name: String::new(),
                    value: None,
                },
            );
        }),
    ];
    for (name, change) in changes {
        let mut entry = good.clone();
        change(&mut entry.meta.vary);
        assert!(!read(&entry, &v), "{name}");
    }
}

#[test]
fn rqp_record_vary_patched_snapshot_keeps_the_entries_of_s() {
    let response = [line("vary", "accept-language")];
    let platform = [line("accept-language", "de")];
    let v = values(&[], &platform);
    let base = stored_for(&response, &v);
    // The `Vary` of the delta is about the delta (`Rq-Nonce`, RQP-01): the
    // entries of S stay.
    let delta_fields = [line("vary", "Rq-Nonce")];
    let patched = Freshness::Patched {
        base: &base,
        fields: &delta_fields,
        request_time: NOW.plus(10),
        response_time: NOW.plus(11),
    };
    let (meta, _) = replaced(commit(
        &basis(),
        &patched_snapshot(),
        HOST,
        &[],
        patched,
        &v,
        &vary_key(),
    ));
    assert_eq!(meta.vary, base.meta.vary);
    // Fail closed: entries of S that are not the entries of the request
    // values, or that do not have the stored form.
    let other = [line("accept-language", "fr")];
    let txn = commit(
        &basis(),
        &patched_snapshot(),
        HOST,
        &[],
        patched,
        &values(&[], &other),
        &vary_key(),
    );
    assert!(is_removal(txn.as_ref()));
    let mut damaged = base.clone();
    damaged.meta.vary[0].name = "Accept-Language".to_owned();
    let txn = commit(
        &basis(),
        &patched_snapshot(),
        HOST,
        &[],
        Freshness::Patched {
            base: &damaged,
            fields: &[],
            request_time: NOW,
            response_time: NOW,
        },
        &v,
        &vary_key(),
    );
    assert!(is_removal(txn.as_ref()));
}

/// The commit of a patched snapshot on `base` with the delta response
/// `fields`, for a request with `v`.
fn commit_delta(
    base: &StoredEntry,
    fields: &[FieldLine],
    v: &RequestValues<'_>,
) -> Option<CacheTransaction> {
    commit(
        &basis(),
        &patched_snapshot(),
        HOST,
        &[],
        Freshness::Patched {
            base,
            fields,
            request_time: NOW.plus(10),
            response_time: NOW.plus(11),
        },
        v,
        &vary_key(),
    )
}

/// DL-233 L-1: the `Vary` of a delta D. `*` (or a member that is not a
/// field name), or a name that S has no entry for and that is not an RQP
/// name of DL-232 (b), gives the removal; the RQP names and the names of
/// the entries of S keep the entries of S.
#[test]
fn rqp_record_vary_delta_vary_needs_an_entry_of_s() {
    let response = [line("vary", "accept-language")];
    let platform = [line("accept-language", "de")];
    let v = values(&[], &platform);
    let base = stored_for(&response, &v);
    for value in [
        "*",
        "rq-nonce, *",
        "a b",
        "cookie",
        "rq-nonce, x-other",
        "Accept-Language, Cookie",
        "accept-diff",
    ] {
        let fields = [line("vary", value)];
        assert!(
            is_removal(commit_delta(&base, &fields, &v).as_ref()),
            "{value}"
        );
    }
    // Two lines: one of them names a field without an entry of S.
    let two = [line("vary", "rq-nonce"), line("Vary", "x-other")];
    assert!(is_removal(commit_delta(&base, &two, &v).as_ref()));
    for value in [
        "rq-nonce",
        "Rq-Nonce, RQ-HAVE",
        "accept, if-none-match",
        "accept-language",
        "ACCEPT-LANGUAGE, rq-nonce",
        "",
    ] {
        let fields = [line("vary", value)];
        let (meta, _) = replaced(commit_delta(&base, &fields, &v));
        assert_eq!(meta.vary, base.meta.vary, "{value}");
    }
    // No `Vary` line at all.
    let (meta, _) = replaced(commit_delta(&base, &[], &v));
    assert_eq!(meta.vary, base.meta.vary);
    // S without entries: only the RQP names keep it.
    let plain = stored_for(&[], &v);
    assert_eq!(plain.meta.vary, Vec::new());
    let rq = [line("vary", "rq-nonce, accept")];
    assert!(!is_removal(commit_delta(&plain, &rq, &v).as_ref()));
    let other = [line("vary", "accept-language")];
    assert!(is_removal(commit_delta(&plain, &other, &v).as_ref()));
}

#[cfg(feature = "legacy")]
#[test]
fn rqp_record_vary_entries_are_the_legacy_entries_for_the_same_names() {
    // One rule for both records (DL-231 (f)): the same names, values and key
    // bytes give the same entries.
    let response = [line("vary", "Accept-Language, cookie, x-a")];
    let session = [line("cookie", "a=1"), line("cookie", "b=2")];
    let platform = [line("accept-language", "de")];
    let v = values(&session, &platform);
    let rqp = stored_for(&response, &v).meta.vary;
    let legacy = rivqen_session::legacy::record::vary_entries(
        &response,
        &v,
        &rivqen_session::legacy::types::VaryKey(Secret::new(key_bytes())),
    )
    .unwrap();
    assert_eq!(rqp, legacy);
    assert_eq!(rqp.len(), 3);
}

#[test]
fn rqp_record_vary_key_debug_has_no_byte() {
    let text = format!("{:?}", VaryKey(Secret::new([0xAB; 32])));
    assert_eq!(text, "VaryKey(..)");
    let session = [line("cookie", "secret-value")];
    let text = format!("{:?}", values(&session, &[]));
    assert!(!text.contains("secret-value"), "{text}");
}

fn field_name() -> impl Strategy<Value = String> {
    prop::sample::select(vec![
        "accept-language",
        "Accept-Language",
        "cookie",
        "x-a",
        "accept",
        "rq-nonce",
    ])
    .prop_map(str::to_owned)
}

fn field_lines() -> impl Strategy<Value = Vec<FieldLine>> {
    proptest::collection::vec(
        (
            field_name(),
            prop::sample::select(vec!["", "a", "b", "a, b"]),
        ),
        0..4,
    )
    .prop_map(|pairs| pairs.iter().map(|(n, v)| line(n, v)).collect())
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 256, failure_persistence: None, ..ProptestConfig::default() })]

    /// A full document stored for some request values is S for exactly the
    /// request values that give the same entries; it is always S for the
    /// values of the commit.
    #[test]
    fn rqp_record_vary_prop_read_matches_the_entries_of_the_values(
        vary_names in proptest::collection::vec(field_name(), 0..3),
        stored in field_lines(),
        asked in field_lines(),
    ) {
        let response: Vec<FieldLine> =
            vary_names.iter().map(|n| line("vary", n)).collect();
        let entry = stored_for(&response, &values(&stored, &[]));
        prop_assert!(read(&entry, &values(&stored, &[])));
        let again = stored_for(&response, &values(&asked, &[]));
        prop_assert_eq!(
            read(&entry, &values(&asked, &[])),
            again.meta.vary == entry.meta.vary
        );
    }
}
