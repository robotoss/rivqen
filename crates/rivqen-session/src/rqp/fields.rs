// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! The page fields of an RQP document (WP-09 S1, H-169): the response
//! fields that the web view gets with a shown document (F, P or S) and
//! that the cache entry stores.
//!
//! # Rules
//!
//! [`page_fields`] is the filter of legacy client CL-21 without
//! `Content-Type`. It keeps every field line of a response except:
//!
//! - `Set-Cookie`, `Set-Cookie2` (the cookie store has them, H-63);
//! - the hop-by-hop fields `Connection`, `Keep-Alive`, `Proxy-Connection`,
//!   `TE`, `Trailer`, `Transfer-Encoding`, `Upgrade`, and every name that a
//!   `Connection` line lists (comma-separated tokens), except a protected
//!   field ([`is_protected_field`]): one line never takes a security field
//!   out of the page fields (DL-226 (a));
//! - the cache fields `Cache-Control`, `Expires`, `ETag`, `Vary`,
//!   `CDN-Cache-Control`, `Surrogate-Control`; `Content-Encoding`,
//!   `Content-Length` (the body is decoded and its length can change);
//! - the legacy control fields of CL-21 (`sonic-etag-key`, `template-tag`,
//!   `template-change`, `cache-offline`): an RQP response has no use for
//!   them, and the filter is the one of CL-21;
//! - the action fields `Clear-Site-Data`, `Refresh`, `WWW-Authenticate`,
//!   `Authentication-Info` (DL-129);
//! - `Content-Type`: the adapter gives every shown document as `text/html`
//!   with the encoding `utf-8` (H-66), so the line of the response never
//!   goes with it;
//! - a line that is not a valid field line ([`is_valid_field_line`], DL-226
//!   (b)): its name is not an RFC 9110 token, or its value has a control
//!   byte other than HTAB. (The record does not show or store a field set
//!   that has such a line at all, DL-257: `record::entry_fields`.)
//!
//! The differences to the legacy filter: CL-21 drops the field that
//! `sonic-etag-key` names (the legacy etag field). RQP does not read that
//! line as a pointer: it drops the `sonic-etag-key` line and `ETag`. The
//! protected names are the same in both filters (DL-258, DL-260).
//!
//! Names and `Connection` tokens compare ASCII case-insensitively. The kept
//! lines have their names in ASCII lowercase and are in a stable order by
//! name: the lines of one name keep their response order. Values are not
//! changed.
//!
//! [`merge_page_fields`] is the field update of a `304` and of a delta
//! (DL-256) (as legacy CL-17, RFC 9111 section 4.3.4): each name of the page fields of the `304`
//! replaces all stored lines of that name; the other stored lines stay. The
//! stored lines pass [`page_fields`] again (a stored record can be old or
//! damaged).
//!
//! # Bounds
//!
//! The work is `O(n log n)` in the number of lines and linear in their
//! bytes; the output of [`page_fields`] is never longer than its input, and
//! the output of [`merge_page_fields`] is never longer than its two inputs
//! together. [`within_head_limits`] is the bound of a shown or stored field
//! set: the head gate of `decide` ([`head_limits`]). No `Debug` output and
//! no error of this module holds a field value.

use std::collections::BTreeSet;

use rivqen_model::http::FieldLine;
use rivqen_model::limits::Limit;
use rivqen_proto::fields::ResponseHead;

pub use page::{
    CL21_FIELDS, PROTECTED_FIELD_PREFIX, PROTECTED_FIELDS, RQP_ONLY_FIELDS, is_protected_field,
    is_valid_field_line,
};
use rivqen_proto::fields::page;

/// H-169: the page fields of an RQP response or of a stored entry (module
/// rules). Names in ASCII lowercase, stable order by name.
#[must_use]
pub fn page_fields(fields: &[FieldLine]) -> Vec<FieldLine> {
    page::page_fields(fields, None)
}

/// H-169 (as legacy CL-17; RFC 9111 section 4.3.4): the page fields of a
/// stored entry after a `304` or a delta (DL-256) with the field lines
/// `response`. The page fields of the response ([`page_fields`]) replace
/// every stored line of their names; the other stored lines stay after [`page_fields`]. Names in ASCII
/// lowercase, stable order by name.
#[must_use]
pub fn merge_page_fields(stored: &[FieldLine], response: &[FieldLine]) -> Vec<FieldLine> {
    let update = page_fields(response);
    let names: BTreeSet<&str> = update.iter().map(|line| line.name.as_str()).collect();
    let mut out: Vec<FieldLine> = page_fields(stored)
        .into_iter()
        .filter(|line| !names.contains(line.name.as_str()))
        .collect();
    out.extend(update.iter().cloned());
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// The head gate of an RQP response (DL-153): the top of the safe range of
/// `maxHeaderBytes` for one line (`Limit::MaxHeaderBytes`, 64 KiB) and for
/// all lines (`Limit::MaxHeadersTotalBytes`, 256 KiB). A line counts its
/// name and its value.
#[must_use]
pub fn head_limits() -> (usize, usize) {
    let to_usize = |limit: Limit| usize::try_from(limit.range().max()).unwrap_or(usize::MAX);
    (
        to_usize(Limit::MaxHeaderBytes),
        to_usize(Limit::MaxHeadersTotalBytes),
    )
}

/// True when `fields` passes the head gate ([`head_limits`]). The page
/// fields of F always pass it (they are a part of a head that passed it);
/// the merge of a `304` or of a delta (DL-256) can be larger than each of
/// its inputs.
#[must_use]
pub fn within_head_limits(fields: &[FieldLine]) -> bool {
    let (max_line, max_total) = head_limits();
    ResponseHead::check(fields, max_line, max_total).is_ok()
}
