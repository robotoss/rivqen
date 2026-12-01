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
//! line as a pointer: it drops the `sonic-etag-key` line and `ETag`. And
//! [`PROTECTED_FIELDS`] has seven names more than the legacy list (DL-258),
//! so a `Connection` token that names one of them does not drop it here.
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

/// Field name `connection`, lower case.
const CONNECTION: &str = "connection";

/// Field name `content-type`, lower case.
const CONTENT_TYPE: &str = "content-type";

/// The names of CL-21 that never go to the web view or the cache, in the
/// order and the spelling of the legacy list (lower case). The legacy etag
/// field is `etag` here (module documentation).
pub const CL21_FIELDS: [&str; 24] = [
    "set-cookie",
    "set-cookie2",
    CONNECTION,
    "keep-alive",
    "proxy-connection",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
    "cache-control",
    "expires",
    "content-encoding",
    "content-length",
    "sonic-etag-key",
    "template-tag",
    "template-change",
    "cache-offline",
    "vary",
    "cdn-cache-control",
    "surrogate-control",
    "clear-site-data",
    "refresh",
    "www-authenticate",
    "authentication-info",
];

/// The names that never go with an RQP document besides [`CL21_FIELDS`]:
/// the etag field (`etag`) and `content-type` (H-66). Lower case.
pub const RQP_ONLY_FIELDS: [&str; 2] = ["etag", CONTENT_TYPE];

/// The protected fields of DL-226 (a) and DL-258, lower case: the security
/// fields of a page. A `Connection` line never takes them out of the page
/// fields. Every name that starts with [`PROTECTED_FIELD_PREFIX`] is
/// protected too; [`is_protected_field`] tests both.
pub const PROTECTED_FIELDS: [&str; 14] = [
    "content-security-policy",
    "content-security-policy-report-only",
    "x-frame-options",
    "x-content-type-options",
    "permissions-policy",
    "referrer-policy",
    "strict-transport-security",
    // DL-258.
    "feature-policy",
    "origin-agent-cluster",
    "document-policy",
    "document-isolation-policy",
    "integrity-policy",
    "x-xss-protection",
    "reporting-endpoints",
];

/// Every field name that starts with this text (ASCII case-insensitive) is
/// a protected field (DL-226 (a)), for example `Cross-Origin-Opener-Policy`.
/// Lower case.
pub const PROTECTED_FIELD_PREFIX: &str = "cross-origin-";

/// DL-226 (a): true when `name` is a protected field: a name of
/// [`PROTECTED_FIELDS`] or a name that starts with
/// [`PROTECTED_FIELD_PREFIX`], ASCII case-insensitive. The name is compared
/// as given (not trimmed).
#[must_use]
pub fn is_protected_field(name: &str) -> bool {
    let prefix = PROTECTED_FIELD_PREFIX.as_bytes();
    PROTECTED_FIELDS
        .iter()
        .any(|protected| name.eq_ignore_ascii_case(protected))
        || name
            .as_bytes()
            .get(..prefix.len())
            .is_some_and(|start| start.eq_ignore_ascii_case(prefix))
}

/// RFC 9110 section 5.6.2 `tchar`.
const fn is_tchar(byte: u8) -> bool {
    byte.is_ascii_alphanumeric()
        || matches!(
            byte,
            b'!' | b'#'
                | b'$'
                | b'%'
                | b'&'
                | b'\''
                | b'*'
                | b'+'
                | b'-'
                | b'.'
                | b'^'
                | b'_'
                | b'`'
                | b'|'
                | b'~'
        )
}

/// A control byte that no field value may hold (DL-226 (b)): `0x00` to
/// `0x08`, `0x0A` to `0x1F`, `0x7F`. HTAB (`0x09`) is allowed.
const fn is_forbidden_value_byte(byte: u8) -> bool {
    (byte < 0x20 && byte != b'\t') || byte == 0x7f
}

/// DL-226 (b): true when the name is an RFC 9110 token (`1*tchar`) and the
/// value has no control byte other than HTAB (SP and the bytes from `0x80`
/// are allowed).
#[must_use]
pub fn is_valid_field_line(line: &FieldLine) -> bool {
    !line.name.is_empty()
        && line.name.bytes().all(is_tchar)
        && !line.value.bytes().any(is_forbidden_value_byte)
}

/// True for a lower-case name that never goes with an RQP document.
fn is_fixed_drop(name: &str) -> bool {
    CL21_FIELDS.contains(&name) || RQP_ONLY_FIELDS.contains(&name)
}

/// The lower-case names that the `Connection` lines of `fields` list,
/// without the protected fields. (`Content-Type` is a fixed drop, so the
/// legacy exception for it has no effect here.)
fn connection_drops(fields: &[FieldLine]) -> BTreeSet<String> {
    fields
        .iter()
        .filter(|line| line.is(CONNECTION))
        .flat_map(|line| line.value.split(','))
        .map(|token| token.trim_matches([' ', '\t']))
        .filter(|token| !token.is_empty() && !is_protected_field(token))
        .map(str::to_ascii_lowercase)
        .collect()
}

/// H-169: the page fields of an RQP response or of a stored entry (module
/// rules). Names in ASCII lowercase, stable order by name.
#[must_use]
pub fn page_fields(fields: &[FieldLine]) -> Vec<FieldLine> {
    let drop = connection_drops(fields);
    let mut out: Vec<FieldLine> = fields
        .iter()
        .filter(|line| is_valid_field_line(line))
        .filter_map(|line| {
            let name = line.name.to_ascii_lowercase();
            (!is_fixed_drop(&name) && !drop.contains(&name))
                .then(|| FieldLine::new(name, line.value.clone()))
        })
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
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
