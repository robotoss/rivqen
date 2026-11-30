// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! The stream itself. Contract stub of the architect: the lane T-01 owns
//! this file and writes the calls of its brief.

use crate::types::StreamLimits;

/// One bounded document stream with one producer and one reader.
#[derive(Debug)]
pub struct DocumentStream {
    limits: StreamLimits,
}

impl DocumentStream {
    /// An open, empty stream with these limits.
    #[must_use]
    pub fn new(limits: StreamLimits) -> Self {
        Self { limits }
    }

    /// The limits of the stream.
    #[must_use]
    pub fn limits(&self) -> StreamLimits {
        self.limits
    }
}
