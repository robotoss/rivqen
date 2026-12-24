// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! The refresh of the stored snapshot S after a `304` that confirmed it
//! (WP-08 S4 T-01; DL-233 CR-1; RFC 9111 section 4.3.4):
//! `record::commit` with `Freshness::NotModified`. The entry keeps its
//! page, its `Vary` entries and its snapshot values; its page fields are
//! updated by name with the page fields of the `304` (WP-09 S1, H-169); its
//! policy takes `Date`, `Age` and the times of the `304`, and its
//! `Cache-Control` and `Expires` when the `304` has these fields. A base
//! that is not the entry of the basis, or page fields over the head gate,
//! give the removal (fail closed).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects
)]

use proptest::prelude::*;
use rivqen_cache::header::parse_cache_control;
use rivqen_cache::key::Partition;
use rivqen_cache::policy::Expires;
use rivqen_cache::txn::{
    CacheTransaction, EntryMeta, EntryVersion, Epoch, Expect, SnapshotBody, StoredEntry, TxnOp,
    Writer,
};
use rivqen_model::http::FieldLine;
use rivqen_model::ids::PartitionId;
use rivqen_model::safe::{PageBytes, Secret};
use rivqen_model::time::UnixTime;
use rivqen_proto::types::{Mode, Policy, SnapshotMeta};
use rivqen_session::rqp::record::{
    self, Freshness, RequestValues, VaryKey, WriteBasis, entry_key, stored_snapshot,
};
use rivqen_session::rqp::types::NewSnapshot;
use rivqen_template::limits::TemplateLimits;
use rivqen_template::rqp::split_rqp;

const PAGE: &str = "<!DOCTYPE html>\n<html>\n<head>\n  <title data-rq-block=\"title\">Shop</title>\n</head>\n<body>\n  <p class=\"price\" data-rq-block=\"price\">120.00</p>\n</body>\n</html>\n";
const URL: &str = "https://shop.example/catalog?id=7";
const HOST: &str = "shop.example";
const NOW: UnixTime = UnixTime(1_800_000_000);
const VERSION: EntryVersion = EntryVersion(11);
/// `Sun, 06 Nov 1994 08:49:37 GMT`.
const DATE: &str = "Sun, 06 Nov 1994 08:49:37 GMT";
const DATE_SECONDS: UnixTime = UnixTime(784_111_777);

fn line(name: &str, value: &str) -> FieldLine {
    FieldLine::new(name, value)
}

fn me() -> PartitionId {
    PartitionId::from_bytes([1; 32])
}

fn url() -> rivqen_url::ParsedUrl {
    rivqen_url::parse(URL).unwrap()
}

fn vary_key() -> VaryKey {
    VaryKey(Secret::new([9; 32]))
}

/// The request values of the tests: one field that the `Vary` of S names.
fn request_fields() -> Vec<FieldLine> {
    vec![line("x-shop-region", "eu")]
}

fn values(fields: &[FieldLine]) -> RequestValues<'_> {
    RequestValues {
        session_fields: &[],
        platform_fields: fields,
    }
}

fn snapshot_in(partition: Partition) -> NewSnapshot {
    let analysis = split_rqp(PAGE.as_bytes(), &TemplateLimits::default()).unwrap();
    let policy = Some(Policy {
        mode: Some(if partition == Partition::Public {
            Mode::Public
        } else {
            Mode::Private
        }),
        ttl_seconds: Some(120),
        offline: Some(true),
    });
    let meta = SnapshotMeta {
        template_revision: analysis.template_revision,
        page_revision: analysis.page_revision(policy.as_ref(), None),
        blocks: analysis
            .blocks
            .iter()
            .map(|block| block.descriptor.clone())
            .collect(),
        policy,
        limits: None,
    };
    NewSnapshot {
        partition,
        url: url().binding_url().to_owned(),
        original: PAGE.as_bytes().to_vec(),
        analysis,
        meta,
        from_delta: false,
    }
}

fn snapshot() -> NewSnapshot {
    snapshot_in(Partition::Scoped(me()))
}

fn basis_for(target: Partition, expect: Expect) -> WriteBasis {
    WriteBasis {
        request_partition: me(),
        target,
        key: entry_key(target, &url()),
        request_epoch: Epoch(4),
        target_epoch: Epoch(5),
        site_epoch: Epoch(6),
        expect,
    }
}

fn basis() -> WriteBasis {
    basis_for(Partition::Scoped(me()), Expect::Version(VERSION))
}

fn replaced(txn: Option<CacheTransaction>) -> (EntryMeta, SnapshotBody) {
    match txn.expect("a transaction").op {
        TxnOp::Replace { meta, body } => (*meta, *body),
        other => panic!("not a replace: {other:?}"),
    }
}

fn is_removal(txn: Option<&CacheTransaction>, basis: &WriteBasis) -> bool {
    txn.is_some_and(|txn| {
        txn.op
            == TxnOp::Remove {
                partition: basis.target,
                key: basis.key,
            }
            && txn.pre == basis.preconditions()
    })
}

/// S as a full document with `fields` stored it: `Vary: X-Shop-Region`,
/// page fields, the times of `NOW - 100`.
fn base_in(partition: Partition, fields: &[FieldLine]) -> StoredEntry {
    let mut response = vec![line("vary", "X-Shop-Region")];
    response.extend_from_slice(fields);
    let request = request_fields();
    let txn = record::commit(
        &basis_for(partition, Expect::Absent),
        &snapshot_in(partition),
        HOST,
        Freshness::Response {
            fields: &response,
            request_time: UnixTime(NOW.0 - 101),
            response_time: UnixTime(NOW.0 - 100),
        },
        &values(&request),
        &vary_key(),
    );
    let (meta, body) = replaced(txn);
    StoredEntry {
        meta,
        version: VERSION,
        body,
    }
}

fn base(fields: &[FieldLine]) -> StoredEntry {
    base_in(Partition::Scoped(me()), fields)
}

/// The refresh of `base` with the `304` fields `fields`.
fn refresh(
    basis: &WriteBasis,
    snapshot: &NewSnapshot,
    base: &StoredEntry,
    fields: &[FieldLine],
) -> Option<CacheTransaction> {
    let request = request_fields();
    record::commit(
        basis,
        snapshot,
        HOST,
        Freshness::NotModified {
            base,
            fields,
            request_time: NOW,
            response_time: NOW.plus(1),
        },
        &values(&request),
        &vary_key(),
    )
}

#[test]
fn rqp_record_refresh_keeps_the_content_the_vary_entries_and_the_values() {
    let base = base(&[line("cache-control", "max-age=60")]);
    assert_eq!(base.meta.vary.len(), 1, "S has a Vary entry");
    let txn = refresh(&basis(), &snapshot(), &base, &[line("etag", "\"x\"")]);
    let pre = txn.as_ref().unwrap().pre;
    assert_eq!(pre, basis().preconditions());
    assert_eq!(pre.writer, Writer::request(me(), Epoch(4)));
    let (meta, body) = replaced(txn);
    assert_eq!(body, base.body, "the page; the 304 has no page field");
    assert_eq!(meta.vary, base.meta.vary);
    assert_eq!(meta.validators, base.meta.validators);
    assert_eq!(meta.key, base.meta.key);
    assert_eq!(meta.partition, base.meta.partition);
    assert_eq!(meta.host, base.meta.host);
    assert_eq!(meta.stored_at, NOW.plus(1));
    assert_eq!(meta.last_used_at, NOW.plus(1));
}

#[test]
fn rqp_record_refresh_takes_date_age_and_the_times_of_the_304() {
    let base = base(&[
        line("cache-control", "max-age=60"),
        line("date", "Mon, 07 Nov 1994 08:49:37 GMT"),
        line("age", "30"),
    ]);
    let (meta, _) = replaced(refresh(
        &basis(),
        &snapshot(),
        &base,
        &[line("date", DATE), line("age", "5")],
    ));
    let policy = meta.policy;
    assert_eq!(policy.date, Some(DATE_SECONDS));
    assert_eq!(policy.age, Some(5));
    assert_eq!(policy.request_time, NOW);
    assert_eq!(policy.response_time, NOW.plus(1));
    // A 304 without Date and Age: none (RFC 9111 section 4.3.4 updates
    // with the fields of the 304; the times are of the 304).
    let (meta, _) = replaced(refresh(&basis(), &snapshot(), &base, &[]));
    assert_eq!((meta.policy.date, meta.policy.age), (None, None));
}

#[test]
fn rqp_record_refresh_keeps_cache_control_and_expires_without_the_fields() {
    let base = base(&[
        line("cache-control", "private, max-age=60"),
        line("expires", DATE),
    ]);
    let (meta, _) = replaced(refresh(&basis(), &snapshot(), &base, &[line("date", DATE)]));
    assert_eq!(meta.policy.cache_control, base.meta.policy.cache_control);
    assert_eq!(meta.policy.expires, Expires::At(DATE_SECONDS));
}

#[test]
fn rqp_record_refresh_takes_cache_control_and_expires_of_the_304() {
    let base = base(&[
        line("cache-control", "private, max-age=60"),
        line("expires", DATE),
    ]);
    let fields = [
        line("Cache-Control", "max-age=10"),
        line("Expires", "not a date"),
    ];
    let (meta, _) = replaced(refresh(&basis(), &snapshot(), &base, &fields));
    assert_eq!(meta.policy.cache_control, parse_cache_control(&fields));
    assert_eq!(meta.policy.expires, Expires::Invalid);
    // Only one of them: the other stays.
    let (meta, _) = replaced(refresh(
        &basis(),
        &snapshot(),
        &base,
        &[line("expires", "Tue, 08 Nov 1994 08:49:37 GMT")],
    ));
    assert_eq!(meta.policy.cache_control, base.meta.policy.cache_control);
    assert_eq!(
        meta.policy.expires,
        Expires::At(UnixTime(DATE_SECONDS.0 + 2 * 86_400))
    );
}

#[test]
fn rqp_record_refresh_manifest_members_stay() {
    let base = base(&[]);
    let (meta, _) = replaced(refresh(&basis(), &snapshot(), &base, &[]));
    assert_eq!(meta.policy.ttl_seconds, Some(120));
    assert!(meta.policy.offline);
}

#[test]
fn rqp_record_refresh_reads_back_as_s() {
    let base = base(&[]);
    let (meta, body) = replaced(refresh(&basis(), &snapshot(), &base, &[line("date", DATE)]));
    let entry = StoredEntry {
        meta,
        version: EntryVersion(12),
        body,
    };
    let request = request_fields();
    let read = stored_snapshot(
        &entry,
        Partition::Scoped(me()),
        &url(),
        &values(&request),
        &vary_key(),
        &TemplateLimits::default(),
    );
    assert!(read.is_some());
}

#[test]
fn rqp_record_refresh_of_a_public_s_stays_in_public() {
    let base = base_in(Partition::Public, &[]);
    let basis = basis_for(Partition::Public, Expect::Version(VERSION));
    let (meta, _) = replaced(refresh(&basis, &snapshot_in(Partition::Public), &base, &[]));
    assert_eq!(meta.partition, Partition::Public);
    // A 304 never moves S: a scoped target for a public S is a removal.
    let scoped = basis_for(Partition::Scoped(me()), Expect::Version(VERSION));
    let mut moved = snapshot_in(Partition::Public);
    moved.partition = Partition::Scoped(me());
    let txn = refresh(&scoped, &moved, &base, &[]);
    assert!(is_removal(txn.as_ref(), &scoped), "{txn:?}");
}

#[test]
fn rqp_record_refresh_removes_when_the_base_is_not_the_entry_of_the_basis() {
    let base = base(&[]);
    let s = snapshot();
    let mut cases: Vec<(&str, WriteBasis, NewSnapshot, StoredEntry)> = Vec::new();
    cases.push((
        "another version",
        basis_for(Partition::Scoped(me()), Expect::Version(EntryVersion(12))),
        s.clone(),
        base.clone(),
    ));
    cases.push((
        "no version",
        basis_for(Partition::Scoped(me()), Expect::Any),
        s.clone(),
        base.clone(),
    ));
    cases.push((
        "a patched snapshot",
        basis(),
        NewSnapshot {
            from_delta: true,
            ..s.clone()
        },
        base.clone(),
    ));
    let mut other_page = s.clone();
    other_page.original.push(b' ');
    cases.push(("another page", basis(), other_page, base.clone()));
    let mut other_meta = s.clone();
    other_meta.meta.policy = None;
    cases.push(("other snapshot values", basis(), other_meta, base.clone()));
    let mut other_host = base.clone();
    other_host.meta.host = "www.shop.example".to_owned();
    cases.push(("another host of S", basis(), s.clone(), other_host));
    let mut other_key = base.clone();
    other_key.meta.key = entry_key(
        Partition::Scoped(me()),
        &rivqen_url::parse("https://shop.example/other").unwrap(),
    );
    cases.push(("another key of S", basis(), s.clone(), other_key));
    let mut legacy = base.clone();
    legacy.meta.protocol = rivqen_cache::key::Protocol::Legacy;
    cases.push(("not an RQP entry", basis(), s.clone(), legacy));
    let mut other_partition = base.clone();
    other_partition.meta.partition = Partition::Public;
    cases.push(("S in another partition", basis(), s, other_partition));
    for (case, basis, snapshot, base) in cases {
        let txn = refresh(&basis, &snapshot, &base, &[]);
        assert!(is_removal(txn.as_ref(), &basis), "{case}: {txn:?}");
    }
}

#[test]
fn rqp_record_refresh_removes_for_a_vary_that_s_does_not_check() {
    let base = base(&[]);
    for (vary, keeps) in [
        ("X-Shop-Region", true),
        ("Rq-Nonce, Accept", true),
        ("*", false),
        ("X-Other", false),
    ] {
        let txn = refresh(&basis(), &snapshot(), &base, &[line("vary", vary)]);
        assert_eq!(
            !is_removal(txn.as_ref(), &basis()),
            keeps,
            "{vary}: {txn:?}"
        );
    }
    // Other request values than the ones of S: a removal.
    let other = [line("x-shop-region", "us")];
    let txn = record::commit(
        &basis(),
        &snapshot(),
        HOST,
        Freshness::NotModified {
            base: &base,
            fields: &[],
            request_time: NOW,
            response_time: NOW,
        },
        &values(&other),
        &vary_key(),
    );
    assert!(is_removal(txn.as_ref(), &basis()));
}

#[test]
fn rqp_record_refresh_gives_no_transaction_for_another_scoped_target() {
    let base = base(&[]);
    let other = PartitionId::from_bytes([2; 32]);
    let basis = basis_for(Partition::Scoped(other), Expect::Version(VERSION));
    assert!(refresh(&basis, &snapshot(), &base, &[]).is_none());
}

#[test]
fn rqp_record_refresh_updates_the_page_fields_by_name() {
    let base = base(&[
        line("cache-control", "max-age=60"),
        line("Content-Security-Policy", "script-src 'nonce-b2xk'"),
        line("Referrer-Policy", "no-referrer"),
    ]);
    assert_eq!(base.body.fields.len(), 2, "the page fields of S");
    let fields = [
        line("ETag", "\"x\""),
        line("Content-Security-Policy", "script-src 'nonce-bmV3'"),
        line("Content-Type", "text/plain"),
        line("Permissions-Policy", "camera=()"),
    ];
    let txn = refresh(&basis(), &snapshot(), &base, &fields);
    let (_, body) = replaced(txn);
    let want = vec![
        line("content-security-policy", "script-src 'nonce-bmV3'"),
        line("permissions-policy", "camera=()"),
        line("referrer-policy", "no-referrer"),
    ];
    assert_eq!(body.fields, want);
    let freshness = Freshness::NotModified {
        base: &base,
        fields: &fields,
        request_time: NOW,
        response_time: NOW,
    };
    assert_eq!(record::entry_fields(freshness), Some(want));
}

#[test]
fn rqp_record_refresh_removes_when_a_line_is_not_valid() {
    // DL-257: an invalid line of the `304` or a damaged stored line of S
    // gives no page fields: the record removes S (fail closed).
    let bad_lines = [
        line("Content-Security-Policy", "default-src 'self'\u{7f}"),
        line("X-Note", "a\rb"),
        line("X Bad", "1"),
    ];
    for bad in bad_lines {
        // In the `304`.
        let base = base(&[line("Content-Security-Policy", "default-src 'self'")]);
        let fields = [line("Referrer-Policy", "no-referrer"), bad.clone()];
        let freshness = Freshness::NotModified {
            base: &base,
            fields: &fields,
            request_time: NOW,
            response_time: NOW,
        };
        assert_eq!(record::entry_fields(freshness), None, "{bad:?}");
        let txn = refresh(&basis(), &snapshot(), &base, &fields);
        assert!(is_removal(txn.as_ref(), &basis()), "{txn:?}");
        // In the stored lines of S.
        let mut damaged = base.clone();
        damaged.body.fields.push(bad);
        let txn = refresh(&basis(), &snapshot(), &damaged, &[]);
        assert!(is_removal(txn.as_ref(), &basis()), "{txn:?}");
        // The same S as stored: a replace.
        let (_, body) = replaced(refresh(&basis(), &snapshot(), &base, &[]));
        assert_eq!(body.fields, base.body.fields);
    }
}

#[test]
fn rqp_record_refresh_removes_when_the_merged_fields_are_over_the_head_gate() {
    // 4 stored lines of 60 000 bytes pass the 256 KiB gate; a `304` that
    // adds a fifth name of 30 000 bytes does not: the record cannot keep
    // S with these fields (fail closed).
    let big = "v".repeat(60_000);
    let lines: Vec<FieldLine> = ["x-a", "x-b", "x-c", "x-d"]
        .iter()
        .map(|n| line(n, &big))
        .collect();
    let base = base(&lines);
    assert_eq!(base.body.fields.len(), 4);
    let over = [line("x-e", &"w".repeat(30_000))];
    let freshness = Freshness::NotModified {
        base: &base,
        fields: &over,
        request_time: NOW,
        response_time: NOW,
    };
    assert_eq!(record::entry_fields(freshness), None);
    let txn = refresh(&basis(), &snapshot(), &base, &over);
    assert!(is_removal(txn.as_ref(), &basis()), "{txn:?}");
    // The same size under another name that S has: a replace.
    let same = [line("x-a", &"w".repeat(30_000))];
    let (_, body) = replaced(refresh(&basis(), &snapshot(), &base, &same));
    assert_eq!(body.fields.len(), 4);
}

#[test]
fn rqp_record_refresh_debug_writes_no_field_value() {
    let base = base(&[]);
    let fields = [line("set-cookie", "secret=1")];
    let text = format!(
        "{:?}",
        Freshness::NotModified {
            base: &base,
            fields: &fields,
            request_time: NOW,
            response_time: NOW,
        }
    );
    assert_eq!(
        text,
        "NotModified { base: EntryVersion(11), fields: 1, .. }"
    );
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    /// Any `Date`, `Age`, `Cache-Control` and `Expires` lines of a `304`
    /// keep the content of S: the refresh reads back as S, and the page
    /// bytes never change.
    #[test]
    fn rqp_record_refresh_prop_content_never_changes(
        lines_of in proptest::collection::vec(
            (
                prop_oneof![
                    Just("date"), Just("age"), Just("cache-control"), Just("expires"),
                    Just("etag"), Just("x-a")
                ],
                "[ -~]{0,24}",
            ),
            0..6,
        ),
        at in 0_u64..4_000_000_000,
    ) {
        let base = base(&[]);
        let fields: Vec<FieldLine> = lines_of.iter().map(|(n, v)| line(n, v)).collect();
        let request = request_fields();
        let txn = record::commit(
            &basis(),
            &snapshot(),
            HOST,
            Freshness::NotModified {
                base: &base,
                fields: &fields,
                request_time: UnixTime(at),
                response_time: UnixTime(at),
            },
            &values(&request),
            &vary_key(),
        );
        let (meta, body) = replaced(txn);
        prop_assert_eq!(&body.page, &PageBytes::new(PAGE.as_bytes().to_vec()));
        prop_assert_eq!(&meta.validators, &base.meta.validators);
        let entry = StoredEntry { meta, version: EntryVersion(12), body };
        let read = stored_snapshot(
            &entry,
            Partition::Scoped(me()),
            &url(),
            &values(&request),
            &vary_key(),
            &TemplateLimits::default(),
        );
        prop_assert!(read.is_some());
    }
}
