// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! The log queue of the engine (ADR-019 §6, ERR-09): at most
//! [`MAX_RECORDS`] records and a counter of the dropped ones. The SDK pulls
//! the records with `take_log`; no callback.

use std::collections::VecDeque;

use super::types::{FfiErrorCode, FfiLogBatch, FfiLogKind, FfiLogRecord, FfiSession};

/// The most records that the queue keeps.
pub const MAX_RECORDS: usize = 64;

/// The origin of `url` (the strict parser of `rivqen-url`), or `None` when
/// it does not parse. A log record never holds a path, a query or a
/// fragment (INV-18, DL-152 S-4).
pub(super) fn origin(url: &str) -> Option<String> {
    rivqen_url::parse(url).ok().map(|u| u.origin().to_owned())
}

/// The bounded queue.
#[derive(Debug, Default)]
pub(super) struct Log {
    records: VecDeque<FfiLogRecord>,
    dropped: u64,
}

impl Log {
    /// Adds a record; a full queue drops the new record and counts it.
    pub(super) fn push(
        &mut self,
        kind: FfiLogKind,
        code: Option<FfiErrorCode>,
        op: &str,
        session: FfiSession,
        request: Option<u64>,
        url: Option<&str>,
    ) {
        if self.records.len() >= MAX_RECORDS {
            self.dropped = self.dropped.saturating_add(1);
            return;
        }
        self.records.push_back(FfiLogRecord {
            kind,
            code,
            op: op.to_owned(),
            session,
            request,
            origin: url.and_then(origin),
        });
    }

    /// Takes at most `max` records, oldest first, and the dropped count
    /// (then 0).
    pub(super) fn take(&mut self, max: u32) -> FfiLogBatch {
        let n = usize::try_from(max)
            .unwrap_or(usize::MAX)
            .min(self.records.len());
        let records = self.records.drain(..n).collect();
        FfiLogBatch {
            records,
            dropped: std::mem::take(&mut self.dropped),
        }
    }
}
