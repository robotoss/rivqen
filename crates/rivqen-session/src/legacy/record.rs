// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! The cache record of a legacy session (WP-08 S2 contract; CL-12, CL-38,
//! CL-40, legacy client section 9.12, H-160).
//!
//! H-160: a URL has one entry in a partition. Its key has no `Vary` entry;
//! the entry stores the `Vary` names of its response with the keyed digests
//! of the request values, and it is visible only to a request with the same
//! values. A commit for other values replaces it.
//!
//! # The `Vary` entries (CL-12, DL-127, H-147, DL-206)
//!
//! The value of a `Vary` name, the keyed digest and the stored form are
//! the rule of the crate module `vary` (one rule for the legacy record and
//! the RQP record, DL-231 (f)): the value of a name joins the lines of
//! [`RequestValues::session_fields`] and then of
//! [`RequestValues::platform_fields`] with `", "`; the digest is
//! HMAC-SHA256 with the [`VaryKey`] over
//! `len(tag) ‖ tag ‖ len(name) ‖ name ‖ value` with the tag
//! `rivqen-vary-v1`; an absent value has no digest. The names
//! `accept-diff`, `if-none-match` and `template-tag` never count (CL-12,
//! P-03).
//!
//! # Freshness inputs of a commit
//!
//! The policy of a commit comes from the response fields with
//! [`from_response_fields`] of `rivqen-cache`: `Cache-Control`, `Age`,
//! `Expires` and `Date`. For `Expires` and `Date`, every line of the name
//! must give the same valid date; else `Expires` is not valid (already
//! expired, RFC 9111 section 5.3) and the `Date` is absent (RFC 9111
//! section 4.2.1: two values make the response stale). Legacy mode has no
//! manifest: no `ttl_seconds`, no `offline`.
//!
//! `Debug` of the types of this module writes no URL, field value, digest,
//! key byte or page byte: only versions, counts and lengths.

use core::fmt;

use rivqen_cache::key::{KeyParts, Partition, Protocol, VaryEntry, cache_key};
use rivqen_cache::policy::from_response_fields;
use rivqen_cache::txn::{
    CacheTransaction, EntryMeta, EntryVersion, Epoch, Expect, Preconditions, SnapshotBody,
    StoredEntry, TxnOp, Validators, Writer,
};
use rivqen_diff::legacy::Rebuilt;
use rivqen_integrity::legacy::{Sha1Hex, sha1_hex};
use rivqen_model::http::FieldLine;
use rivqen_model::ids::{CacheKey, PartitionId};
use rivqen_model::safe::PageBytes;
use rivqen_model::time::UnixTime;
use rivqen_proto_legacy::fields::{NOT_PAGE_FIELDS, merge_page_fields};
use rivqen_template::legacy::DataBlock;
use rivqen_url::ParsedUrl;

use crate::legacy::types::VaryKey;
use crate::vary;
pub use crate::vary::RequestValues;

/// The key of the one entry of `url` in `partition` (H-160): the cache key
/// of identity section 1 with no `Vary` entry, the protocol legacy and no
/// locale.
#[must_use]
pub fn entry_key(partition: PartitionId, url: &ParsedUrl) -> CacheKey {
    let canonical_url = url.cache_url(&[]);
    cache_key(&KeyParts {
        partition: Partition::Scoped(partition),
        origin: url.origin(),
        canonical_url: &canonical_url,
        vary: &[],
        protocol: Protocol::Legacy,
        locale: None,
    })
}

/// A visible entry (CL-38): it passed the `Vary` match (CL-12) and the
/// SHA-1 checks of its page and template (CL-40).
#[derive(Clone, PartialEq, Eq)]
pub struct LegacyRecord {
    /// The version of the stored entry (the precondition of a replace).
    pub version: EntryVersion,
    /// The page.
    pub page: String,
    /// The template.
    pub template: String,
    /// The data blocks in stored order.
    pub data: Vec<DataBlock>,
    /// The page fields (CL-21).
    pub fields: Vec<FieldLine>,
    /// The `Vary` entries of the entry.
    pub vary: Vec<VaryEntry>,
    /// The etag: the SHA-1 of the page.
    pub etag: Sha1Hex,
    /// The template tag: the SHA-1 of the template.
    pub template_tag: Sha1Hex,
}

impl fmt::Debug for LegacyRecord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LegacyRecord")
            .field("version", &self.version)
            .field("page_len", &self.page.len())
            .field("template_len", &self.template.len())
            .field("data", &self.data.len())
            .field("fields", &self.fields.len())
            .field("vary", &self.vary.len())
            .finish_non_exhaustive()
    }
}

/// The visible record of `entry` for a request with `values` (CL-12,
/// CL-40), or `None`: an entry of another protocol, a `Vary` mismatch, a
/// page or template whose SHA-1 is not its etag or template tag, or text
/// that is not UTF-8. The session removes an entry that fails CL-40.
#[must_use]
pub fn visible(
    entry: &StoredEntry,
    values: &RequestValues<'_>,
    key: &VaryKey,
) -> Option<LegacyRecord> {
    check_visible(entry, values, key).ok()
}

/// Why an entry is not visible, when the session must remove it (CL-40).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum NotVisible {
    /// The entry is not visible to these request values; it stays.
    OtherVariant,
    /// The entry fails the checks of CL-40; the session removes it.
    Damaged,
}

/// Like [`visible`], with the reason of a `None`. It does not compare the
/// partition and the key of the entry with the reader:
/// [`check_visible_in`] does, and the session uses it.
///
/// The checks, in order; the first one that fails gives the result:
///
/// 1. The protocol of the entry is legacy, and its `Vary` entries have the
///    form that [`vary_entries`] gives (lower-case field names, sorted, no
///    name twice, none of the three legacy names): else
///    [`NotVisible::Damaged`].
/// 2. Each `Vary` entry equals the entry of its name for `values`: the
///    same presence and the same digest. Else
///    [`NotVisible::OtherVariant`].
/// 3. The page, the template and each data value are UTF-8; the etag is the
///    SHA-1 of the page and the template tag is the SHA-1 of the template
///    (CL-40). Else [`NotVisible::Damaged`].
///
/// The page fields of the record are the stored lines after the filter of
/// DL-226 (b) and CL-21 (DL-229 (d)): a stored line that is not a valid
/// field line, or whose name never goes to the web view (`Set-Cookie`, a
/// hop-by-hop field, ...), is not in the record.
///
/// # Errors
///
/// [`NotVisible`] when the entry is not visible.
pub fn check_visible(
    entry: &StoredEntry,
    values: &RequestValues<'_>,
    key: &VaryKey,
) -> Result<LegacyRecord, NotVisible> {
    let meta = &entry.meta;
    if meta.protocol != Protocol::Legacy || !vary::stored_form(&meta.vary, is_legacy_request_name) {
        return Err(NotVisible::Damaged);
    }
    if !vary::same_values(&meta.vary, values, &key.0) {
        return Err(NotVisible::OtherVariant);
    }

    let body = &entry.body;
    let page = utf8(&body.page)?;
    let template = utf8(body.template.as_ref().ok_or(NotVisible::Damaged)?)?;
    let etag = sha1_hex(page.as_bytes());
    let template_tag = sha1_hex(template.as_bytes());
    if meta.validators.etag.as_deref() != Some(etag.as_str())
        || meta.validators.template_tag.as_deref() != Some(template_tag.as_str())
    {
        return Err(NotVisible::Damaged);
    }
    let data = body
        .data
        .iter()
        .map(|(block_key, value)| {
            Ok(DataBlock {
                key: block_key.clone(),
                value: utf8(value)?,
            })
        })
        .collect::<Result<Vec<_>, NotVisible>>()?;

    Ok(LegacyRecord {
        version: entry.version,
        page,
        template,
        data,
        fields: stored_page_fields(&body.fields),
        vary: meta.vary.clone(),
        etag,
        template_tag,
    })
}

/// The page fields of a stored record as the web view may get them
/// (DL-229 (d)): the filter of DL-226 (b) over the stored lines
/// (`merge_page_fields` with no response line drops a line that is not a
/// valid field line, writes the names in ASCII lowercase and sorts them by
/// name), and no line of a name of `NOT_PAGE_FIELDS` (`Set-Cookie`, the
/// hop-by-hop fields, the legacy control fields, ...). A record that a
/// commit of the session wrote holds only page fields of CL-21, so it does
/// not change. The filter does not read the `sonic-etag-key` and
/// `Connection` lines of the response: the record has no such lines.
pub(crate) fn stored_page_fields(stored: &[FieldLine]) -> Vec<FieldLine> {
    let mut fields = merge_page_fields(stored, &[]);
    fields.retain(|line| !NOT_PAGE_FIELDS.contains(&line.name.as_str()));
    fields
}

/// Like [`check_visible`] for the session of `partition` and `cache_key`
/// (DL-229 (f)): an entry whose stored partition or key is not the one of
/// the session is [`NotVisible::Damaged`] (a lookup gave the session an
/// entry that it did not ask for), before every other check.
///
/// # Errors
///
/// [`NotVisible`] when the entry is not visible.
pub fn check_visible_in(
    entry: &StoredEntry,
    partition: PartitionId,
    cache_key: CacheKey,
    values: &RequestValues<'_>,
    key: &VaryKey,
) -> Result<LegacyRecord, NotVisible> {
    if entry.meta.partition != Partition::Scoped(partition) || entry.meta.key != cache_key {
        return Err(NotVisible::Damaged);
    }
    check_visible(entry, values, key)
}

/// The `Vary` entries of a commit for a response with `response_fields`
/// (CL-12): the names of every `Vary` line except the three legacy names,
/// in lower case and sorted, each with the keyed digest of the request
/// value, or no value for an absent field. `None` for `Vary: *` (no
/// commit).
///
/// A `Vary` member that is not a field name counts as `*`
/// (`rivqen_cache::header::parse_vary`): the response is not stored.
#[must_use]
pub fn vary_entries(
    response_fields: &[FieldLine],
    values: &RequestValues<'_>,
    key: &VaryKey,
) -> Option<Vec<VaryEntry>> {
    vary::vary_entries(response_fields, values, &key.0, is_legacy_request_name)
}

/// Who writes and what it saw (DL-220, legacy client section 9.12): the
/// request partition of the session and the epochs of its lookup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WriteBasis {
    /// The partition of the session.
    pub partition: PartitionId,
    /// The key of the entry (H-160).
    pub key: CacheKey,
    /// The epoch of the partition at the lookup.
    pub partition_epoch: Epoch,
    /// The epoch of the site clear at the lookup.
    pub site_epoch: Epoch,
    /// The state of the entry that the session saw.
    pub expect: Expect,
}

impl WriteBasis {
    /// The preconditions of a write of the session: always a request writer
    /// (DL-220).
    #[must_use]
    pub const fn preconditions(&self) -> Preconditions {
        Preconditions {
            entry: self.expect,
            writer: Writer::request(self.partition, self.partition_epoch),
            partition_epoch: self.partition_epoch,
            site_epoch: self.site_epoch,
        }
    }
}

/// The content of a new record (CL-38) and the inputs of its policy.
#[derive(Clone, Copy)]
pub struct NewRecord<'a> {
    /// The host of the URL (site clear, CL-45).
    pub host: &'a str,
    /// The `Vary` entries ([`vary_entries`]).
    pub vary: &'a [VaryEntry],
    /// The page.
    pub page: &'a str,
    /// The template.
    pub template: &'a str,
    /// The data blocks in order.
    pub data: &'a [DataBlock],
    /// The page fields (CL-21).
    pub fields: &'a [FieldLine],
    /// The etag (the SHA-1 of the page).
    pub etag: Sha1Hex,
    /// The template tag (the SHA-1 of the template).
    pub template_tag: Sha1Hex,
    /// The response field lines (the freshness inputs of the policy).
    pub response_fields: &'a [FieldLine],
    /// When the request was sent.
    pub request_time: UnixTime,
    /// When the response head arrived.
    pub response_time: UnixTime,
}

impl<'a> NewRecord<'a> {
    /// The record of a checked data update (CL-27; DL-226 I-5): the page,
    /// the data blocks and the etag come from `rebuilt` itself, the
    /// template and the template tag from `base`, the visible record that
    /// `rebuilt` was built from (`Rebuilt::new` compared the response
    /// `template-tag` with the tag of `base`). The other values are the
    /// ones of the response, as for every commit.
    #[must_use]
    #[allow(clippy::too_many_arguments)] // one per value of the record that the rebuild does not give
    pub fn from_rebuilt(
        base: &'a LegacyRecord,
        rebuilt: &'a Rebuilt,
        host: &'a str,
        vary: &'a [VaryEntry],
        fields: &'a [FieldLine],
        response_fields: &'a [FieldLine],
        request_time: UnixTime,
        response_time: UnixTime,
    ) -> Self {
        Self {
            host,
            vary,
            page: rebuilt.page(),
            template: &base.template,
            data: rebuilt.data(),
            fields,
            etag: rebuilt.etag(),
            template_tag: base.template_tag,
            response_fields,
            request_time,
            response_time,
        }
    }
}

impl fmt::Debug for NewRecord<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NewRecord")
            .field("page_len", &self.page.len())
            .field("template_len", &self.template.len())
            .field("data", &self.data.len())
            .field("fields", &self.fields.len())
            .field("vary", &self.vary.len())
            .finish_non_exhaustive()
    }
}

/// The transaction that stores `record` under the key of `basis` (CL-26):
/// a replace of the entry with the expectation of `basis`. The field update
/// of CL-17 is a commit of the stored record with the merged fields.
///
/// The entry is in the partition of the session, with the protocol legacy,
/// the `Vary` entries, the etag and the template tag of `record`, the
/// policy of its response fields (module documentation), and the response
/// time as the store time and the last use. `record.vary` must be the
/// result of [`vary_entries`]: an entry with other `Vary` entries is never
/// visible ([`check_visible`], step 1).
#[must_use]
pub fn commit(basis: &WriteBasis, record: &NewRecord<'_>) -> CacheTransaction {
    let meta = EntryMeta {
        key: basis.key,
        partition: Partition::Scoped(basis.partition),
        host: record.host.to_owned(),
        protocol: Protocol::Legacy,
        vary: record.vary.to_vec(),
        validators: Validators {
            etag: Some(record.etag.as_str().to_owned()),
            template_tag: Some(record.template_tag.as_str().to_owned()),
            rqp: None,
        },
        policy: from_response_fields(
            record.response_fields,
            record.request_time,
            record.response_time,
        ),
        stored_at: record.response_time,
        last_used_at: record.response_time,
    };
    let body = SnapshotBody {
        page: text_bytes(record.page),
        template: Some(text_bytes(record.template)),
        data: record
            .data
            .iter()
            .map(|block| (block.key.clone(), text_bytes(&block.value)))
            .collect(),
        fields: record.fields.to_vec(),
    };
    CacheTransaction {
        op: TxnOp::Replace {
            meta: Box::new(meta),
            body: Box::new(body),
        },
        pre: basis.preconditions(),
    }
}

/// [`commit`] for the session URL `url` (DL-233 L-3): [`remove`] of
/// `basis` in place of the replace (fail closed) when `record.host` is not
/// [`ParsedUrl::host`] of `url`, byte for byte, or when the key of `basis`
/// is not [`entry_key`] of `url` in the partition of `basis`. A site clear
/// reads the host of an entry (CL-45, cache identity rule 5), so an entry
/// with another host could escape the clear of its site. The session
/// commits only through this function; [`commit`] stays for a caller that
/// seeds a store (the fixture runner).
#[must_use]
pub fn commit_for(basis: &WriteBasis, url: &ParsedUrl, record: &NewRecord<'_>) -> CacheTransaction {
    if record.host != url.host() || entry_key(basis.partition, url) != basis.key {
        return remove(basis);
    }
    commit(basis, record)
}

/// The transaction that removes the entry of `basis` (CL-14, CL-17, CL-18,
/// CL-19, CL-27, CL-29, CL-31, CL-40, CL-44).
#[must_use]
pub fn remove(basis: &WriteBasis) -> CacheTransaction {
    CacheTransaction {
        op: TxnOp::Remove {
            partition: Partition::Scoped(basis.partition),
            key: basis.key,
        },
        pre: basis.preconditions(),
    }
}

/// The transaction that disables the key of `basis` until `until` (CL-19).
#[must_use]
pub fn disable(basis: &WriteBasis, until: UnixTime) -> CacheTransaction {
    CacheTransaction {
        op: TxnOp::DisableKey {
            partition: Partition::Scoped(basis.partition),
            key: basis.key,
            until,
        },
        pre: basis.preconditions(),
    }
}

/// The legacy request fields that a `Vary` name never counts (CL-12, P-03).
const LEGACY_REQUEST_NAMES: [&str; 3] = ["accept-diff", "if-none-match", "template-tag"];

/// True for `accept-diff`, `if-none-match` and `template-tag`.
fn is_legacy_request_name(name: &str) -> bool {
    LEGACY_REQUEST_NAMES.contains(&name)
}

/// The text of stored bytes, or [`NotVisible::Damaged`].
fn utf8(bytes: &PageBytes) -> Result<String, NotVisible> {
    core::str::from_utf8(bytes.as_slice())
        .map(str::to_owned)
        .map_err(|_| NotVisible::Damaged)
}

/// The bytes of a text.
fn text_bytes(text: &str) -> PageBytes {
    PageBytes::new(text.as_bytes().to_vec())
}
