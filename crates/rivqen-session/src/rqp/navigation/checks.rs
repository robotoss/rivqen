// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! The URL and snapshot checks of one RQP navigation (negotiation section
//! 6.1, rules 1, 3, 5 and 6; section 6.3, "Final request"; H-58, H-81).

use rivqen_cache::partition::readable;
use rivqen_model::ids::PartitionId;
use rivqen_model::limits::Limit;
use rivqen_url::{ParsedUrl, Scheme};

use super::super::types::{Build, RqpConfig, StoredRqp};

/// Section 6.1, rules 1, 5 and 6 (RQP-05, DL-038, H-49, H-68): RQP fields
/// may go to `url`.
///
/// - Rule 1: the serialized origin of `url` is equal to an allowlist entry,
///   byte for byte. No wildcard, no suffix match, no normalization.
/// - Rule 5: `https`; `http` only in a debug build with `allow_http`.
/// - Rule 6: a [`ParsedUrl`] never has user information
///   (`rivqen_url::parse` rejects it), so it needs no check here.
pub(super) fn rqp_allowed(config: &RqpConfig, url: &ParsedUrl) -> bool {
    let scheme_allowed = match url.scheme() {
        Scheme::Https => true,
        Scheme::Http => config.build == Build::Debug && config.allow_http,
    };
    scheme_allowed && config.allowlist.iter().any(|entry| entry == url.origin())
}

/// Section 6.1, rule 3, and H-81 (DL-053): the request may read, offer and
/// revalidate S. A scoped S only in its own partition; S in `public` only
/// with the setting on.
pub(super) fn usable(config: &RqpConfig, request: PartitionId, snapshot: &StoredRqp) -> bool {
    readable(snapshot.partition, request, config.public_enabled)
}

/// H-58: `url` has the cache key of S. The check compares U (the WHATWG
/// serialization without the fragment) byte for byte: equal U gives an
/// equal canonical URL, so the check is never weaker than the cache key.
/// The partition is a separate check ([`usable`], check 3).
pub(super) fn same_key(url: &ParsedUrl, snapshot: &StoredRqp) -> bool {
    url.binding_url() == snapshot.url
}

/// The head gate of the response (DL-153): the top of the safe range of
/// `maxHeaderBytes` for one line and for all lines. The adapter checks the
/// head with its configured values first (`ResponseView::fields`); the
/// configuration of the navigation has no head limit, so this gate bounds
/// every field read of the core even when an adapter does not.
pub(super) fn head_limits() -> (usize, usize) {
    let to_usize = |limit: Limit| usize::try_from(limit.range().max()).unwrap_or(usize::MAX);
    (
        to_usize(Limit::MaxHeaderBytes),
        to_usize(Limit::MaxHeadersTotalBytes),
    )
}
