// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! The page fields of a response (legacy client CL-21) and the merge by name
//! of a `304` (CL-17).
//!
//! Owner: WP-08 S1, T-01; field line rules: F-03 (DL-226).
//!
//! # Rules
//!
//! [`page_fields`] keeps every field line of a response except:
//!
//! - `Set-Cookie`, `Set-Cookie2` (CL-11 item 3);
//! - the hop-by-hop fields `Connection`, `Keep-Alive`, `Proxy-Connection`,
//!   `TE`, `Trailer`, `Transfer-Encoding`, `Upgrade`, and every name that a
//!   `Connection` line lists (comma-separated tokens);
//! - `Cache-Control`, `Expires`; `Content-Encoding`, `Content-Length`;
//! - the legacy control fields: the etag field (the field that
//!   `sonic-etag-key` names, else `etag`), `sonic-etag-key`, `template-tag`,
//!   `template-change`, `cache-offline`;
//! - `Vary`, `CDN-Cache-Control`, `Surrogate-Control`;
//! - the action fields `Clear-Site-Data`, `Refresh`, `WWW-Authenticate`,
//!   `Authentication-Info` (DL-129);
//! - a line that is not a valid field line ([`is_valid_field_line`], DL-226
//!   (b)): its name is not an RFC 9110 token, or its value has a control
//!   byte other than HTAB.
//!
//! Names and `Connection` tokens compare ASCII case-insensitively. The kept
//! lines have their names in ASCII lowercase and are in a stable order by
//! name: the lines of one name keep their response order (the form of the
//! client model, `pageFields` and `sortedFields`). Values are not changed.
//!
//! [`merge_page_fields`] is the field update of a `304` (CL-17, RFC 9111
//! §4.3.4): each name of the page fields of the response replaces all
//! stored lines of that name. It also drops a stored line that is not a
//! valid field line (a stored record can be old or damaged).
//!
//! # Invariants (DL-226)
//!
//! - No line that leaves this module has a name that is not a token or a
//!   value with a control byte other than HTAB.
//! - `sonic-etag-key` and `Connection` never remove `Content-Type` or a
//!   protected field ([`is_protected_field`]) from the page fields: a valid
//!   line of these names is always kept. A response whose `sonic-etag-key`
//!   or `Connection` names such a field is not a legacy response
//!   (`response::is_safe_head`), so the session never uses its page fields;
//!   the rule here is the second barrier.
//!
//! # Safety
//!
//! The work is `O(n log n)` in the number of lines and linear in their
//! bytes; the output is never longer than the input. No `Debug` output holds
//! a field value.

use std::collections::BTreeSet;

use rivqen_model::http::FieldLine;

use crate::response::etag_field_name;
pub(crate) use page::is_token;
pub use page::{
    CL21_FIELDS as NOT_PAGE_FIELDS, CONNECTION, PROTECTED_FIELD_PREFIX, PROTECTED_FIELDS,
    is_protected_field, is_valid_field_line,
};
use rivqen_proto::fields::page;

/// CL-21: the page fields of a response (see the module rules). Names in
/// ASCII lowercase, stable order by name.
#[must_use]
pub fn page_fields(fields: &[FieldLine]) -> Vec<FieldLine> {
    page::page_fields(fields, Some(etag_field_name(fields)))
}

/// CL-17 (RFC 9111 §4.3.4): the page fields of a stored entry after a `304`
/// with the field lines `response`. The page fields of the response
/// ([`page_fields`]) replace every stored line of their names; the other
/// stored lines stay, except a stored line that is not a valid field line
/// ([`is_valid_field_line`], DL-226 (b)). Names in ASCII lowercase, stable
/// order by name.
///
/// The session applies the cache rules of CL-17 first (`no-store`,
/// `Vary: *`, `cache-offline`, credentials); this function is only the
/// update by name.
#[must_use]
pub fn merge_page_fields(stored: &[FieldLine], response: &[FieldLine]) -> Vec<FieldLine> {
    let update = page_fields(response);
    let names: BTreeSet<&str> = update.iter().map(|line| line.name.as_str()).collect();
    let mut out: Vec<FieldLine> = stored
        .iter()
        .filter(|line| is_valid_field_line(line))
        .filter_map(|line| {
            let name = line.name.to_ascii_lowercase();
            (!names.contains(name.as_str())).then(|| FieldLine::new(name, line.value.clone()))
        })
        .collect();
    out.extend(update.iter().cloned());
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}
