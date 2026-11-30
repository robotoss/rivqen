// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! The read back of the RQP record (`stored_snapshot`; WP-08 S3 T-02;
//! legacy client section 9.12 for the integrity of a record, H-61, H-160):
//! a round trip through the fake driver of `rivqen-testkit`, and each check
//! that makes an entry no snapshot.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects
)]

use proptest::prelude::*;
use rivqen_cache::driver::StorageDriver;
use rivqen_cache::key::{Partition, Protocol, VaryEntry};
use rivqen_cache::txn::{CacheTransaction, Expect, StoredEntry, TxnOp, TxnOutcome, Validators};
use rivqen_integrity::PageRevision;
use rivqen_model::http::FieldLine;
use rivqen_model::ids::{CacheKey, PartitionId};
use rivqen_model::safe::{PageBytes, Secret};
use rivqen_model::time::UnixTime;
use rivqen_proto::types::{Limits, Mode, Policy, SnapshotMeta};
use rivqen_session::rqp::record::{self, Freshness, RequestValues, VaryKey, WriteBasis, entry_key};
use rivqen_session::rqp::types::NewSnapshot;
use rivqen_session::rqp::types::StoredRqp;
use rivqen_template::limits::TemplateLimits;
use rivqen_template::rqp::split_rqp;
use rivqen_testkit::store::FakeStore;

/// A page with three blocks (the example page of manifest and patch
/// section 1.1).
const PAGE: &str = "<!DOCTYPE html>\n<html>\n<head>\n  <title data-rq-block=\"title\">Shop</title>\n</head>\n<body>\n  <header>Static header</header>\n  <p class=\"price\" data-rq-block=\"price\">120.00</p>\n  <script type=\"application/json\" data-rq-block=\"cart\">{\"items\":3}</script>\n</body>\n</html>\n";
const URL: &str = "https://shop.example/catalog?id=7";
const HOST: &str = "shop.example";
const NOW: UnixTime = UnixTime(1_800_000_000);

/// Request values with no field: an entry without `Vary` entries does not
/// read them.
const NO_VALUES: RequestValues<'static> = RequestValues {
    session_fields: &[],
    platform_fields: &[],
};

fn vary_key() -> VaryKey {
    VaryKey(Secret::new([9; 32]))
}

/// [`record::stored_snapshot`] with no request values (the tests of the
/// `Vary` entries call it with values).
fn stored_snapshot(
    entry: &StoredEntry,
    partition: Partition,
    url: &rivqen_url::ParsedUrl,
    limits: &TemplateLimits,
) -> Option<StoredRqp> {
    record::stored_snapshot(entry, partition, url, &NO_VALUES, &vary_key(), limits)
}

/// [`record::commit`] with no request values.
fn commit(
    basis: &WriteBasis,
    snapshot: &NewSnapshot,
    host: &str,
    freshness: Freshness<'_>,
) -> CacheTransaction {
    record::commit(basis, snapshot, host, freshness, &NO_VALUES, &vary_key())
        .expect("a target that the navigation may write")
}

fn me() -> PartitionId {
    PartitionId::from_bytes([1; 32])
}

fn mine() -> Partition {
    Partition::Scoped(me())
}

fn limits() -> TemplateLimits {
    TemplateLimits::default()
}

fn parsed() -> rivqen_url::ParsedUrl {
    rivqen_url::parse(URL).unwrap()
}

fn key(partition: Partition) -> CacheKey {
    entry_key(partition, &parsed())
}

fn meta_of(page: &[u8], policy: Option<Policy>, limits: Option<Limits>) -> SnapshotMeta {
    let analysis = split_rqp(page, &TemplateLimits::default()).unwrap();
    SnapshotMeta {
        template_revision: analysis.template_revision,
        page_revision: analysis.page_revision(policy.as_ref(), limits.as_ref()),
        blocks: analysis
            .blocks
            .iter()
            .map(|block| block.descriptor.clone())
            .collect(),
        policy,
        limits,
    }
}

fn snapshot_with(page: &str, partition: Partition, policy: Option<Policy>) -> NewSnapshot {
    let limits = Some(Limits {
        max_patch_bytes: Some(4096),
    });
    NewSnapshot {
        partition,
        url: rivqen_url::parse(URL).unwrap().binding_url().to_owned(),
        original: page.as_bytes().to_vec(),
        analysis: split_rqp(page.as_bytes(), &TemplateLimits::default()).unwrap(),
        meta: meta_of(page.as_bytes(), policy, limits),
        from_delta: false,
    }
}

fn public_policy() -> Policy {
    Policy {
        mode: Some(Mode::Public),
        ttl_seconds: Some(60),
        offline: Some(true),
    }
}

/// The page fields that a commit of [`response_fields`] stores (H-169).
fn page_fields() -> Vec<FieldLine> {
    vec![FieldLine::new(
        "content-security-policy",
        "default-src 'self'",
    )]
}

/// The response fields of the full document of the tests: the page fields
/// and the fields that the filter of H-169 drops.
fn response_fields() -> Vec<FieldLine> {
    vec![
        FieldLine::new("Content-Type", "text/html; charset=utf-8"),
        FieldLine::new("Content-Security-Policy", "default-src 'self'"),
        FieldLine::new("Set-Cookie", "a=1"),
    ]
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
        key: key(target),
        request_epoch: store.partition_epoch(mine()).unwrap(),
        target_epoch: store.partition_epoch(target).unwrap(),
        site_epoch: store.site_epoch().unwrap(),
        expect,
    }
}

fn applied(store: &mut FakeStore, txn: CacheTransaction) {
    let outcome = store.apply(txn).unwrap();
    assert!(
        matches!(outcome, TxnOutcome::Applied { version: Some(_) }),
        "{outcome:?}"
    );
}

/// The entry that a commit of `snapshot` into its partition stores.
fn stored(snapshot: &NewSnapshot) -> StoredEntry {
    let mut store = store();
    let target = snapshot.partition;
    let basis = basis_of(&mut store, target, Expect::Absent);
    applied(
        &mut store,
        commit(
            &basis,
            snapshot,
            HOST,
            Freshness::Response {
                fields: &response_fields(),
                request_time: NOW,
                response_time: NOW.plus(1),
            },
        ),
    );
    store
        .read(target, &key(target), NOW.plus(1))
        .unwrap()
        .unwrap()
}

fn sample() -> StoredEntry {
    stored(&snapshot_with(PAGE, mine(), None))
}

/// A change of a stored entry.
type Change = fn(&mut StoredEntry);

fn read(entry: &StoredEntry) -> bool {
    stored_snapshot(entry, entry.meta.partition, &parsed(), &limits()).is_some()
}

// ---- round trip ----

#[test]
fn rqp_record_read_round_trip_gives_the_snapshot_back() {
    for (partition, policy) in [(mine(), None), (Partition::Public, Some(public_policy()))] {
        let snapshot = snapshot_with(PAGE, partition, policy);
        let entry = stored(&snapshot);
        let back = stored_snapshot(&entry, partition, &parsed(), &limits()).unwrap();
        assert_eq!(back.partition, partition);
        assert_eq!(back.original, snapshot.original);
        assert_eq!(back.analysis, snapshot.analysis);
        assert_eq!(back.meta, snapshot.meta);
        assert_eq!(back.version, entry.version);
        // DL-231 (c): U of the URL of the read.
        assert_eq!(back.url, parsed().binding_url());
        assert_eq!(back.stored_cache_control, entry.meta.policy.cache_control);
        assert_eq!(entry.body.fields, page_fields());
    }
}

#[test]
fn rqp_record_read_round_trip_of_a_patched_snapshot() {
    let mut store = store();
    let first = snapshot_with(PAGE, mine(), None);
    let basis = basis_of(&mut store, mine(), Expect::Absent);
    applied(
        &mut store,
        commit(
            &basis,
            &first,
            HOST,
            Freshness::Response {
                fields: &[FieldLine::new("cache-control", "max-age=60")],
                request_time: NOW,
                response_time: NOW.plus(1),
            },
        ),
    );
    let base = store
        .read(mine(), &key(mine()), NOW.plus(1))
        .unwrap()
        .unwrap();

    let patched_page = PAGE.replace("120.00", "99.00");
    let patched = NewSnapshot {
        from_delta: true,
        ..snapshot_with(&patched_page, mine(), None)
    };
    let basis = basis_of(&mut store, mine(), Expect::Version(base.version));
    applied(
        &mut store,
        commit(
            &basis,
            &patched,
            HOST,
            Freshness::Patched {
                base: &base,
                fields: &[],
                request_time: NOW.plus(50),
                response_time: NOW.plus(51),
            },
        ),
    );
    let entry = store
        .read(mine(), &key(mine()), NOW.plus(51))
        .unwrap()
        .unwrap();
    let back = stored_snapshot(&entry, mine(), &parsed(), &limits()).unwrap();
    // DL-231 (b): the directives stored with S, for the store decision of
    // the next patched snapshot.
    assert_eq!(
        back.stored_cache_control,
        rivqen_cache::header::parse_cache_control(&[FieldLine::new("cache-control", "max-age=60")])
    );
    assert_eq!(back.original, patched_page.as_bytes());
    assert_eq!(back.meta, patched.meta);
    assert_ne!(back.meta.page_revision, first.meta.page_revision);
    assert_eq!(
        entry.meta.policy.cache_control,
        base.meta.policy.cache_control
    );
    assert_eq!(entry.meta.policy.response_time, NOW.plus(51));
    assert_eq!(store.list().unwrap().len(), 1);
}

#[test]
fn rqp_record_read_is_none_for_another_partition_or_key() {
    let entry = sample();
    assert!(read(&entry));
    let theirs = Partition::Scoped(PartitionId::from_bytes([2; 32]));
    assert!(stored_snapshot(&entry, theirs, &parsed(), &limits()).is_none());
    assert!(stored_snapshot(&entry, Partition::Public, &parsed(), &limits()).is_none());
    // DL-231 (c): the key comes from the URL, so the entry of one URL is
    // never S of another URL.
    for other in [
        "https://shop.example/catalog?id=8",
        "https://shop.example/catalog",
        "http://shop.example/catalog?id=7",
        "https://www.shop.example/catalog?id=7",
    ] {
        let other = rivqen_url::parse(other).unwrap();
        assert!(stored_snapshot(&entry, mine(), &other, &limits()).is_none());
    }
}

/// DL-231 (c): U of S is U of the URL of the read; another form of the
/// same canonical URL reads the same entry and gives the same U.
#[test]
fn rqp_record_read_gives_u_of_the_url() {
    let entry = sample();
    for text in [URL, "https://SHOP.example:443/catalog?id=7#top"] {
        let url = rivqen_url::parse(text).unwrap();
        let back = stored_snapshot(&entry, mine(), &url, &limits()).unwrap();
        assert_eq!(back.url, "https://shop.example/catalog?id=7", "{text}");
        assert_eq!(back.url, url.binding_url());
    }
}

#[test]
fn rqp_record_read_is_none_for_another_form_of_the_entry() {
    let changes: [(&str, Change); 11] = [
        ("legacy protocol", |e| e.meta.protocol = Protocol::Legacy),
        ("the stored key of another URL", |e| {
            e.meta.key = entry_key(
                Partition::Scoped(me()),
                &rivqen_url::parse("https://shop.example/other").unwrap(),
            );
        }),
        ("no snapshot values", |e| e.meta.validators.rqp = None),
        ("a Vary entry of a name that never counts", |e| {
            e.meta.vary.push(VaryEntry {
                name: "accept".to_owned(),
                value: None,
            });
        }),
        ("an etag", |e| e.meta.validators.etag = Some("a".to_owned())),
        ("a template tag", |e| {
            e.meta.validators.template_tag = Some("a".to_owned());
        }),
        ("a template", |e| {
            e.body.template = Some(PageBytes::new(b"x".to_vec()));
        }),
        ("a data block", |e| {
            e.body
                .data
                .push(("{a}".to_owned(), PageBytes::new(b"x".to_vec())));
        }),
        ("another ttl_seconds", |e| {
            e.meta.policy.ttl_seconds = Some(1);
        }),
        ("no ttl_seconds", |e| e.meta.policy.ttl_seconds = None),
        ("another offline", |e| e.meta.policy.offline = true),
    ];
    for (name, change) in changes {
        let mut entry = sample();
        change(&mut entry);
        assert!(!read(&entry), "{name}");
    }
}

#[test]
fn rqp_record_read_is_none_for_a_public_entry_without_mode_public() {
    let entry = stored(&snapshot_with(
        PAGE,
        Partition::Public,
        Some(public_policy()),
    ));
    assert!(read(&entry));
    for policy in [
        None,
        Some(Policy {
            mode: Some(Mode::Private),
            ttl_seconds: Some(60),
            offline: Some(true),
        }),
    ] {
        let mut changed = entry.clone();
        // Consistent snapshot values with another mode: only the partition
        // rule fails.
        let meta = meta_of(
            PAGE.as_bytes(),
            policy,
            changed.meta.validators.rqp.as_ref().unwrap().limits,
        );
        changed.meta.policy.ttl_seconds = Some(policy.and_then(|p| p.ttl_seconds).unwrap_or(0));
        changed.meta.policy.offline = policy.and_then(|p| p.offline).unwrap_or(false);
        changed.meta.validators = Validators {
            rqp: Some(meta),
            ..Validators::default()
        };
        assert!(!read(&changed), "{policy:?}");
    }
}

#[test]
fn rqp_record_read_is_none_for_a_damaged_page() {
    let damaged = [
        // Block content: the block hash differs.
        PAGE.replace("120.00", "120.01"),
        // Template: the template revision differs.
        PAGE.replace("Static header", "Static footer"),
        // Not valid RQP markup (a block id twice).
        PAGE.replace("data-rq-block=\"cart\"", "data-rq-block=\"price\""),
        // A block less.
        PAGE.replace(" data-rq-block=\"title\"", ""),
    ];
    for page in damaged {
        let mut entry = sample();
        entry.body.page = PageBytes::new(page.into_bytes());
        assert!(!read(&entry));
    }
    let mut not_utf8 = sample();
    let mut bytes = PAGE.as_bytes().to_vec();
    bytes[40] = 0xFF;
    not_utf8.body.page = PageBytes::new(bytes);
    assert!(!read(&not_utf8));
}

#[test]
fn rqp_record_read_is_none_for_damaged_snapshot_values() {
    let base = sample();
    let meta = base.meta.validators.rqp.clone().unwrap();
    let other_revision: PageRevision = split_rqp(PAGE.as_bytes(), &limits())
        .unwrap()
        .page_revision(None, None);
    assert_ne!(other_revision, meta.page_revision);
    let other_template = split_rqp(
        PAGE.replace("Static header", "Static footer").as_bytes(),
        &limits(),
    )
    .unwrap()
    .template_revision;

    let mut cases: Vec<(&str, SnapshotMeta)> = Vec::new();
    let mut m = meta.clone();
    m.page_revision = other_revision;
    cases.push(("another page revision", m));
    let mut m = meta.clone();
    m.limits = None;
    cases.push(("another policy line (limits)", m));
    let mut m = meta.clone();
    m.policy = Some(Policy::default());
    cases.push(("another policy line (an empty policy)", m));
    let mut m = meta.clone();
    m.template_revision = other_template;
    cases.push(("another template revision", m));
    let mut m = meta.clone();
    m.blocks.swap(0, 1);
    cases.push(("blocks in another order", m));
    let mut m = meta.clone();
    m.blocks.pop();
    cases.push(("a block less", m));
    let mut m = meta.clone();
    let extra = m.blocks[0].clone();
    m.blocks.push(extra);
    cases.push(("a block more", m));
    let mut m = meta;
    m.blocks[2].sha256 = m.blocks[1].sha256;
    cases.push(("another block hash", m));

    for (name, meta) in cases {
        let mut entry = base.clone();
        entry.meta.validators.rqp = Some(meta);
        assert!(!read(&entry), "{name}");
    }
}

#[test]
fn rqp_record_read_uses_the_limits_of_the_caller() {
    let entry = sample();
    let small = TemplateLimits::new(PAGE.len() - 1, 256, 1024 * 1024, 128, 256);
    assert!(stored_snapshot(&entry, mine(), &parsed(), &small).is_none());
    let few_blocks = TemplateLimits::new(1024 * 1024, 2, 1024 * 1024, 128, 256);
    assert!(stored_snapshot(&entry, mine(), &parsed(), &few_blocks).is_none());
    let exact = TemplateLimits::new(PAGE.len(), 3, 1024 * 1024, 128, 256);
    assert!(stored_snapshot(&entry, mine(), &parsed(), &exact).is_some());
}

#[test]
fn rqp_record_read_debug_has_no_page_byte_or_url() {
    let entry = sample();
    let back = stored_snapshot(&entry, mine(), &parsed(), &limits()).unwrap();
    let text = format!("{back:?}");
    for secret in ["Shop", "120.00", "shop.example", "r1.", "t1."] {
        assert!(!text.contains(secret), "{secret} in {text}");
    }
    assert!(
        text.contains(&format!("original_len: {}", PAGE.len())),
        "{text}"
    );
}

#[test]
fn rqp_record_read_finds_nothing_after_a_commit_that_fails_closed() {
    // A commit for a snapshot of another URL removes the entry of the key;
    // nothing of that URL is readable under the key.
    let mut store = store();
    let basis = basis_of(&mut store, mine(), Expect::Absent);
    applied(
        &mut store,
        commit(
            &basis,
            &snapshot_with(PAGE, mine(), None),
            HOST,
            Freshness::Response {
                fields: &[],
                request_time: NOW,
                response_time: NOW,
            },
        ),
    );
    let mut other = snapshot_with(PAGE, mine(), None);
    other.url = "https://shop.example/other".to_owned();
    let basis = basis_of(&mut store, mine(), Expect::Any);
    let txn = commit(
        &basis,
        &other,
        HOST,
        Freshness::Response {
            fields: &[],
            request_time: NOW,
            response_time: NOW,
        },
    );
    assert!(matches!(txn.op, TxnOp::Remove { .. }));
    let outcome = store.apply(txn).unwrap();
    assert!(matches!(outcome, TxnOutcome::Applied { .. }), "{outcome:?}");
    assert_eq!(store.read(mine(), &key(mine()), NOW).unwrap(), None);
}

fn prop_config() -> ProptestConfig {
    ProptestConfig {
        cases: 256,
        failure_persistence: None,
        ..ProptestConfig::default()
    }
}

proptest! {
    #![proptest_config(prop_config())]

    /// Any change of one byte of the stored page gives no snapshot, or the
    /// snapshot of exactly the stored values (a change that the analysis
    /// does not see, for example in the case of a tag name).
    #[test]
    fn rqp_record_read_prop_a_changed_byte_never_gives_other_values(
        at in 0..PAGE.len(),
        byte in any::<u8>(),
    ) {
        let mut entry = sample();
        let mut bytes = PAGE.as_bytes().to_vec();
        bytes[at] = byte;
        entry.body.page = PageBytes::new(bytes.clone());
        if let Some(back) = stored_snapshot(&entry, mine(), &parsed(), &limits()) {
            prop_assert_eq!(&back.meta, entry.meta.validators.rqp.as_ref().unwrap());
            prop_assert_eq!(&back.original, &bytes);
            let analysis = split_rqp(&back.original, &limits()).unwrap();
            prop_assert_eq!(back.analysis, analysis);
        }
    }

    /// No stored page panics the read.
    #[test]
    fn rqp_record_read_prop_any_page_never_panics(page in proptest::collection::vec(any::<u8>(), 0..512)) {
        let mut entry = sample();
        entry.body.page = PageBytes::new(page);
        let back = stored_snapshot(&entry, mine(), &parsed(), &limits());
        prop_assert!(back.is_none_or(|snapshot| snapshot.original.len() <= 512));
    }
}
