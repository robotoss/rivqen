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
const MAX_ENTRIES: usize = 64;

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
    fn insert(&mut self, slot: Slot, bytes: u64) -> Option<u64> {
        if self.closed || self.entries.len() >= MAX_ENTRIES || !self.fits(bytes) {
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

/// Shared Rust-only token table. At most 64 slots and 32 MiB of variable
/// payload. Each id belongs to this table for its lifetime, even after removal.
#[derive(Default)]
pub struct TokenTable(Mutex<State>);

impl TokenTable {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|e| {
            let mut state = e.into_inner();
            state.close();
            state
        })
    }

    /// Register the keys from a core lookup. None means closed or full.
    #[must_use]
    pub fn insert_lookup(&self, request: CacheKey, public: Option<CacheKey>) -> Option<u64> {
        self.lock().insert(Slot::Lookup((request, public)), 0)
    }
    /// Register a core commit. None means closed or full.
    #[must_use]
    pub fn insert_commit(&self, txn: CacheTxn) -> Option<u64> {
        let bytes = commit_bytes(&txn);
        self.lock().insert(Slot::Commit(txn), bytes)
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
        if matches!(
            txn.transaction().op,
            TxnOp::RevokePartition { .. } | TxnOp::ClearSite { domain: None }
        ) {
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
