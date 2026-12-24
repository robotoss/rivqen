// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! The cache record of an RQP snapshot (WP-08 S3 contract; cache identity
//! sections 1 to 4, freshness and store policy, H-157, H-160).
//!
//! A URL has one entry in a partition (H-160): the key has no `Vary` entry
//! and the protocol RQP. The entry keeps the original document, the values
//! of the snapshot (`Validators::rqp`), the page fields, the policy and the
//! `Vary` entries of its response (DL-231 (f)).
//!
//! # The `Vary` entries (H-160, DL-231 (f))
//!
//! The entry stores the `Vary` names of the full document response with
//! the keyed digests of the request values ([`RequestValues`], [`VaryKey`]),
//! by the rule of the legacy record (the crate module `vary`: the value of
//! a name, the HMAC input, the stored form). It is S only for a request
//! with the same values. A patched snapshot keeps the entries of S: the
//! `Vary` of a delta is about the delta (`Rq-Nonce`, RQP-01). `Vary: *`
//! stores nothing, also on a delta; a delta whose `Vary` names another
//! field that S has no entry for stores nothing (DL-233 L-1).
//!
//! The names `accept`, `if-none-match` and every `rq-*` name never count:
//! `plan_request` sets these request fields, they change with the snapshot
//! that the client holds (the delta offer), and F does not depend on them
//! (RQP-08; a server removes the `Rq-*` members of `Vary`).
//!
//! # The record
//!
//! A commit writes exactly this form, and a read ([`stored_snapshot`])
//! accepts only this form:
//!
//! - `EntryMeta`: the key and the target partition of the [`WriteBasis`],
//!   the host, the protocol RQP, the `Vary` entries (above), no etag, no
//!   template tag,
//!   the snapshot values in `Validators::rqp`, the policy (below), and the
//!   response time as the store time and the last use.
//! - `SnapshotBody`: the original document O as the page, no template, no
//!   data block, the page fields of [`entry_fields`] (H-169).
//!
//! # The page fields (H-169)
//!
//! The record takes the page fields from the freshness inputs
//! ([`entry_fields`]), so the caller cannot store other fields than the web
//! view gets:
//!
//! - [`Freshness::Response`] (F): [`fields::page_fields`] of the response
//!   fields (the filter of legacy CL-21 without `Content-Type`).
//! - [`Freshness::Patched`] (P, DL-256): [`fields::merge_page_fields`] of
//!   the stored page fields of S and the fields of the delta response, as
//!   for a `304`: a newer CSP (or a rotated nonce) of the delta reaches the
//!   patched page (INV-03, ADR-003 rule 3).
//! - [`Freshness::NotModified`] (S after a `304`):
//!   [`fields::merge_page_fields`] of the stored page fields of S and the
//!   fields of the `304`: each name of the `304` replaces the stored lines
//!   of that name (RFC 9111 section 4.3.4, as legacy CL-17).
//!
//! DL-257: when one line of the response fields or of the stored fields of
//! S is not a valid field line ([`fields::is_valid_field_line`]: a name
//! that is not a token, a control byte in a value), there are no page
//! fields ([`entry_fields`] gives `None`): the engine gives `LoadUrl` and
//! [`commit`] gives the removal. A dropped line could be a security field,
//! so a page shown without it would be weaker than a normal load.
//!
//! A stored `Content-Security-Policy` with a nonce goes again with every
//! later show of the entry, as in an HTTP cache: the nonce of a stored page
//! does not change until a new F or a `304` with a new field replaces it.
//!
//! # The policy of a commit
//!
//! The manifest members of the snapshot give `ttl_seconds` and `offline`,
//! with the defaults of manifest and patch section 1.4 for an absent member
//! (`ttl_seconds` 0, `offline` false). The other members:
//!
//! - [`Freshness::Response`] (a full document):
//!   [`rivqen_cache::policy::from_response_fields`] of the response fields
//!   and times.
//! - [`Freshness::Patched`] (the result of a delta, H-157 "as a `304`
//!   does", DL-231 (d)): the `Cache-Control` directives and `Expires` of
//!   the stored policy of the base entry S, as they were stored; `Date` and
//!   `Age` of the delta response fields (with the rule of
//!   [`rivqen_cache::policy::from_response_fields`]); the request time and
//!   the response time of the delta. The delta has only `no-store` (RQP-01,
//!   DL-199) as a message, so its directives and its `Expires` are not
//!   inputs; RFC 9111 section 4.3.4 updates the stored fields of a
//!   revalidated response with the fields of the response, so the age of
//!   the patched snapshot counts from the delta.
//! - [`Freshness::NotModified`] (S after a `304` that confirmed it, DL-233
//!   CR-1; RFC 9111 section 4.3.4): the `Cache-Control` directives of the
//!   `304` when it has a `Cache-Control` field line, else the stored
//!   directives of S; the `Expires` of the `304` when it has an `Expires`
//!   field line, else the stored `Expires` of S; `Date` and `Age` of the
//!   `304` (with the rule of [`rivqen_cache::policy::from_response_fields`]);
//!   the request time and the response time of the `304`. The entry keeps
//!   its page, its `Vary` entries and its snapshot values (a `304` has no
//!   content); its page fields are updated by name (above).
//!
//! # Fail closed
//!
//! [`commit`] and [`remove`] give no transaction (`None`) when the target
//! of the [`WriteBasis`] is neither the request partition nor `public`
//! (DL-233 L-2). Else a commit writes nothing that a read would not accept
//! for its key: [`commit`] gives the removal of the entry of the basis in
//! place of the replace when one of these holds:
//!
//! - the snapshot is in another partition than the target, or the target
//!   is `public` and the manifest mode is not `public` (H-61);
//! - U of the snapshot does not parse or does not give the key of the
//!   basis;
//! - `host` is not the host of U (DL-233 L-3; the site clear reads it);
//! - the kind of the snapshot and the freshness differ (DL-233 L-5):
//!   [`Freshness::Response`] for a patched snapshot
//!   (`NewSnapshot::from_delta`), or [`Freshness::Patched`] for a full
//!   document;
//! - for [`Freshness::Patched`], the base entry S is not an RQP entry, its
//!   key is not [`entry_key`] of its partition and U, or its partition is
//!   neither the target nor `public` (DL-233 L-5);
//! - for [`Freshness::NotModified`], the snapshot is a patched snapshot, or
//!   the base entry S is not the entry of the basis: not an RQP entry, not
//!   in the target partition (a `304` never moves S), not under the key of
//!   the basis, another host, a precondition other than the version of S,
//!   or a page or snapshot values other than the ones of the snapshot;
//! - there are no page fields ([`entry_fields`]): a line of the response
//!   fields or of the stored fields of S is not a valid field line
//!   (DL-257), or the page fields are over the head gate
//!   ([`fields::within_head_limits`]: 64 KiB for one line, 256 KiB for all
//!   lines; only a merge, of a delta or of a `304`, can pass it);
//! - the full document has `Vary: *`;
//! - for [`Freshness::Patched`] and [`Freshness::NotModified`], the `Vary`
//!   of the delta or of the `304` is `*` or names a field, other than the
//!   RQP names below, that S has no entry for (DL-233 L-1), or the `Vary`
//!   entries of S do not have the stored form or are not the entries of the
//!   request values.
//!
//! # Resource limits
//!
//! A read runs one markup analysis of the stored page with the limits of
//! the caller (`split_rqp`: linear, bounded by `max_document_bytes`), one
//! digest for each stored `Vary` entry (linear in the request fields, after
//! one sort of them) and copies the page once. A commit copies the page and
//! the snapshot values once, checks each field line once (DL-257, linear),
//! filters the page fields once (`O(n log n)` in the lines; at most 256 KiB are stored) and parses U once (at most 8 192
//! bytes, `rivqen_url::MAX_URL_BYTES`).
//!
//! `Debug` of the types of this module writes no URL, field value, digest
//! or page byte: only versions, counts and lengths.

use rivqen_cache::header::{Vary, parse_vary};
use rivqen_cache::key::{KeyParts, Partition, Protocol, VaryEntry, cache_key};
use rivqen_cache::policy::{EntryPolicy, from_response_fields};
use rivqen_cache::txn::{
    CacheTransaction, EntryMeta, Epoch, Expect, Preconditions, SnapshotBody, StoredEntry, TxnOp,
    Validators, Writer,
};
use rivqen_model::http::FieldLine;
use rivqen_model::ids::{CacheKey, PartitionId};
use rivqen_model::safe::PageBytes;
use rivqen_model::time::UnixTime;
use rivqen_proto::types::{Mode, SnapshotMeta};
use rivqen_template::limits::TemplateLimits;
use rivqen_template::rqp::{RqpDocument, split_rqp};
use rivqen_url::ParsedUrl;

use super::fields;
use super::types::{NewSnapshot, StoredRqp};
use crate::vary;
pub use crate::vary::{RequestValues, VaryKey};

/// The key of the one RQP entry of `url` in `partition` (H-160): the cache
/// key of identity section 1 with no `Vary` entry, the protocol RQP and no
/// locale. `partition` is the request partition or `public`.
#[must_use]
pub fn entry_key(partition: Partition, url: &ParsedUrl) -> CacheKey {
    let canonical_url = url.cache_url(&[]);
    cache_key(&KeyParts {
        partition,
        origin: url.origin(),
        canonical_url: &canonical_url,
        vary: &[],
        protocol: Protocol::Rqp,
        locale: None,
    })
}

/// The snapshot S of a stored entry for a request to `url` in
/// `partition`, or `None`: another protocol, no snapshot values, an
/// original document whose markup analysis does not give the stored values
/// (the page revision with the policy line of the manifest), or another
/// partition or key than the ones of `url`.
///
/// The checks, in this order; the first one that fails gives `None`:
///
/// 1. The protocol is RQP, the stored partition is `partition`, and the
///    stored key is [`entry_key`] of `partition` and `url` (DL-231 (c)): a
///    caller cannot read the entry of another URL as S of `url`.
/// 2. The entry has the form of a commit (module documentation): snapshot
///    values, `Vary` entries in the stored form, no etag, no template tag,
///    no template, no data block; `ttl_seconds` and `offline` of the policy
///    are the values of the manifest members; an entry in `public` has the
///    manifest mode `public` (H-61).
/// 3. Each stored `Vary` entry is the entry of its name for `values` and
///    `key` (H-160, DL-231 (f)): another variant is not S of this request.
/// 4. `split_rqp` of the stored page with `limits` succeeds and gives the
///    stored template revision and the stored block descriptors in order.
/// 5. The page revision of that analysis with the stored `policy` and
///    `limits` members is the stored page revision.
///
/// [`StoredRqp::url`] is U of `url` (`ParsedUrl::binding_url`): the key
/// and U come from the same parsed URL. The record stores no URL. [`StoredRqp::stored_cache_control`] is the `Cache-Control`
/// of the stored policy (DL-231 (b)).
#[must_use]
pub fn stored_snapshot(
    entry: &StoredEntry,
    partition: Partition,
    url: &ParsedUrl,
    values: &RequestValues<'_>,
    key: &VaryKey,
    limits: &TemplateLimits,
) -> Option<StoredRqp> {
    let cache_key = entry_key(partition, url);
    let (analysis, meta) = checked_record(entry, partition, cache_key, values, key, limits)?;
    Some(StoredRqp {
        partition,
        url: url.binding_url().to_owned(),
        original: entry.body.page.as_slice().to_vec(),
        analysis,
        meta: meta.clone(),
        version: entry.version,
        stored_cache_control: entry.meta.policy.cache_control,
    })
}

/// Who writes and what it saw (DL-220): the request partition of the
/// navigation and the epochs of its lookup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WriteBasis {
    /// The partition of the request.
    pub request_partition: PartitionId,
    /// The target partition of the write (the request partition or
    /// `public`).
    pub target: Partition,
    /// The key of the entry in the target partition.
    pub key: CacheKey,
    /// The epoch of the request partition at the lookup.
    pub request_epoch: Epoch,
    /// The epoch of the target partition at the lookup.
    pub target_epoch: Epoch,
    /// The epoch of the site clear at the lookup.
    pub site_epoch: Epoch,
    /// The state of the entry that the navigation saw.
    pub expect: Expect,
}

impl WriteBasis {
    /// The preconditions of a write of the navigation: always a request
    /// writer (DL-220).
    #[must_use]
    pub const fn preconditions(&self) -> Preconditions {
        Preconditions {
            entry: self.expect,
            writer: Writer::request(self.request_partition, self.request_epoch),
            partition_epoch: self.target_epoch,
            site_epoch: self.site_epoch,
        }
    }
}

/// The freshness inputs of a write.
#[derive(Clone, Copy)]
pub enum Freshness<'a> {
    /// A full document: the policy from its response fields and times.
    Response {
        /// The response field lines of the full document.
        fields: &'a [FieldLine],
        /// When the request was sent.
        request_time: UnixTime,
        /// When the response head arrived.
        response_time: UnixTime,
    },
    /// A patched snapshot (H-157, DL-231 (d)): the response directives and
    /// `Expires` of the base snapshot S, the `Date` and `Age` of the delta
    /// response, and the times of the delta. The page fields of S updated
    /// by name with the delta (DL-256).
    Patched {
        /// The stored entry of S.
        base: &'a StoredEntry,
        /// The response field lines of the delta (the policy reads only
        /// `Date` and `Age`; the page fields read all of them, DL-256).
        fields: &'a [FieldLine],
        /// When the delta request was sent.
        request_time: UnixTime,
        /// When the delta response head arrived.
        response_time: UnixTime,
    },
    /// The stored snapshot S after a `304` that confirmed it (DL-233 CR-1;
    /// RFC 9111 section 4.3.4): the entry keeps its content; its policy
    /// takes `Date`, `Age` and the times of the `304`, and its
    /// `Cache-Control` and `Expires` when the `304` has these fields.
    NotModified {
        /// The stored entry of S (the entry that the `304` confirmed).
        base: &'a StoredEntry,
        /// The field lines of the `304`.
        fields: &'a [FieldLine],
        /// When the conditional request was sent.
        request_time: UnixTime,
        /// When the `304` arrived.
        response_time: UnixTime,
    },
}

impl core::fmt::Debug for Freshness<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Response { fields, .. } => f
                .debug_struct("Response")
                .field("fields", &fields.len())
                .finish_non_exhaustive(),
            Self::Patched { base, fields, .. } => f
                .debug_struct("Patched")
                .field("base", &base.version)
                .field("fields", &fields.len())
                .finish_non_exhaustive(),
            Self::NotModified { base, fields, .. } => f
                .debug_struct("NotModified")
                .field("base", &base.version)
                .field("fields", &fields.len())
                .finish_non_exhaustive(),
        }
    }
}

/// The transaction that stores `snapshot` under the key of `basis`: a
/// replace with the original document, the page fields of [`entry_fields`],
/// the snapshot values in `Validators::rqp`, the policy of `freshness` and
/// the `Vary` entries (module documentation): of the full document fields
/// with `values` and `key` ([`Freshness::Response`]), or of the base entry
/// S ([`Freshness::Patched`], [`Freshness::NotModified`]).
///
/// `None` (no transaction) when the target of `basis` is neither the
/// request partition nor `public` (DL-233 L-2): the navigation never writes
/// into another scoped partition, so not even its removal is given.
///
/// Else [`remove`] of `basis` in place of the replace (fail closed) when
/// the checks of the module documentation ("Fail closed") do not all hold.
#[must_use]
pub fn commit(
    basis: &WriteBasis,
    snapshot: &NewSnapshot,
    host: &str,
    freshness: Freshness<'_>,
    values: &RequestValues<'_>,
    key: &VaryKey,
) -> Option<CacheTransaction> {
    if !target_allowed(basis) {
        return None;
    }
    if !writable(basis, snapshot, host, freshness) {
        return remove(basis);
    }
    let Some(vary) = vary_of(freshness, values, key) else {
        return remove(basis);
    };
    let Some(fields) = entry_fields(freshness) else {
        return remove(basis);
    };
    let policy = policy_of(freshness, &snapshot.meta);
    let meta = EntryMeta {
        key: basis.key,
        partition: basis.target,
        host: host.to_owned(),
        protocol: Protocol::Rqp,
        vary,
        validators: Validators {
            etag: None,
            template_tag: None,
            rqp: Some(snapshot.meta.clone()),
        },
        policy,
        stored_at: policy.response_time,
        last_used_at: policy.response_time,
    };
    let body = SnapshotBody {
        page: PageBytes::new(snapshot.original.clone()),
        template: None,
        data: Vec::new(),
        fields,
    };
    Some(CacheTransaction {
        op: TxnOp::Replace {
            meta: Box::new(meta),
            body: Box::new(body),
        },
        pre: basis.preconditions(),
    })
}

/// The page fields of a write with `freshness` (module documentation, "The
/// page fields"; H-169, DL-256), or `None` when the response fields or the
/// stored fields of S have a line that is not a valid field line
/// ([`fields::is_valid_field_line`], DL-257) or when the page fields are
/// over the head gate ([`fields::within_head_limits`]). The engine gives
/// the web view the same fields with the shown document, also when the
/// decision writes nothing; `None` gives `LoadUrl`.
#[must_use]
pub fn entry_fields(freshness: Freshness<'_>) -> Option<Vec<FieldLine>> {
    // F has no stored lines: the merge with none is `page_fields` of F.
    let (stored, response): (&[FieldLine], &[FieldLine]) = match freshness {
        Freshness::Response { fields, .. } => (&[], fields),
        Freshness::Patched { base, fields, .. } | Freshness::NotModified { base, fields, .. } => {
            (&base.body.fields, fields)
        }
    };
    // DL-257: one invalid line refuses the whole set; dropping it could
    // drop a security field (a page with no CSP).
    if !all_valid(stored) || !all_valid(response) {
        return None;
    }
    let page = fields::merge_page_fields(stored, response);
    fields::within_head_limits(&page).then_some(page)
}

/// DL-257: true when every line of `lines` is a valid field line
/// ([`fields::is_valid_field_line`]).
fn all_valid(lines: &[FieldLine]) -> bool {
    lines.iter().all(fields::is_valid_field_line)
}

/// The transaction that removes the entry of `basis`, or `None` when the
/// target of `basis` is neither the request partition nor `public`
/// (DL-233 L-2).
#[must_use]
pub fn remove(basis: &WriteBasis) -> Option<CacheTransaction> {
    target_allowed(basis).then(|| CacheTransaction {
        op: TxnOp::Remove {
            partition: basis.target,
            key: basis.key,
        },
        pre: basis.preconditions(),
    })
}

/// DL-233 L-2: the navigation writes only into its own partition or into
/// `public`.
fn target_allowed(basis: &WriteBasis) -> bool {
    basis.target == Partition::Scoped(basis.request_partition) || basis.target == Partition::Public
}

/// `ttl_seconds` of a manifest without the member (manifest and patch
/// section 1.4).
const DEFAULT_TTL_SECONDS: u32 = 0;

/// The `ttl_seconds` of the manifest members of `meta`, or the default.
fn ttl_of(meta: &SnapshotMeta) -> u32 {
    meta.policy
        .and_then(|policy| policy.ttl_seconds)
        .unwrap_or(DEFAULT_TTL_SECONDS)
}

/// The `offline` of the manifest members of `meta`, or the default `false`.
fn offline_of(meta: &SnapshotMeta) -> bool {
    meta.policy
        .and_then(|policy| policy.offline)
        .unwrap_or(false)
}

/// True when an entry with the snapshot values `meta` may be in
/// `partition`: `public` only with the manifest mode `public` (H-61; the
/// default mode is `private`).
fn partition_allowed(partition: Partition, meta: &SnapshotMeta) -> bool {
    partition != Partition::Public
        || meta.policy.and_then(|policy| policy.mode) == Some(Mode::Public)
}

/// The checks of [`commit`] before a replace (module documentation, "Fail
/// closed"), except the `Vary` checks ([`vary_of`]). U of `snapshot` is
/// parsed once.
fn writable(
    basis: &WriteBasis,
    snapshot: &NewSnapshot,
    host: &str,
    freshness: Freshness<'_>,
) -> bool {
    let Ok(url) = rivqen_url::parse(&snapshot.url) else {
        return false;
    };
    snapshot.partition == basis.target
        && partition_allowed(basis.target, &snapshot.meta)
        && entry_key(basis.target, &url) == basis.key
        && is_host_of(host, &url)
        && kind_matches(basis, snapshot, host, freshness, &url)
}

/// DL-233 L-3: `host` is the host of `url`, byte for byte:
/// [`ParsedUrl::host`] (ASCII lower case; an IPv6 literal keeps its
/// brackets; CR-4 of DL-238). An empty host never matches (fail closed;
/// `rivqen_url::parse` gives no URL without a host).
fn is_host_of(host: &str, url: &ParsedUrl) -> bool {
    !host.is_empty() && host == url.host()
}

/// DL-233 L-5: [`Freshness::Response`] only for a full document;
/// [`Freshness::Patched`] only for a patched snapshot whose base S is an
/// RQP entry with the key of U (`url`) in its own partition, and that
/// partition is the target or `public` (a delta on a scoped S never moves
/// to `public`, `delta_partition`). DL-233 CR-1:
/// [`Freshness::NotModified`] only for a snapshot that is S itself (its
/// page and its snapshot values), whose base is the RQP entry of the basis
/// (the target partition, the key, the host and the version of the
/// precondition).
fn kind_matches(
    basis: &WriteBasis,
    snapshot: &NewSnapshot,
    host: &str,
    freshness: Freshness<'_>,
    url: &ParsedUrl,
) -> bool {
    match freshness {
        Freshness::Response { .. } => !snapshot.from_delta,
        Freshness::Patched { base, .. } => {
            let stored = &base.meta;
            snapshot.from_delta
                && stored.protocol == Protocol::Rqp
                && (stored.partition == basis.target || stored.partition == Partition::Public)
                && stored.key == entry_key(stored.partition, url)
        }
        Freshness::NotModified { base, .. } => {
            let stored = &base.meta;
            !snapshot.from_delta
                && stored.protocol == Protocol::Rqp
                && stored.partition == basis.target
                && stored.key == basis.key
                && stored.host == host
                && basis.expect == Expect::Version(base.version)
                && stored.validators.rqp.as_ref() == Some(&snapshot.meta)
                && base.body.page.as_slice() == snapshot.original.as_slice()
        }
    }
}

/// The `Vary` names that never count for RQP (module documentation):
/// `accept`, `if-none-match` and every `rq-*` name, in lower case.
fn is_rqp_request_name(name: &str) -> bool {
    name == "accept" || name == "if-none-match" || name.starts_with("rq-")
}

/// The `Vary` entries of a commit, or `None` (fail closed): `Vary: *` of a
/// full document; for a patched snapshot or S after a `304`, a `Vary` of
/// the delta or of the `304` that [`delta_vary_allowed`] refuses, or
/// entries of S that do not have the stored form or are not the entries of
/// `values`.
fn vary_of(
    freshness: Freshness<'_>,
    values: &RequestValues<'_>,
    key: &VaryKey,
) -> Option<Vec<VaryEntry>> {
    match freshness {
        Freshness::Response { fields, .. } => {
            vary::vary_entries(fields, values, &key.0, is_rqp_request_name)
        }
        Freshness::Patched { base, fields, .. } | Freshness::NotModified { base, fields, .. } => {
            let stored = &base.meta.vary;
            (delta_vary_allowed(fields, stored)
                && vary::stored_form(stored, is_rqp_request_name)
                && vary::same_values(stored, values, &key.0))
            .then(|| stored.clone())
        }
    }
}

/// DL-233 L-1: the `Vary` of the delta response `fields` allows the
/// patched snapshot to keep the entries of S (`stored`). It does not for
/// `Vary: *` (also a member that is not a field name, `parse_vary`), and
/// not for a name that is not an RQP name of DL-232 (b)
/// ([`is_rqp_request_name`]) and that S has no entry for: the patched page
/// may depend on a request field that the entries of S do not check.
/// `Vary: Rq-Nonce` (RQP-01) is the normal case: it allows.
///
/// `stored` is in the stored form (sorted names) when [`vary_of`] keeps
/// it, so a binary search finds a name; for an entry list that is not
/// sorted the search may miss, and the commit is a removal either way.
fn delta_vary_allowed(fields: &[FieldLine], stored: &[VaryEntry]) -> bool {
    match parse_vary(fields) {
        Vary::Any => false,
        Vary::None => true,
        Vary::Names(names) => names.iter().all(|name| {
            is_rqp_request_name(name)
                || stored
                    .binary_search_by(|entry| entry.name.as_str().cmp(name.as_str()))
                    .is_ok()
        }),
    }
}

/// The policy of a commit (module documentation).
fn policy_of(freshness: Freshness<'_>, meta: &SnapshotMeta) -> EntryPolicy {
    let policy = match freshness {
        Freshness::Response {
            fields,
            request_time,
            response_time,
        } => from_response_fields(fields, request_time, response_time),
        Freshness::Patched {
            base,
            fields,
            request_time,
            response_time,
        } => EntryPolicy {
            cache_control: base.meta.policy.cache_control,
            expires: base.meta.policy.expires,
            ..from_response_fields(fields, request_time, response_time)
        },
        Freshness::NotModified {
            base,
            fields,
            request_time,
            response_time,
        } => {
            let update = from_response_fields(fields, request_time, response_time);
            let stored = &base.meta.policy;
            EntryPolicy {
                cache_control: if has_line(fields, "cache-control") {
                    update.cache_control
                } else {
                    stored.cache_control
                },
                expires: if has_line(fields, "expires") {
                    update.expires
                } else {
                    stored.expires
                },
                ..update
            }
        }
    };
    EntryPolicy {
        ttl_seconds: Some(ttl_of(meta)),
        offline: offline_of(meta),
        ..policy
    }
}

/// True when `fields` has a line of the lower-case `name` (ASCII
/// case-insensitive; RFC 9111 section 4.3.4 updates only the fields that
/// the `304` has).
fn has_line(fields: &[FieldLine], name: &str) -> bool {
    fields.iter().any(|line| line.is(name))
}

/// Checks 1 to 5 of [`stored_snapshot`]: the form of the entry, the `Vary`
/// entries, the markup analysis of the stored page and the stored snapshot
/// values.
fn checked_record<'e>(
    entry: &'e StoredEntry,
    partition: Partition,
    cache_key: CacheKey,
    values: &RequestValues<'_>,
    key: &VaryKey,
    limits: &TemplateLimits,
) -> Option<(RqpDocument, &'e SnapshotMeta)> {
    let stored = &entry.meta;
    if stored.protocol != Protocol::Rqp || stored.partition != partition || stored.key != cache_key
    {
        return None;
    }
    let meta = stored.validators.rqp.as_ref()?;
    let body = &entry.body;
    let commit_form = vary::stored_form(&stored.vary, is_rqp_request_name)
        && stored.validators.etag.is_none()
        && stored.validators.template_tag.is_none()
        && body.template.is_none()
        && body.data.is_empty()
        && stored.policy.ttl_seconds == Some(ttl_of(meta))
        && stored.policy.offline == offline_of(meta)
        && partition_allowed(partition, meta);
    if !commit_form || !vary::same_values(&stored.vary, values, &key.0) {
        return None;
    }
    let analysis = split_rqp(body.page.as_slice(), limits).ok()?;
    let same_blocks = analysis.blocks.len() == meta.blocks.len()
        && analysis
            .blocks
            .iter()
            .zip(&meta.blocks)
            .all(|(block, stored_block)| block.descriptor == *stored_block);
    let same_values = analysis.template_revision == meta.template_revision
        && same_blocks
        && analysis.page_revision(meta.policy.as_ref(), meta.limits.as_ref()) == meta.page_revision;
    same_values.then_some((analysis, meta))
}
