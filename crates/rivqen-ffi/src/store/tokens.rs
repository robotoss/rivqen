// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

use rivqen_cache::txn::{EntryMeta, TxnOp};
use rivqen_core::{
    action::{CacheKey, CacheTxn},
    event::{LookupResult, Snapshot},
};
use std::{
    collections::BTreeMap,
    sync::{Mutex, MutexGuard},
};

const MAX_BYTES: u64 = 32 * 1024 * 1024;
/// All entries of a table, maintenance commits included.
const MAX_ENTRIES: usize = 64;
/// The entries that lookups and navigation commits can use (DL-269). The
/// other `MAX_ENTRIES - MAX_ROUTINE_ENTRIES` (4) stay free for maintenance
/// commits: the revoke of a partition and the clear of all sites, so the
/// account shredding of ADR-011 §4 never waits for a navigation.
const MAX_ROUTINE_ENTRIES: usize = 60;

/// Rust-only completion of a store read.
#[non_exhaustive]
pub enum LookupOutcome {
    /// Includes clean misses and the epochs needed for writes.
    Ready(LookupResult),
    /// Send `CacheFailed`. Never turn this into a writable miss.
    Failed,
}

type Request = (CacheKey, Option<CacheKey>);

enum Slot {
    Lookup(Request),
    Reading,
    Answer(LookupOutcome),
    Commit(CacheTxn),
}

fn meta_bytes(meta: &EntryMeta) -> u64 {
    let v = &meta.validators;
    let mut n = meta
        .host
        .len()
        .saturating_add(v.etag.as_ref().map_or(0, String::len))
        .saturating_add(v.template_tag.as_ref().map_or(0, String::len));
    for entry in &meta.vary {
        n = n.saturating_add(entry.name.len());
    }
    if let Some(rqp) = &v.rqp {
        for block in &rqp.blocks {
            n = n.saturating_add(block.id.as_str().len());
        }
    }
    n as u64
}
fn snapshot_bytes(s: &Snapshot) -> u64 {
    let e = s.entry();
    meta_bytes(&e.meta).saturating_add(e.body.size_bytes())
}
fn commit_bytes(txn: &CacheTxn) -> u64 {
    match &txn.transaction().op {
        TxnOp::Replace { meta, body } => meta_bytes(meta).saturating_add(body.size_bytes()),
        TxnOp::UpdateFields { fields, .. } => fields.iter().fold(0u64, |n, f| {
            n.saturating_add(f.name.len() as u64)
                .saturating_add(f.value.len() as u64)
        }),
        TxnOp::ClearSite { domain } => domain.as_ref().map_or(0, String::len) as u64,
        TxnOp::Remove { .. } | TxnOp::DisableKey { .. } | TxnOp::RevokePartition { .. } => 0,
        _ => u64::MAX,
    }
}

#[derive(Default)]
struct State {
    last: u64,
    closed: bool,
    entries: BTreeMap<u64, (Slot, u64)>,
}

impl State {
    fn fits(&self, bytes: u64) -> bool {
        self.entries
            .values()
            .fold(bytes, |n, (_, b)| n.saturating_add(*b))
            <= MAX_BYTES
    }
    fn insert(&mut self, slot: Slot, bytes: u64, maintenance: bool) -> Option<u64> {
        let limit = if maintenance {
            MAX_ENTRIES
        } else {
            MAX_ROUTINE_ENTRIES
        };
        if self.closed || self.entries.len() >= limit || !self.fits(bytes) {
            return None;
        }
        self.last = self.last.checked_add(1)?;
        self.entries.insert(self.last, (slot, bytes));
        Some(self.last)
    }
    fn close(&mut self) {
        self.closed = true;
        self.entries.clear();
    }
}

/// A maintenance commit (DL-269): the revoke of a partition or the clear of
/// all sites. It may use the reserved entries of the table.
fn is_maintenance(txn: &CacheTxn) -> bool {
    matches!(
        txn.transaction().op,
        TxnOp::RevokePartition { .. } | TxnOp::ClearSite { domain: None }
    )
}

/// Shared Rust-only token table. At most 64 slots and 32 MiB of variable
/// payload; lookups and navigation commits use at most 60 slots, the last 4
/// are for maintenance commits (DL-269). Each id belongs to this table for
/// its lifetime, even after removal.
#[derive(Default)]
pub struct TokenTable(Mutex<State>);

impl TokenTable {
    /// All entries of a table, maintenance commits included.
    pub const MAX_ENTRIES: usize = MAX_ENTRIES;
    /// The entries that lookups and navigation commits can use (DL-269).
    pub const MAX_ROUTINE_ENTRIES: usize = MAX_ROUTINE_ENTRIES;

    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|e| {
            let mut state = e.into_inner();
            state.close();
            state
        })
    }

    /// Register the keys from a core lookup. None means closed or full
    /// ([`Self::MAX_ROUTINE_ENTRIES`] entries in use).
    #[must_use]
    pub fn insert_lookup(&self, request: CacheKey, public: Option<CacheKey>) -> Option<u64> {
        self.lock()
            .insert(Slot::Lookup((request, public)), 0, false)
    }
    /// Register a core commit. None means closed or full: a maintenance
    /// commit (revoke, clear of all sites) can use all [`Self::MAX_ENTRIES`]
    /// entries, any other commit [`Self::MAX_ROUTINE_ENTRIES`] (DL-269).
    #[must_use]
    pub fn insert_commit(&self, txn: CacheTxn) -> Option<u64> {
        let bytes = commit_bytes(&txn);
        let maintenance = is_maintenance(&txn);
        self.lock().insert(Slot::Commit(txn), bytes, maintenance)
    }
    /// The number of live entries (tokens that wait for the store or the
    /// engine).
    #[must_use]
    pub fn len(&self) -> usize {
        self.lock().entries.len()
    }
    /// True when no token is live.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    /// Consume a completed read once. Pending and unrelated ids stay intact.
    #[must_use]
    pub fn take_lookup(&self, id: u64) -> Option<LookupOutcome> {
        let mut state = self.lock();
        if !matches!(state.entries.get(&id)?, (Slot::Answer(_), _)) {
            return None;
        }
        // Same lock as the variant check.
        let (Slot::Answer(answer), _) = state.entries.remove(&id)? else {
            return None;
        };
        Some(answer)
    }
    /// Cancel or roll back a token. An in-flight read cannot resurrect it.
    pub fn discard(&self, id: u64) {
        self.lock().entries.remove(&id);
    }

    pub(super) fn begin_lookup(&self, id: u64) -> Option<Request> {
        let mut state = self.lock();
        let (slot, _) = state.entries.get_mut(&id)?;
        let Slot::Lookup(request) = *slot else {
            return None;
        };
        *slot = Slot::Reading;
        Some(request)
    }
    pub(super) fn finish_lookup(&self, id: u64, answer: LookupOutcome) -> bool {
        let mut state = self.lock();
        let bytes = match &answer {
            LookupOutcome::Ready(r) => r
                .request
                .as_ref()
                .map_or(0, snapshot_bytes)
                .saturating_add(r.public.as_ref().map_or(0, snapshot_bytes)),
            LookupOutcome::Failed => 0,
        };
        let fits = state.fits(bytes);
        let Some(entry @ (Slot::Reading, _)) = state.entries.get_mut(&id) else {
            return false;
        };
        *entry = if fits {
            (Slot::Answer(answer), bytes)
        } else {
            (Slot::Answer(LookupOutcome::Failed), 0)
        };
        fits
    }

    pub(super) fn begin_commit(&self, id: u64) -> Option<CacheTxn> {
        let mut state = self.lock();
        let (slot, _) = state.entries.get_mut(&id)?;
        let Slot::Commit(txn) = slot else { return None };
        // Reserve the slot across key deletion. A concurrent insert cannot
        // take the capacity needed for a retry.
        if is_maintenance(txn) {
            // Only the holder of the store lock can begin a commit.
            return Some(txn.clone());
        }
        // Variant checked above under this lock.
        let (Slot::Commit(txn), _) = state.entries.remove(&id)? else {
            return None;
        };
        Some(txn)
    }
    pub(super) fn retained(&self, id: u64) -> bool {
        matches!(self.lock().entries.get(&id), Some((Slot::Commit(_), _)))
    }
    pub(super) fn close(&self) {
        self.lock().close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rivqen_cache::{
        key::Partition,
        txn::{CacheTransaction, Epoch, Expect, Preconditions, Writer},
    };
    use rivqen_model::ids::{CacheKey as Hash, PartitionId};

    fn txn(op: TxnOp) -> CacheTxn {
        CacheTxn::new(CacheTransaction {
            op,
            pre: Preconditions {
                entry: Expect::Any,
                writer: Writer::Maintenance,
                partition_epoch: Epoch(0),
                site_epoch: Epoch(0),
            },
        })
    }
    fn revoke() -> CacheTxn {
        txn(TxnOp::RevokePartition {
            partition: Partition::Scoped(PartitionId::from_bytes([0xab; 32])),
        })
    }
    fn key() -> CacheKey {
        CacheKey::new(Partition::Public, Hash::from_bytes([4; 32]))
    }
    fn remove() -> CacheTxn {
        txn(TxnOp::Remove {
            partition: Partition::Public,
            key: Hash::from_bytes([4; 32]),
        })
    }
    #[test]
    fn driver_io_failure_before_delete_keeps_only_maintenance_tokens() {
        use crate::store::{FfiStoreError, object::apply_commit};
        use rivqen_cache::driver::{StoreError, StoreErrorKind};

        // The file driver does no maintenance I/O before key deletion.
        // Inject its unavailable result at the apply boundary, before any key call.
        for (change, keep) in [
            (revoke(), true),
            (txn(TxnOp::ClearSite { domain: None }), true),
            (remove(), false),
        ] {
            let table = TokenTable::default();
            let Some(id) = table.insert_commit(change) else {
                unreachable!("empty table")
            };
            let result = apply_commit(&table, id, |_| {
                Err(StoreError::new(StoreErrorKind::Unavailable, "io"))
            });
            assert!(
                matches!(result, Err(FfiStoreError::Failed { number: 20, token_kept, .. }) if token_kept == keep)
            );
            assert_eq!(table.begin_commit(id).is_some(), keep);
        }
    }

    fn fill_routine(table: &TokenTable) {
        for n in 1..=TokenTable::MAX_ROUTINE_ENTRIES {
            assert_eq!(table.insert_lookup(key(), None), Some(n as u64));
        }
    }

    #[test]
    fn tokens_dl269_limits_are_60_of_64() {
        assert_eq!(TokenTable::MAX_ROUTINE_ENTRIES, 60);
        assert_eq!(TokenTable::MAX_ENTRIES, 64);
    }

    #[test]
    fn tokens_dl269_61st_lookup_and_navigation_commit_are_refused() {
        let table = TokenTable::default();
        fill_routine(&table);
        assert_eq!(table.len(), 60);
        assert_eq!(table.insert_lookup(key(), None), None);
        assert_eq!(table.insert_commit(remove()), None);
        let site = txn(TxnOp::ClearSite {
            domain: Some("example.org".into()),
        });
        assert_eq!(table.insert_commit(site), None, "a clear of one site");
    }

    #[test]
    fn tokens_dl269_reserved_entries_take_maintenance_commits() {
        let table = TokenTable::default();
        fill_routine(&table);
        assert_eq!(table.insert_commit(revoke()), Some(61));
        assert_eq!(
            table.insert_commit(txn(TxnOp::ClearSite { domain: None })),
            Some(62)
        );
        assert_eq!(table.insert_commit(revoke()), Some(63));
        assert_eq!(table.insert_commit(revoke()), Some(64));
        assert_eq!(table.len(), 64);
        assert_eq!(table.insert_commit(revoke()), None, "65th entry");
        // A maintenance commit can also take a freed entry; then 64 are
        // live and a lookup is refused.
        table.discard(1);
        assert_eq!(table.insert_commit(revoke()), Some(65));
        assert_eq!(table.insert_lookup(key(), None), None);
    }

    #[test]
    fn tokens_dl269_routine_entries_below_the_bound_still_work() {
        let table = TokenTable::default();
        for _ in 1..TokenTable::MAX_ROUTINE_ENTRIES {
            assert!(table.insert_lookup(key(), None).is_some());
        }
        assert_eq!(table.insert_commit(remove()), Some(60));
        assert!(table.insert_lookup(key(), None).is_none());
        assert!(!table.is_empty());
        let empty = TokenTable::default();
        assert!(empty.is_empty());
    }
}
