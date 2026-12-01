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
use rivqen_model::safe::{PageBytes, Secret};
use rivqen_model::time::UnixTime;
use rivqen_proto::types::{Limits, Mode, Policy, SnapshotMeta};
use rivqen_session::rqp::record::{self, Freshness, RequestValues, VaryKey, WriteBasis, entry_key};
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

/// Request values with no field: a response without `Vary` does not read
/// them.
const NO_VALUES: RequestValues<'static> = RequestValues {
    session_fields: &[],
    platform_fields: &[],
};

fn vary_key() -> VaryKey {
    VaryKey(Secret::new([9; 32]))
}

/// [`record::commit`] with no request values (the tests of the `Vary`
/// entries call it with values), for a basis whose target the navigation
/// may write (DL-233 L-2: else no transaction, see
/// `rqp_record_commit_gives_no_transaction_for_another_scoped_target`).
fn commit(
    basis: &WriteBasis,
    snapshot: &NewSnapshot,
    host: &str,
    freshness: Freshness<'_>,
) -> CacheTransaction {
    record::commit(basis, snapshot, host, freshness, &NO_VALUES, &vary_key())
        .expect("a target that the navigation may write")
}

/// [`record::remove`] for a basis whose target the navigation may write.
fn remove(basis: &WriteBasis) -> CacheTransaction {
    record::remove(basis).expect("a target that the navigation may write")
}

/// The snapshot as the result of a delta (DL-233 L-5).
fn from_delta(snapshot: NewSnapshot) -> NewSnapshot {
    NewSnapshot {
        from_delta: true,
        ..snapshot
    }
}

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
        from_delta: false,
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

/// The page fields that a commit of the response fields of
/// `rqp_record_commit_is_a_replace_of_the_snapshot` stores (H-169: the
/// filter of CL-21 without `Content-Type`, lower case, sorted by name).
fn page_fields() -> Vec<FieldLine> {
    vec![
        line("content-security-policy", "default-src 'self'"),
        line("referrer-policy", "no-referrer"),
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

/// The policy of a commit of `snapshot` with `freshness`. The kind of the
/// snapshot follows the kind of the freshness (DL-233 L-5): a patched
/// snapshot for `Freshness::Patched`.
fn policy_of(snapshot: &NewSnapshot, freshness: Freshness<'_>) -> EntryPolicy {
    let target = snapshot.partition;
    let snapshot = NewSnapshot {
        from_delta: matches!(freshness, Freshness::Patched { .. }),
        ..snapshot.clone()
    };
    let (meta, _) = replaced(commit(
        &basis_for(target, Expect::Any),
        &snapshot,
        HOST,
        freshness,
    ));
    meta.policy
}

/// A stored base entry S with `policy`.
fn base_entry(policy: EntryPolicy) -> StoredEntry {
    let txn = commit(&basis(Expect::Any), &snapshot(), HOST, response(&[]));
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
    let fields = [
        line("cache-control", "max-age=60"),
        line("Referrer-Policy", "no-referrer"),
        line("Content-Type", "text/html; charset=utf-8"),
        line("Content-Security-Policy", "default-src 'self'"),
        line("Set-Cookie", "a=1"),
    ];
    let txn = commit(&basis, &snapshot, HOST, response(&fields));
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
fn rqp_record_commit_entry_fields_are_the_stored_page_fields() {
    // H-169: the record takes the page fields from the freshness inputs,
    // and `entry_fields` gives the same lines (the engine shows them).
    let fields = [
        line("Content-Type", "text/html; charset=utf-8"),
        line("Content-Security-Policy", "default-src 'self'"),
        line("Set-Cookie", "a=1"),
        line("Connection", "x-hop"),
        line("x-hop", "1"),
    ];
    let freshness = response(&fields);
    let (_, body) = replaced(commit(&basis(Expect::Absent), &snapshot(), HOST, freshness));
    assert_eq!(
        body.fields,
        [line("content-security-policy", "default-src 'self'")]
    );
    assert_eq!(record::entry_fields(freshness), Some(body.fields));
}

#[test]
fn rqp_record_commit_patched_fields_are_the_fields_of_s_updated_by_the_delta() {
    // DL-256: as a `304`, each name of the delta replaces the stored lines
    // of that name; `entry_fields` gives the stored lines (I1).
    let mut base = base_entry(base_policy());
    base.body.fields = vec![
        line("content-security-policy", "default-src 'self'"),
        line("referrer-policy", "no-referrer"),
    ];
    let delta = [
        line("Content-Type", "application/vnd.rivqen.delta+json"),
        line("Content-Security-Policy", "default-src 'none'"),
    ];
    let freshness = patched(&base, &delta, NOW, NOW.plus(1));
    let txn = commit(
        &basis(Expect::Version(base.version)),
        &from_delta(snapshot()),
        HOST,
        freshness,
    );
    let (_, body) = replaced(txn);
    let want = vec![
        line("content-security-policy", "default-src 'none'"),
        line("referrer-policy", "no-referrer"),
    ];
    assert_eq!(body.fields, want);
    assert_eq!(record::entry_fields(freshness), Some(want));
    // A delta without the name keeps the line of S.
    let keep = [line("Content-Type", "application/vnd.rivqen.delta+json")];
    assert_eq!(
        record::entry_fields(patched(&base, &keep, NOW, NOW.plus(1))),
        Some(base.body.fields.clone())
    );
}

/// DL-257: lines that are not valid field lines: a protected field with a
/// control byte, another field with a line break, a name that is not a
/// token.
fn invalid_lines() -> [FieldLine; 3] {
    [
        line("Content-Security-Policy", "default-src 'self'\u{0}"),
        line("X-Note", "a\nb"),
        line("X:Bad", "1"),
    ]
}

#[test]
fn rqp_record_commit_removes_when_a_response_line_is_not_valid() {
    // DL-257: no page fields, so the record removes the entry in place of
    // a write of a page with a dropped line (F and P).
    let mine = basis(Expect::Version(EntryVersion(11)));
    let removal = TxnOp::Remove {
        partition: mine.target,
        key: mine.key,
    };
    let mut base = base_entry(base_policy());
    base.body.fields = vec![line("content-security-policy", "default-src 'self'")];
    for bad in invalid_lines() {
        let fields = [line("Referrer-Policy", "no-referrer"), bad];
        let full = response(&fields);
        assert_eq!(record::entry_fields(full), None, "{fields:?}");
        assert_eq!(commit(&mine, &snapshot(), HOST, full).op, removal);
        let delta = patched(&base, &fields, NOW, NOW.plus(1));
        assert_eq!(record::entry_fields(delta), None, "{fields:?}");
        assert_eq!(
            commit(&mine, &from_delta(snapshot()), HOST, delta).op,
            removal
        );
    }
    // The same fields without the bad line: a replace.
    let fields = [line("Referrer-Policy", "no-referrer")];
    assert!(record::entry_fields(response(&fields)).is_some());
    assert!(record::entry_fields(patched(&base, &fields, NOW, NOW)).is_some());
}

#[test]
fn rqp_record_commit_removes_when_a_stored_line_of_s_is_not_valid() {
    // DL-257: a damaged record of S gives P no page fields.
    let mine = basis(Expect::Version(EntryVersion(11)));
    for bad in invalid_lines() {
        let mut base = base_entry(base_policy());
        base.body.fields = vec![line("content-security-policy", "default-src 'self'"), bad];
        let delta = patched(&base, &[], NOW, NOW.plus(1));
        assert_eq!(record::entry_fields(delta), None);
        let txn = commit(&mine, &from_delta(snapshot()), HOST, delta);
        assert_eq!(
            txn.op,
            TxnOp::Remove {
                partition: mine.target,
                key: mine.key,
            }
        );
    }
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
    let txn = commit(&basis, &snapshot, HOST, response(&[]));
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
    let txn = commit(&mismatch, &public_snapshot, HOST, response(&[]));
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
            commit(&basis, &snapshot, HOST, response(&[])).op,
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
        commit(&basis, &other_url, HOST, response(&[])).op,
        removal(&basis)
    );
    let mut wrong_key = basis;
    wrong_key.key = entry_key(Partition::Public, &url(URL));
    assert_eq!(
        commit(&wrong_key, &snapshot(), HOST, response(&[])).op,
        removal(&wrong_key)
    );

    // U does not parse.
    for text in ["", "not a url", "https://user:pw@shop.example/catalog?id=7"] {
        let mut bad = snapshot();
        bad.url = text.to_owned();
        assert_eq!(
            commit(&basis, &bad, HOST, response(&[])).op,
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
    let (meta, _) = replaced(commit(&basis(Expect::Any), &snapshot, HOST, response(&[])));
    assert_eq!(meta.key, basis(Expect::Any).key);
}

/// DL-233 L-2: no transaction (not even a removal) for a target that is
/// neither the request partition nor `public`; also when the commit would
/// fail closed for another reason.
#[test]
fn rqp_record_commit_gives_no_transaction_for_another_scoped_target() {
    let other = Partition::Scoped(PartitionId::from_bytes([2; 32]));
    let basis = basis_for(other, Expect::Any);
    let theirs = snapshot_with(other, None, None);
    let base = base_entry(base_policy());
    let call = |snapshot: &NewSnapshot, host: &str, freshness: Freshness<'_>| {
        record::commit(&basis, snapshot, host, freshness, &NO_VALUES, &vary_key())
    };
    assert_eq!(call(&theirs, HOST, response(&[])), None);
    assert_eq!(
        call(
            &from_delta(theirs.clone()),
            HOST,
            patched(&base, &[], NOW, NOW)
        ),
        None
    );
    assert_eq!(call(&theirs, "other.example", response(&[])), None);
    // A snapshot in the request partition, for the basis of another one.
    assert_eq!(call(&snapshot(), HOST, response(&[])), None);
    assert_eq!(record::remove(&basis), None);
    // The request partition and `public` give a transaction.
    for target in [Partition::Scoped(me()), Partition::Public] {
        let basis = basis_for(target, Expect::Any);
        assert!(record::remove(&basis).is_some());
        let snapshot = snapshot_with(target, Some(public_policy()), None);
        assert!(
            record::commit(
                &basis,
                &snapshot,
                HOST,
                response(&[]),
                &NO_VALUES,
                &vary_key()
            )
            .is_some()
        );
    }
}

/// DL-233 L-3: `host` is the host of U, byte for byte (lower case, no
/// port, no trailing dot); else the removal.
#[test]
fn rqp_record_commit_removes_when_host_is_not_the_host_of_u() {
    let basis = basis(Expect::Any);
    for host in [
        "other.example",
        "SHOP.example",
        "Shop.Example",
        "shop.example:443",
        "shop.example.",
        "hop.example",
        "shop.exampl",
        "shop.example.attacker.net",
        "example",
        "",
        "https://shop.example",
    ] {
        let txn = commit(&basis, &snapshot(), host, response(&[]));
        assert_eq!(
            txn.op,
            TxnOp::Remove {
                partition: basis.target,
                key: basis.key,
            },
            "{host:?}"
        );
    }
    // U with an upper-case host and a port gives the lower-case host.
    let mut upper = snapshot();
    upper.url = "https://SHOP.example:443/catalog?id=7#top".to_owned();
    let (meta, _) = replaced(commit(&basis, &upper, HOST, response(&[])));
    assert_eq!(meta.host, HOST);
}

/// DL-233 L-3: the host of U with another port, with `http`, and of an
/// IPv6 literal (with its brackets).
#[test]
fn rqp_record_commit_host_of_u_without_scheme_and_port() {
    for (text, host, other) in [
        (
            "https://shop.example:8443/catalog",
            "shop.example",
            "shop.example:8443",
        ),
        (
            "http://shop.example:8080/catalog",
            "shop.example",
            "http://shop.example",
        ),
        (
            "https://[2001:DB8::1]:8443/x",
            "[2001:db8::1]",
            "2001:db8::1",
        ),
        ("https://[::1]/x", "[::1]", "[::1]:443"),
        ("https://192.0.2.1:8443/x", "192.0.2.1", "192.0.2.1:8443"),
    ] {
        let parsed = url(text);
        let basis = WriteBasis {
            key: entry_key(Partition::Scoped(me()), &parsed),
            ..basis(Expect::Any)
        };
        let mut snapshot = snapshot();
        snapshot.url = parsed.binding_url().to_owned();
        let (meta, _) = replaced(commit(&basis, &snapshot, host, response(&[])));
        assert_eq!(meta.host, host, "{text}");
        let txn = commit(&basis, &snapshot, other, response(&[]));
        assert!(matches!(txn.op, TxnOp::Remove { .. }), "{text} {other}");
    }
}

/// A change of a stored base entry.
type BaseChange = fn(&mut StoredEntry);

/// DL-233 L-5 and CR-2: the kind of the snapshot and the freshness agree,
/// and the base of a patched snapshot is the RQP entry of U in its own
/// partition, which is the target or `public`.
#[test]
fn rqp_record_commit_removes_when_the_kind_or_the_base_differs() {
    let removal = |basis: &WriteBasis| TxnOp::Remove {
        partition: basis.target,
        key: basis.key,
    };
    let mine = basis(Expect::Any);
    let base = base_entry(base_policy());
    // A patched snapshot with the freshness of a full document, and a full
    // document with the freshness of a patched snapshot.
    let txn = commit(&mine, &from_delta(snapshot()), HOST, response(&[]));
    assert_eq!(txn.op, removal(&mine));
    let txn = commit(&mine, &snapshot(), HOST, patched(&base, &[], NOW, NOW));
    assert_eq!(txn.op, removal(&mine));
    // The base as it is: a replace.
    let txn = commit(
        &mine,
        &from_delta(snapshot()),
        HOST,
        patched(&base, &[], NOW, NOW),
    );
    assert!(matches!(txn.op, TxnOp::Replace { .. }));

    // A base that is not an RQP entry, the entry of another URL, the key of
    // another partition, or an entry of another scoped partition.
    let changes: [(&str, BaseChange); 5] = [
        ("legacy", |b| b.meta.protocol = Protocol::Legacy),
        ("another url", |b| {
            b.meta.key = entry_key(
                Partition::Scoped(me()),
                &url("https://shop.example/catalog?id=8"),
            );
        }),
        ("key of public", |b| {
            b.meta.key = entry_key(Partition::Public, &url(URL));
        }),
        ("another partition, its key", |b| {
            b.meta.partition = Partition::Scoped(PartitionId::from_bytes([2; 32]));
            b.meta.key = entry_key(b.meta.partition, &url(URL));
        }),
        ("public, the scoped key", |b| {
            b.meta.partition = Partition::Public;
        }),
    ];
    for (name, change) in changes {
        let mut edited = base.clone();
        change(&mut edited);
        let txn = commit(
            &mine,
            &from_delta(snapshot()),
            HOST,
            patched(&edited, &[], NOW, NOW),
        );
        assert_eq!(txn.op, removal(&mine), "{name}");
    }

    // A base in `public` for a result in the request partition (a public S
    // whose delta goes to the request partition, H-65): a replace.
    let mut public_base = base.clone();
    public_base.meta.partition = Partition::Public;
    public_base.meta.key = entry_key(Partition::Public, &url(URL));
    let txn = commit(
        &mine,
        &from_delta(snapshot()),
        HOST,
        patched(&public_base, &[], NOW, NOW),
    );
    assert!(matches!(txn.op, TxnOp::Replace { .. }));
    // A scoped base for a result in `public`: never (a scoped S never moves
    // to `public`, `delta_partition`).
    let public = basis_for(Partition::Public, Expect::Any);
    let public_snapshot = from_delta(snapshot_with(
        Partition::Public,
        Some(public_policy()),
        None,
    ));
    let txn = commit(
        &public,
        &public_snapshot,
        HOST,
        patched(&base, &[], NOW, NOW),
    );
    assert_eq!(txn.op, removal(&public));
    let txn = commit(
        &public,
        &public_snapshot,
        HOST,
        patched(&public_base, &[], NOW, NOW),
    );
    assert!(matches!(txn.op, TxnOp::Replace { .. }));
}

// ---- freshness of a patched snapshot (H-157, DL-231 (d)) ----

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

fn patched<'a>(
    base: &'a StoredEntry,
    fields: &'a [FieldLine],
    request_time: UnixTime,
    response_time: UnixTime,
) -> Freshness<'a> {
    Freshness::Patched {
        base,
        fields,
        request_time,
        response_time,
    }
}

/// The IMF-fixdate of `time` (RFC 9110 section 5.6.7), for the `Date` of a
/// delta in the tests. Days to a civil date: the algorithm of the
/// proleptic Gregorian calendar with eras of 400 years.
fn imf_date(time: UnixTime) -> String {
    const DAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let secs = time.0;
    let days = i64::try_from(secs / 86_400).unwrap();
    let rest = secs % 86_400;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{}, {day:02} {} {year} {:02}:{:02}:{:02} GMT",
        DAYS[usize::try_from(days.rem_euclid(7)).unwrap()],
        MONTHS[usize::try_from(month - 1).unwrap()],
        rest / 3_600,
        rest % 3_600 / 60,
        rest % 60,
    )
}

#[test]
fn rqp_record_freshness_test_dates_parse_back() {
    assert_eq!(imf_date(UnixTime(784_111_777)), DATE);
    for t in [0, 951_782_400, 1_709_164_800, NOW.0, NOW.0 + 86_399] {
        assert_eq!(parse_http_date(&imf_date(UnixTime(t))), Some(UnixTime(t)));
    }
}

#[test]
fn rqp_record_freshness_patched_keeps_the_directives_and_expires_of_s() {
    let mut base = base_entry(base_policy());
    // DL-256: P takes the page fields of S (filtered again: a stored line
    // that never goes to the web view is dropped) updated by name with the
    // page fields of the delta.
    base.body.fields = vec![
        line("content-security-policy", "default-src 'self'"),
        line("set-cookie", "old=1"),
    ];
    let snapshot = snapshot_with(
        Partition::Scoped(me()),
        Some(Policy {
            mode: None,
            ttl_seconds: Some(120),
            offline: Some(true),
        }),
        None,
    );
    let delta_date = imf_date(NOW.plus(100));
    // The fields of a delta: its own directives and an `Expires` are not
    // inputs (DL-199); its `Date` and `Age` are (DL-231 (d)).
    let fields = [
        line("content-type", "application/vnd.rivqen.delta+json"),
        line("cache-control", "no-store, private"),
        line("expires", "0"),
        line("date", &delta_date),
        line("age", "2"),
    ];
    let txn = commit(
        &basis(Expect::Version(base.version)),
        &from_delta(snapshot),
        HOST,
        patched(&base, &fields, NOW.plus(100), NOW.plus(101)),
    );
    let (meta, body) = replaced(txn);
    assert_eq!(
        body.fields,
        [
            line("age", "2"),
            line("content-security-policy", "default-src 'self'"),
            line("date", &delta_date),
        ]
    );
    let p = meta.policy;
    let s = base_policy();
    // Kept as stored.
    assert_eq!(p.cache_control, s.cache_control);
    assert_eq!(p.expires, s.expires);
    // From the delta.
    assert_eq!(p.date, Some(NOW.plus(100)));
    assert_eq!(p.age, Some(2));
    assert_eq!(p.request_time, NOW.plus(100));
    assert_eq!(p.response_time, NOW.plus(101));
    assert_eq!(meta.stored_at, NOW.plus(101));
    assert_eq!(meta.last_used_at, NOW.plus(101));
    // The manifest members of the patched snapshot.
    assert_eq!(p.ttl_seconds, Some(120));
    assert!(p.offline);
}

#[test]
fn rqp_record_freshness_patched_date_and_age_follow_the_rule_of_the_helper() {
    // Two `Date` lines that differ give no `Date`; an `Age` that is not
    // valid is no `Age` (`from_response_fields`).
    let base = base_entry(base_policy());
    let fields = [
        line("date", &imf_date(NOW.plus(100))),
        line("date", &imf_date(NOW.plus(99))),
        line("age", "x"),
    ];
    let p = policy_of(
        &snapshot(),
        patched(&base, &fields, NOW.plus(100), NOW.plus(101)),
    );
    let helper = from_response_fields(&fields, NOW.plus(100), NOW.plus(101));
    assert_eq!((p.date, p.age), (helper.date, helper.age));
    assert_eq!((p.date, p.age), (None, None));
    // No field at all: no `Date` and no `Age`, also when S had them.
    let p = policy_of(&snapshot(), patched(&base, &[], NOW, NOW));
    assert_eq!((p.date, p.age), (None, None));
    assert!(base.meta.policy.date.is_some() && base.meta.policy.age.is_some());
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
    let p = policy_of(
        &snapshot(),
        patched(&base, &[], NOW.plus(100), NOW.plus(101)),
    );
    assert_eq!(p.ttl_seconds, Some(0));
    assert!(!p.offline);
}

#[test]
fn rqp_record_freshness_patched_age_counts_from_the_delta() {
    // RFC 9111 section 4.3.4: the age of the patched snapshot counts from
    // the delta (its `Date`, its `Age` and its delay), not from S.
    let date = UnixTime(1_800_000_000);
    let base = base_entry(EntryPolicy {
        cache_control: parse_cache_control(&[line("cache-control", "max-age=60")]),
        expires: Expires::Absent,
        date: Some(date),
        age: Some(30),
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
    let delta_date = imf_date(date.plus(200));
    let fields = [line("date", &delta_date)];
    let p = policy_of(
        &snapshot,
        patched(&base, &fields, date.plus(200), date.plus(201)),
    );
    assert_eq!(current_age(&p, date.plus(201)), Some(1));
    assert_eq!(lookup_use(&p, date.plus(201), false), Use::Fresh);
    assert_eq!(lookup_use(&p, date.plus(260), false), Use::Revalidate);
    // S itself is stale at that time.
    assert_eq!(
        lookup_use(&base.meta.policy, date.plus(201), false),
        Use::Revalidate
    );
    // An `Age` of the delta counts.
    let aged = [line("date", &delta_date), line("age", "59")];
    let p = policy_of(
        &snapshot,
        patched(&base, &aged, date.plus(200), date.plus(201)),
    );
    assert_eq!(current_age(&p, date.plus(201)), Some(60));
    assert_eq!(lookup_use(&p, date.plus(201), false), Use::Revalidate);
}

#[test]
fn rqp_record_freshness_patched_expires_of_s_does_not_move() {
    // `Expires` of S is an absolute time: the `Date` of the delta is later,
    // so the lifetime is shorter, and the patched snapshot is stale at the
    // `Expires` of S.
    let date = UnixTime(1_800_000_000);
    let expires = date.plus(300);
    let base = base_entry(EntryPolicy {
        cache_control: CacheControl::default(),
        expires: Expires::At(expires),
        date: Some(date),
        age: None,
        request_time: date,
        response_time: date,
        ttl_seconds: None,
        offline: false,
    });
    let snapshot = snapshot_with(
        Partition::Scoped(me()),
        Some(Policy {
            mode: None,
            ttl_seconds: Some(1_000),
            offline: None,
        }),
        None,
    );
    let fields = [line("date", &imf_date(date.plus(100)))];
    let p = policy_of(
        &snapshot,
        patched(&base, &fields, date.plus(100), date.plus(100)),
    );
    assert_eq!(freshness_lifetime(&p), 200);
    assert_eq!(lookup_use(&p, expires, false), Use::Revalidate);
    assert_eq!(lookup_use(&p, date.plus(299), false), Use::Fresh);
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

    /// H-157 and DL-231 (d) when the clocks agree: the `Date` of S and the
    /// `Date` of the delta D each lie between the request time and the
    /// response time of its own exchange, neither response has `Age`, and
    /// the delta request is sent after S arrived. Then:
    ///
    /// 1. the lifetime of the patched snapshot P is at most the lifetime of
    ///    S;
    /// 2. at `x` seconds after the delta request, P is never fresher than S
    ///    was at `x` seconds after its own request (for every `x` at which
    ///    both responses have arrived): both ages are `x`.
    #[test]
    fn rqp_record_freshness_prop_patched_is_no_fresher_than_s_at_the_same_age(
        cc in cache_control(),
        expires_after in proptest::option::of(0_u64..400),
        s_date_at in 0_u64..5,
        s_delay_rest in 0_u64..5,
        later in 0_u64..1_000,
        d_date_at in 0_u64..5,
        d_delay_rest in 0_u64..5,
        x_more in 0_u64..1_000,
        ttl in proptest::option::of(0_u32..500),
    ) {
        let s_request = NOW;
        let s_date = s_request.plus(s_date_at);
        let s_response = s_date.plus(s_delay_rest);
        let s = EntryPolicy {
            cache_control: cc,
            expires: expires_after.map_or(Expires::Absent, |after| Expires::At(s_date.plus(after))),
            date: Some(s_date),
            age: None,
            request_time: s_request,
            response_time: s_response,
            ttl_seconds: Some(ttl.unwrap_or(0)),
            offline: false,
        };
        let base = base_entry(s);
        let snapshot = snapshot_with(
            Partition::Scoped(me()),
            ttl.map(|ttl_seconds| Policy { mode: None, ttl_seconds: Some(ttl_seconds), offline: None }),
            None,
        );
        let d_request = s_response.plus(later);
        let d_date = d_request.plus(d_date_at);
        let d_response = d_date.plus(d_delay_rest);
        let fields = [line("date", &imf_date(d_date))];
        let p = policy_of(&snapshot, patched(&base, &fields, d_request, d_response));
        prop_assert!(freshness_lifetime(&p) <= freshness_lifetime(&s));
        let arrived = (s_response.0 - s_request.0).max(d_response.0 - d_request.0);
        let x = arrived + x_more;
        prop_assert_eq!(current_age(&p, d_request.plus(x)), Some(x));
        prop_assert_eq!(current_age(&s, s_request.plus(x)), Some(x));
        prop_assert!(
            rank(lookup_use(&p, d_request.plus(x), false))
                <= rank(lookup_use(&s, s_request.plus(x), false))
        );
    }

    /// H-157 and DL-231 (d) for any `Date` and `Age` of the delta (also
    /// clocks that do not agree): without `max-age`, the patched snapshot is
    /// never fresh at or after the `Expires` of S, and never fresh when S
    /// has no valid `Expires`.
    #[test]
    fn rqp_record_freshness_prop_patched_is_never_fresh_after_the_expires_of_s(
        expires_at in proptest::option::of(0_u64..2_000),
        d_date in proptest::option::of(0_u64..2_000),
        d_age in proptest::option::of(0_u64..100),
        d_request in 0_u64..1_000,
        d_delay in 0_u64..5,
        since in 0_u64..2_000,
    ) {
        let s = EntryPolicy {
            cache_control: CacheControl::default(),
            expires: expires_at.map_or(Expires::Absent, |at| Expires::At(NOW.plus(at))),
            date: Some(NOW),
            age: None,
            request_time: NOW,
            response_time: NOW,
            ttl_seconds: Some(10_000),
            offline: false,
        };
        let base = base_entry(s);
        let snapshot = snapshot_with(
            Partition::Scoped(me()),
            Some(Policy { mode: None, ttl_seconds: Some(10_000), offline: None }),
            None,
        );
        let mut fields = Vec::new();
        if let Some(at) = d_date {
            fields.push(line("date", &imf_date(NOW.plus(at))));
        }
        if let Some(age) = d_age {
            fields.push(line("age", &age.to_string()));
        }
        let request = NOW.plus(d_request);
        let response = request.plus(d_delay);
        let p = policy_of(&snapshot, patched(&base, &fields, request, response));
        let now = response.plus(since);
        if lookup_use(&p, now, false) == Use::Fresh {
            let Some(at) = expires_at else {
                return Err(TestCaseError::fail("fresh without Expires"));
            };
            prop_assert!(now < NOW.plus(at), "fresh at or after Expires");
        }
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
            commit(&basis, &snapshot, HOST, response(&[])),
            commit(
                &basis,
                &from_delta(snapshot.clone()),
                HOST,
                patched(&base, &[], NOW, NOW),
            ),
            commit(
                &basis,
                &snapshot_with(target, None, None),
                HOST,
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
            .apply(commit(&basis, &snapshot, HOST, response(&[])))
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
        .apply(commit(&basis, &snapshot(), HOST, response(&[])))
        .unwrap();
    assert!(
        matches!(first, TxnOutcome::Applied { version: Some(_) }),
        "{first:?}"
    );
    // The same basis again: the entry is no longer absent.
    assert_eq!(
        store
            .apply(commit(&basis, &snapshot(), HOST, response(&[])))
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
    let text = format!("{:?}", patched(&base, &fields, NOW, NOW));
    assert!(!text.contains("secret-value"), "{text}");
    assert!(text.contains("fields: 1"), "{text}");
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
