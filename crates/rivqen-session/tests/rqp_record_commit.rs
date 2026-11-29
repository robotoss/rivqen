// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! The key and the writes of the RQP record (WP-08 S3 T-02; H-157, H-160,
//! DL-220, H-61): the key of the one entry of a URL, the content and the
//! policy of a commit, the freshness of a patched snapshot, the fail-closed
//! removal, and the preconditions of each write through the fake driver of
//! `rivqen-testkit`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects
)]

use proptest::prelude::*;
use rivqen_cache::driver::StorageDriver;
use rivqen_cache::header::{CacheControl, parse_cache_control, parse_http_date};
use rivqen_cache::key::{KeyParts, Partition, Protocol, cache_key};
use rivqen_cache::policy::{
    EntryPolicy, Expires, Use, current_age, freshness_lifetime, from_response_fields, lookup_use,
};
use rivqen_cache::txn::{
    CacheTransaction, EntryMeta, EntryVersion, Epoch, Expect, Preconditions, Refused, SnapshotBody,
    StoredEntry, TxnOp, TxnOutcome, Validators, Writer,
};
use rivqen_model::http::FieldLine;
use rivqen_model::ids::{CacheKey, PartitionId};
use rivqen_model::safe::PageBytes;
use rivqen_model::time::UnixTime;
use rivqen_proto::types::{Limits, Mode, Policy, SnapshotMeta};
use rivqen_session::rqp::record::{Freshness, WriteBasis, commit, entry_key, remove};
use rivqen_session::rqp::types::NewSnapshot;
use rivqen_template::limits::TemplateLimits;
use rivqen_template::rqp::split_rqp;
use rivqen_testkit::store::FakeStore;

/// A page with three blocks (the example page of manifest and patch
/// section 1.1).
const PAGE: &str = "<!DOCTYPE html>\n<html>\n<head>\n  <title data-rq-block=\"title\">Shop</title>\n</head>\n<body>\n  <header>Static header</header>\n  <p class=\"price\" data-rq-block=\"price\">120.00</p>\n  <script type=\"application/json\" data-rq-block=\"cart\">{\"items\":3}</script>\n</body>\n</html>\n";
const URL: &str = "https://shop.example/catalog?id=7";
const HOST: &str = "shop.example";
const NOW: UnixTime = UnixTime(1_800_000_000);
const DATE: &str = "Sun, 06 Nov 1994 08:49:37 GMT";

fn line(name: &str, value: &str) -> FieldLine {
    FieldLine::new(name, value)
}

fn me() -> PartitionId {
    PartitionId::from_bytes([1; 32])
}

fn url(text: &str) -> rivqen_url::ParsedUrl {
    rivqen_url::parse(text).unwrap()
}

/// The snapshot of `PAGE` with the manifest members `policy` and `limits`.
fn snapshot_with(
    partition: Partition,
    policy: Option<Policy>,
    limits: Option<Limits>,
) -> NewSnapshot {
    let analysis = split_rqp(PAGE.as_bytes(), &TemplateLimits::default()).unwrap();
    let meta = SnapshotMeta {
        template_revision: analysis.template_revision,
        page_revision: analysis.page_revision(policy.as_ref(), limits.as_ref()),
        blocks: analysis
            .blocks
            .iter()
            .map(|block| block.descriptor.clone())
            .collect(),
        policy,
        limits,
    };
    NewSnapshot {
        partition,
        url: url(URL).binding_url().to_owned(),
        original: PAGE.as_bytes().to_vec(),
        analysis,
        meta,
    }
}

fn snapshot() -> NewSnapshot {
    snapshot_with(Partition::Scoped(me()), None, None)
}

fn public_policy() -> Policy {
    Policy {
        mode: Some(Mode::Public),
        ttl_seconds: Some(60),
        offline: None,
    }
}

/// Page fields in the form of CL-21, as the session commits them.
fn page_fields() -> Vec<FieldLine> {
    vec![
        line("content-security-policy", "default-src 'self'"),
        line("content-type", "text/html; charset=utf-8"),
    ]
}

fn basis_for(target: Partition, expect: Expect) -> WriteBasis {
    WriteBasis {
        request_partition: me(),
        target,
        key: entry_key(target, &url(URL)),
        request_epoch: Epoch(4),
        target_epoch: Epoch(5),
        site_epoch: Epoch(6),
        expect,
    }
}

fn basis(expect: Expect) -> WriteBasis {
    basis_for(Partition::Scoped(me()), expect)
}

fn response(fields: &[FieldLine]) -> Freshness<'_> {
    Freshness::Response {
        fields,
        request_time: NOW,
        response_time: NOW.plus(2),
    }
}

/// The meta and body of a replace.
fn replaced(txn: CacheTransaction) -> (EntryMeta, SnapshotBody) {
    match txn.op {
        TxnOp::Replace { meta, body } => (*meta, *body),
        other => panic!("not a replace: {other:?}"),
    }
}

fn policy_of(snapshot: &NewSnapshot, freshness: Freshness<'_>) -> EntryPolicy {
    let target = snapshot.partition;
    let (meta, _) = replaced(commit(
        &basis_for(target, Expect::Any),
        snapshot,
        HOST,
        &[],
        freshness,
    ));
    meta.policy
}

/// A stored base entry S with `policy`.
fn base_entry(policy: EntryPolicy) -> StoredEntry {
    let txn = commit(
        &basis(Expect::Any),
        &snapshot(),
        HOST,
        &page_fields(),
        response(&[]),
    );
    let (mut meta, body) = replaced(txn);
    meta.policy = policy;
    StoredEntry {
        meta,
        version: EntryVersion(11),
        body,
    }
}

// ---- key ----

#[test]
fn rqp_record_key_is_the_rqp_cache_key_of_the_url_without_vary() {
    let parsed = url(URL);
    let canonical = parsed.cache_url(&[]);
    for partition in [Partition::Scoped(me()), Partition::Public] {
        let expected = cache_key(&KeyParts {
            partition,
            origin: parsed.origin(),
            canonical_url: &canonical,
            vary: &[],
            protocol: Protocol::Rqp,
            locale: None,
        });
        assert_eq!(entry_key(partition, &parsed), expected);
    }
}

#[test]
fn rqp_record_key_differs_by_partition() {
    let parsed = url(URL);
    let mine = entry_key(Partition::Scoped(me()), &parsed);
    let theirs = entry_key(Partition::Scoped(PartitionId::from_bytes([2; 32])), &parsed);
    let public = entry_key(Partition::Public, &parsed);
    assert_ne!(mine, theirs);
    assert_ne!(mine, public);
    assert_ne!(theirs, public);
}

#[cfg(feature = "legacy")]
#[test]
fn rqp_record_key_is_never_the_key_of_the_legacy_entry() {
    let parsed = url(URL);
    assert_ne!(
        entry_key(Partition::Scoped(me()), &parsed),
        rivqen_session::legacy::record::entry_key(me(), &parsed)
    );
}

#[test]
fn rqp_record_key_is_one_for_urls_with_one_canonical_url() {
    let a = entry_key(
        Partition::Scoped(me()),
        &url("https://SHOP.example:443/catalog?id=7#top"),
    );
    let b = entry_key(Partition::Scoped(me()), &url(URL));
    assert_eq!(a, b);
}

#[test]
fn rqp_record_key_keeps_every_query_parameter() {
    let a = entry_key(
        Partition::Scoped(me()),
        &url("https://shop.example/catalog?id=7&utm=1"),
    );
    let b = entry_key(Partition::Scoped(me()), &url(URL));
    let c = entry_key(
        Partition::Scoped(me()),
        &url("https://shop.example/catalog?utm=1&id=7"),
    );
    assert_ne!(a, b);
    assert_ne!(a, c);
}

// ---- commit ----

#[test]
fn rqp_record_commit_is_a_replace_of_the_snapshot() {
    let snapshot = snapshot();
    let basis = basis(Expect::Version(EntryVersion(3)));
    let fields = [line("cache-control", "max-age=60")];
    let txn = commit(&basis, &snapshot, HOST, &page_fields(), response(&fields));
    assert_eq!(txn.pre, basis.preconditions());
    let (meta, body) = replaced(txn);
    assert_eq!(meta.key, basis.key);
    assert_eq!(meta.partition, Partition::Scoped(me()));
    assert_eq!(meta.host, HOST);
    assert_eq!(meta.protocol, Protocol::Rqp);
    assert_eq!(meta.vary, Vec::new());
    assert_eq!(
        meta.validators,
        Validators {
            etag: None,
            template_tag: None,
            rqp: Some(snapshot.meta.clone()),
        }
    );
    assert_eq!(meta.stored_at, NOW.plus(2));
    assert_eq!(meta.last_used_at, NOW.plus(2));
    assert_eq!(body.page, PageBytes::new(PAGE.as_bytes().to_vec()));
    assert_eq!(body.template, None);
    assert_eq!(body.data, Vec::new());
    assert_eq!(body.fields, page_fields());
}

#[test]
fn rqp_record_commit_policy_reads_the_response_fields() {
    let fields = [
        line("Cache-Control", "private, max-age=60"),
        line("cache-control", "stale-if-error=30"),
        line("Date", DATE),
        line("expires", "0"),
        line("Age", "5"),
    ];
    let policy = policy_of(&snapshot(), response(&fields));
    let expected = from_response_fields(&fields, NOW, NOW.plus(2));
    assert_eq!(policy.cache_control, parse_cache_control(&fields));
    assert_eq!(policy.cache_control, expected.cache_control);
    assert_eq!(policy.expires, Expires::Invalid);
    assert_eq!(policy.date, parse_http_date(DATE));
    assert_eq!(policy.age, Some(5));
    assert_eq!(policy.request_time, NOW);
    assert_eq!(policy.response_time, NOW.plus(2));
}

#[test]
fn rqp_record_commit_policy_has_the_manifest_defaults() {
    // No policy member and an empty one: ttl_seconds 0, offline false
    // (manifest and patch section 1.4).
    for policy in [None, Some(Policy::default())] {
        let snapshot = snapshot_with(Partition::Scoped(me()), policy, None);
        let p = policy_of(&snapshot, response(&[]));
        assert_eq!(p.ttl_seconds, Some(0));
        assert!(!p.offline);
    }
    // A max-age is bounded by the default ttl_seconds 0: revalidate.
    let snapshot = snapshot_with(Partition::Scoped(me()), None, None);
    let p = policy_of(&snapshot, response(&[line("cache-control", "max-age=600")]));
    assert_eq!(freshness_lifetime(&p), 0);
    assert_eq!(lookup_use(&p, NOW.plus(2), false), Use::Revalidate);
}

#[test]
fn rqp_record_commit_policy_takes_the_manifest_members() {
    let snapshot = snapshot_with(
        Partition::Scoped(me()),
        Some(Policy {
            mode: None,
            ttl_seconds: Some(60),
            offline: Some(true),
        }),
        Some(Limits {
            max_patch_bytes: Some(4096),
        }),
    );
    let p = policy_of(&snapshot, response(&[line("cache-control", "max-age=600")]));
    assert_eq!(p.ttl_seconds, Some(60));
    assert!(p.offline);
    assert_eq!(freshness_lifetime(&p), 60);
    assert_eq!(lookup_use(&p, NOW.plus(2), false), Use::Fresh);
    let off = snapshot_with(
        Partition::Scoped(me()),
        Some(Policy {
            mode: None,
            ttl_seconds: None,
            offline: Some(false),
        }),
        None,
    );
    assert!(!policy_of(&off, response(&[])).offline);
}

#[test]
fn rqp_record_commit_into_public_with_mode_public() {
    let snapshot = snapshot_with(Partition::Public, Some(public_policy()), None);
    let basis = basis_for(Partition::Public, Expect::Absent);
    let txn = commit(&basis, &snapshot, HOST, &[], response(&[]));
    assert_eq!(txn.pre, basis.preconditions());
    let (meta, _) = replaced(txn);
    assert_eq!(meta.partition, Partition::Public);
    assert_eq!(meta.key, entry_key(Partition::Public, &url(URL)));
}

#[test]
fn rqp_record_commit_fails_closed_into_a_removal() {
    let removal = |basis: &WriteBasis| TxnOp::Remove {
        partition: basis.target,
        key: basis.key,
    };
    // The snapshot is in another partition than the target.
    let public_snapshot = snapshot_with(Partition::Public, Some(public_policy()), None);
    let mismatch = basis(Expect::Any);
    let txn = commit(&mismatch, &public_snapshot, HOST, &[], response(&[]));
    assert_eq!(txn.op, removal(&mismatch));
    assert_eq!(txn.pre, mismatch.preconditions());

    // The target is public and the manifest mode is not public (H-61).
    for policy in [
        None,
        Some(Policy::default()),
        Some(Policy {
            mode: Some(Mode::Private),
            ttl_seconds: Some(60),
            offline: None,
        }),
    ] {
        let snapshot = snapshot_with(Partition::Public, policy, None);
        let basis = basis_for(Partition::Public, Expect::Any);
        assert_eq!(
            commit(&basis, &snapshot, HOST, &[], response(&[])).op,
            removal(&basis)
        );
    }

    // U of the snapshot gives another key: another URL, or the key of
    // another partition.
    let mut other_url = snapshot();
    other_url.url = url("https://shop.example/catalog?id=8")
        .binding_url()
        .to_owned();
    let basis = basis(Expect::Any);
    assert_eq!(
        commit(&basis, &other_url, HOST, &[], response(&[])).op,
        removal(&basis)
    );
    let mut wrong_key = basis;
    wrong_key.key = entry_key(Partition::Public, &url(URL));
    assert_eq!(
        commit(&wrong_key, &snapshot(), HOST, &[], response(&[])).op,
        removal(&wrong_key)
    );

    // U does not parse.
    for text in ["", "not a url", "https://user:pw@shop.example/catalog?id=7"] {
        let mut bad = snapshot();
        bad.url = text.to_owned();
        assert_eq!(
            commit(&basis, &bad, HOST, &[], response(&[])).op,
            removal(&basis),
            "{text:?}"
        );
    }
}

#[test]
fn rqp_record_commit_accepts_u_with_the_same_canonical_url() {
    // U of a final URL with a fragment and an upper-case host has the key
    // of the request URL.
    let mut snapshot = snapshot();
    snapshot.url = "https://SHOP.example:443/catalog?id=7#top".to_owned();
    let (meta, _) = replaced(commit(
        &basis(Expect::Any),
        &snapshot,
        HOST,
        &[],
        response(&[]),
    ));
    assert_eq!(meta.key, basis(Expect::Any).key);
}

// ---- freshness of a patched snapshot (H-157) ----

/// The stored policy of S: directives, Expires, Date and Age of a full
/// document 100 seconds before the delta.
fn base_policy() -> EntryPolicy {
    let fields = [
        line("cache-control", "max-age=300, stale-while-revalidate=30"),
        line("date", DATE),
        line("expires", "Sun, 06 Nov 1994 08:59:37 GMT"),
        line("age", "4"),
    ];
    EntryPolicy {
        ttl_seconds: Some(0),
        ..from_response_fields(&fields, NOW.plus(1), NOW.plus(3))
    }
}

fn patched(base: &StoredEntry, request_time: UnixTime, response_time: UnixTime) -> Freshness<'_> {
    Freshness::Patched {
        base,
        request_time,
        response_time,
    }
}

#[test]
fn rqp_record_freshness_patched_keeps_the_response_directives_of_s() {
    let base = base_entry(base_policy());
    let snapshot = snapshot_with(
        Partition::Scoped(me()),
        Some(Policy {
            mode: None,
            ttl_seconds: Some(120),
            offline: Some(true),
        }),
        None,
    );
    let txn = commit(
        &basis(Expect::Version(base.version)),
        &snapshot,
        HOST,
        &page_fields(),
        patched(&base, NOW.plus(100), NOW.plus(101)),
    );
    let (meta, _) = replaced(txn);
    let p = meta.policy;
    let s = base_policy();
    // Kept as stored.
    assert_eq!(p.cache_control, s.cache_control);
    assert_eq!(p.expires, s.expires);
    assert_eq!(p.date, s.date);
    assert_eq!(p.age, s.age);
    // Replaced: the times of the delta.
    assert_eq!(p.request_time, NOW.plus(100));
    assert_eq!(p.response_time, NOW.plus(101));
    assert_eq!(meta.stored_at, NOW.plus(101));
    assert_eq!(meta.last_used_at, NOW.plus(101));
    // The manifest members of the patched snapshot.
    assert_eq!(p.ttl_seconds, Some(120));
    assert!(p.offline);
}

#[test]
fn rqp_record_freshness_patched_ignores_the_ttl_of_the_base_entry() {
    // The base entry has another ttl_seconds and offline; the snapshot
    // values decide (they are the members that the page revision binds).
    let base = base_entry(EntryPolicy {
        ttl_seconds: Some(9_999),
        offline: true,
        ..base_policy()
    });
    let p = policy_of(&snapshot(), patched(&base, NOW.plus(100), NOW.plus(101)));
    assert_eq!(p.ttl_seconds, Some(0));
    assert!(!p.offline);
}

#[test]
fn rqp_record_freshness_patched_age_restarts_without_a_date() {
    // S without Date: the corrected age starts again at the delta (the age
    // of S at its arrival plus the delay of the delta request).
    let fields = [line("cache-control", "max-age=60"), line("age", "4")];
    let base = base_entry(EntryPolicy {
        ttl_seconds: Some(600),
        ..from_response_fields(&fields, NOW, NOW.plus(1))
    });
    let snapshot = snapshot_with(
        Partition::Scoped(me()),
        Some(Policy {
            mode: None,
            ttl_seconds: Some(600),
            offline: None,
        }),
        None,
    );
    let p = policy_of(&snapshot, patched(&base, NOW.plus(200), NOW.plus(202)));
    assert_eq!(current_age(&p, NOW.plus(202)), Some(6));
    assert_eq!(lookup_use(&p, NOW.plus(202), false), Use::Fresh);
    // S itself is stale at that time.
    assert_eq!(
        lookup_use(&base.meta.policy, NOW.plus(202), false),
        Use::Revalidate
    );
}

#[test]
fn rqp_record_freshness_patched_age_counts_from_the_date_of_s() {
    // S with a Date: the apparent age of the patched snapshot still counts
    // from the Date of S, so it is not fresher than S at the same time.
    let date = UnixTime(1_800_000_000);
    let base = base_entry(EntryPolicy {
        cache_control: parse_cache_control(&[line("cache-control", "max-age=60")]),
        expires: Expires::Absent,
        date: Some(date),
        age: None,
        request_time: date,
        response_time: date.plus(1),
        ttl_seconds: Some(600),
        offline: false,
    });
    let snapshot = snapshot_with(
        Partition::Scoped(me()),
        Some(Policy {
            mode: None,
            ttl_seconds: Some(600),
            offline: None,
        }),
        None,
    );
    let p = policy_of(&snapshot, patched(&base, date.plus(200), date.plus(201)));
    assert_eq!(current_age(&p, date.plus(201)), Some(201));
    assert_eq!(lookup_use(&p, date.plus(201), false), Use::Revalidate);
}

/// The order of the uses: a larger value is fresher.
fn rank(use_: Use) -> u8 {
    match use_ {
        Use::Revalidate => 0,
        Use::StaleWhileRevalidate => 1,
        Use::Fresh => 2,
    }
}

fn cache_control() -> impl Strategy<Value = CacheControl> {
    (
        proptest::option::of(0_u64..400),
        proptest::option::of(0_u64..100),
        any::<bool>(),
        any::<bool>(),
    )
        .prop_map(|(max_age, swr, no_cache, must_revalidate)| CacheControl {
            max_age,
            stale_while_revalidate: swr,
            no_cache,
            must_revalidate,
            ..CacheControl::default()
        })
}

fn prop_config() -> ProptestConfig {
    ProptestConfig {
        cases: 512,
        failure_persistence: None,
        ..ProptestConfig::default()
    }
}

proptest! {
    #![proptest_config(prop_config())]

    /// H-157 with a `Date` of S that is not after the request of S and no
    /// `Age`: at every time after the delta, the patched snapshot is not
    /// fresher than S at the same time, and its lifetime is the lifetime of
    /// S.
    #[test]
    fn rqp_record_freshness_prop_patched_is_no_fresher_than_s_with_a_date(
        cc in cache_control(),
        expires_after in proptest::option::of(0_u64..400),
        skew in 0_u64..50,
        delay in 0_u64..5,
        later in 0_u64..1_000,
        delta_delay in 0_u64..5,
        since_delta in 0_u64..1_000,
        ttl in proptest::option::of(0_u32..500),
    ) {
        let date = NOW;
        let request_time = date.plus(skew);
        let response_time = request_time.plus(delay);
        let s = EntryPolicy {
            cache_control: cc,
            expires: expires_after.map_or(Expires::Absent, |after| Expires::At(date.plus(after))),
            date: Some(date),
            age: None,
            request_time,
            response_time,
            ttl_seconds: Some(ttl.unwrap_or(0)),
            offline: false,
        };
        let base = base_entry(s);
        let snapshot = snapshot_with(
            Partition::Scoped(me()),
            ttl.map(|ttl_seconds| Policy { mode: None, ttl_seconds: Some(ttl_seconds), offline: None }),
            None,
        );
        let delta_request = response_time.plus(later);
        let delta_response = delta_request.plus(delta_delay);
        let p = policy_of(&snapshot, patched(&base, delta_request, delta_response));
        prop_assert_eq!(freshness_lifetime(&p), freshness_lifetime(&s));
        let now = delta_response.plus(since_delta);
        prop_assert!(current_age(&p, now) >= current_age(&s, now));
        prop_assert!(rank(lookup_use(&p, now, false)) <= rank(lookup_use(&s, now, false)));
    }
}

// ---- writes ----

#[test]
fn rqp_record_writes_name_the_request_partition() {
    for target in [Partition::Scoped(me()), Partition::Public] {
        let basis = basis_for(target, Expect::Version(EntryVersion(8)));
        let expected = Preconditions {
            entry: Expect::Version(EntryVersion(8)),
            writer: Writer::request(me(), Epoch(4)),
            partition_epoch: Epoch(5),
            site_epoch: Epoch(6),
        };
        let snapshot = snapshot_with(target, Some(public_policy()), None);
        let base = base_entry(base_policy());
        for txn in [
            commit(&basis, &snapshot, HOST, &[], response(&[])),
            commit(&basis, &snapshot, HOST, &[], patched(&base, NOW, NOW)),
            commit(
                &basis,
                &snapshot_with(target, None, None),
                HOST,
                &[],
                response(&[]),
            ),
            remove(&basis),
        ] {
            assert_eq!(txn.pre, expected, "{:?}", txn.op);
            let (partition, key) = match &txn.op {
                TxnOp::Replace { meta, .. } => (meta.partition, meta.key),
                TxnOp::Remove { partition, key } => (*partition, *key),
                other => panic!("unexpected op {other:?}"),
            };
            assert_eq!((partition, key), (target, basis.key));
        }
    }
}

/// A recovered empty store.
fn store() -> FakeStore {
    let mut store = FakeStore::new();
    store.recover(NOW).unwrap();
    store
}

fn basis_of(store: &mut FakeStore, target: Partition, expect: Expect) -> WriteBasis {
    WriteBasis {
        request_partition: me(),
        target,
        key: entry_key(target, &url(URL)),
        request_epoch: store.partition_epoch(Partition::Scoped(me())).unwrap(),
        target_epoch: store.partition_epoch(target).unwrap(),
        site_epoch: store.site_epoch().unwrap(),
        expect,
    }
}

fn maintenance(op: TxnOp) -> CacheTransaction {
    CacheTransaction {
        op,
        pre: Preconditions {
            entry: Expect::Any,
            writer: Writer::Maintenance,
            partition_epoch: Epoch(0),
            site_epoch: Epoch(0),
        },
    }
}

#[test]
fn rqp_record_writes_into_public_are_refused_after_a_revoke_of_the_request_partition() {
    let mut store = store();
    let basis = basis_of(&mut store, Partition::Public, Expect::Absent);
    let outcome = store
        .apply(maintenance(TxnOp::RevokePartition {
            partition: Partition::Scoped(me()),
        }))
        .unwrap();
    assert!(matches!(outcome, TxnOutcome::Applied { .. }), "{outcome:?}");
    let snapshot = snapshot_with(Partition::Public, Some(public_policy()), None);
    assert_eq!(
        store
            .apply(commit(&basis, &snapshot, HOST, &[], response(&[])))
            .unwrap(),
        TxnOutcome::Refused(Refused::PartitionRevoked)
    );
    assert_eq!(
        store.read(Partition::Public, &basis.key, NOW).unwrap(),
        None
    );
}

#[test]
fn rqp_record_writes_are_refused_after_a_site_clear_or_a_changed_entry() {
    let mut store = store();
    let basis = basis_of(&mut store, Partition::Scoped(me()), Expect::Absent);
    let first = store
        .apply(commit(&basis, &snapshot(), HOST, &[], response(&[])))
        .unwrap();
    assert!(
        matches!(first, TxnOutcome::Applied { version: Some(_) }),
        "{first:?}"
    );
    // The same basis again: the entry is no longer absent.
    assert_eq!(
        store
            .apply(commit(&basis, &snapshot(), HOST, &[], response(&[])))
            .unwrap(),
        TxnOutcome::Refused(Refused::Entry)
    );
    let basis = basis_of(&mut store, Partition::Scoped(me()), Expect::Any);
    store
        .apply(maintenance(TxnOp::ClearSite {
            domain: Some(HOST.to_owned()),
        }))
        .unwrap();
    assert_eq!(
        store.apply(remove(&basis)).unwrap(),
        TxnOutcome::Refused(Refused::SiteCleared)
    );
}

#[test]
fn rqp_record_debug_of_freshness_has_no_field_value() {
    let fields = [line("set-cookie", "sid=secret-value")];
    let text = format!("{:?}", response(&fields));
    assert!(!text.contains("secret-value"), "{text}");
    assert!(text.contains("fields: 1"), "{text}");
    let base = base_entry(base_policy());
    let text = format!("{:?}", patched(&base, NOW, NOW));
    assert!(!text.contains("Shop"), "{text}");
    assert!(!text.contains("shop.example"), "{text}");
}

#[test]
fn rqp_record_key_has_no_url_in_debug() {
    let key: CacheKey = entry_key(Partition::Scoped(me()), &url(URL));
    let text = format!("{:?}", basis(Expect::Any));
    assert!(!text.contains("shop.example"), "{text}");
    assert!(!format!("{key:?}").contains("shop"));
}
