// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! The cache record of an RQP snapshot (WP-08 S3 contract; cache identity
//! sections 1 to 4, freshness and store policy, H-157, H-160).
//!
//! Owner of the bodies and of the private items: lane L2 (T-02). The public
//! items are the contract. Until L2 is integrated, no entry is a snapshot
//! and every write is a removal (fail closed).
//!
//! A URL has one entry in a partition (H-160): the key has no `Vary` entry
//! and the protocol RQP. The entry keeps the original document, the values
//! of the snapshot (`Validators::rqp`), the page fields and the policy.

use rivqen_cache::key::Partition;
use rivqen_cache::txn::{
    CacheTransaction, Epoch, Expect, Preconditions, StoredEntry, TxnOp, Writer,
};
use rivqen_model::http::FieldLine;
use rivqen_model::ids::{CacheKey, PartitionId};
use rivqen_model::time::UnixTime;
use rivqen_template::limits::TemplateLimits;
use rivqen_url::ParsedUrl;

use super::types::{NewSnapshot, StoredRqp};

/// The key of the one RQP entry of `url` in `partition` (H-160): the cache
/// key of identity section 1 with no `Vary` entry, the protocol RQP and no
/// locale. `partition` is the request partition or `public`.
#[must_use]
pub fn entry_key(partition: Partition, url: &ParsedUrl) -> CacheKey {
    let _ = (partition, url);
    CacheKey::from_bytes([0; 32])
}

/// The snapshot of a stored entry, or `None`: another protocol, no snapshot
/// values, an original document whose markup analysis does not give the
/// stored values (the page revision with the policy line of the manifest),
/// or another partition or key than asked.
#[must_use]
pub fn stored_snapshot(
    entry: &StoredEntry,
    partition: Partition,
    key: CacheKey,
    limits: &TemplateLimits,
) -> Option<StoredRqp> {
    let _ = (entry, partition, key, limits);
    None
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
    /// A patched snapshot (H-157): the response directives of the base
    /// snapshot S and the time of the delta as the new response time.
    Patched {
        /// The stored entry of S.
        base: &'a StoredEntry,
        /// When the delta request was sent.
        request_time: UnixTime,
        /// When the delta response head arrived.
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
            Self::Patched { base, .. } => f
                .debug_struct("Patched")
                .field("base", &base.version)
                .finish_non_exhaustive(),
        }
    }
}

/// The transaction that stores `snapshot` under the key of `basis`: a
/// replace with the original document, the page fields, the snapshot values
/// in `Validators::rqp` and the policy of `freshness`.
#[must_use]
pub fn commit(
    basis: &WriteBasis,
    snapshot: &NewSnapshot,
    host: &str,
    page_fields: &[FieldLine],
    freshness: Freshness<'_>,
) -> CacheTransaction {
    let _ = (snapshot, host, page_fields, freshness);
    remove(basis)
}

/// The transaction that removes the entry of `basis`.
#[must_use]
pub fn remove(basis: &WriteBasis) -> CacheTransaction {
    CacheTransaction {
        op: TxnOp::Remove {
            partition: basis.target,
            key: basis.key,
        },
        pre: basis.preconditions(),
    }
}
