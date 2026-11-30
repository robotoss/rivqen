// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! The cache record functions that a session calls (CL-12, CL-25, CL-38,
//! CL-40; DL-220). The product uses [`RecordPort::RECORD`]: the public
//! functions of `crate::legacy::record`. Unit tests give fakes, so that the
//! paths with a visible entry can be tested before the record lane is
//! integrated.

use rivqen_cache::key::VaryEntry;
use rivqen_cache::txn::{CacheTransaction, StoredEntry};
use rivqen_model::http::FieldLine;
use rivqen_model::ids::{CacheKey, PartitionId};
use rivqen_url::ParsedUrl;

use crate::legacy::record::{self, LegacyRecord, NewRecord, NotVisible, RequestValues, WriteBasis};
use crate::legacy::types::VaryKey;

/// [`record::check_visible_in`].
pub(crate) type CheckVisible = fn(
    &StoredEntry,
    PartitionId,
    CacheKey,
    &RequestValues<'_>,
    &VaryKey,
) -> Result<LegacyRecord, NotVisible>;
/// [`record::vary_entries`].
pub(crate) type VaryEntries =
    fn(&[FieldLine], &RequestValues<'_>, &VaryKey) -> Option<Vec<VaryEntry>>;
/// [`record::commit_for`].
pub(crate) type Commit = fn(&WriteBasis, &ParsedUrl, &NewRecord<'_>) -> CacheTransaction;

/// The record functions of a session. The removal and the disable of a key
/// always use `record::remove` and `record::disable`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct RecordPort {
    /// The visible entry (CL-12, CL-40) of the partition and the key of
    /// the session (DL-229 (f)).
    pub(crate) check_visible: CheckVisible,
    /// The `Vary` entries of a commit (CL-12).
    pub(crate) vary_entries: VaryEntries,
    /// The commit transaction for the session URL (CL-26, CL-17 field
    /// update, DL-233 L-3).
    pub(crate) commit: Commit,
}

impl RecordPort {
    /// The functions of `crate::legacy::record`.
    pub(crate) const RECORD: Self = Self {
        check_visible: record::check_visible_in,
        vary_entries: record::vary_entries,
        commit: record::commit_for,
    };
}
