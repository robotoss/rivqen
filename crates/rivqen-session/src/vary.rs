// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! The `Vary` entries of a cache record with keyed digests (H-160, CL-12,
//! DL-127, H-147, DL-206, DL-231 (f)): one rule for the legacy record and
//! the RQP record.
//!
//! H-160: a URL has one entry in a partition. Its key has no `Vary` entry;
//! the entry stores the `Vary` names of its response with the keyed digests
//! of the request values, and it is visible only to a request with the same
//! values. Each record gives the names that never count
//! ([`IgnoredName`]): the request fields that the protocol itself sets.
//!
//! # The value of a `Vary` name
//!
//! The request value of a name is made from the field lines of that name
//! (ASCII case-insensitive): first the lines of
//! [`RequestValues::session_fields`] in their order, then the lines of
//! [`RequestValues::platform_fields`] in their order. Several lines are
//! joined into one value with `", "` (RFC 9110 section 5.3). A name that no
//! line has is absent: its entry has no digest. A line with an empty value
//! is present: an empty value has a digest.
//!
//! # The keyed digest
//!
//! The digest of a present value is HMAC-SHA256 with the 32 bytes of the
//! [`VaryKey`] over this input:
//!
//! ```text
//! len(tag) ‖ tag ‖ len(name) ‖ name ‖ value
//! ```
//!
//! `tag` is the ASCII text `rivqen-vary-v1` (a domain tag: the digest of a
//! value never equals an HMAC of another use of the same key), `name` is the
//! lower-case name, `value` is the exact bytes of the joined value and `len`
//! is a length as 8 bytes big-endian. The name has a length and the value is
//! the last part, so two different `(name, value)` pairs never give one
//! input. An absent value has no digest, so it never equals a present value,
//! also not an empty one. The input has no protocol: the key of the entry
//! already separates the legacy entry and the RQP entry of a URL.
//!
//! # Resource limits
//!
//! The work is linear in the size of the request fields and of the stored
//! `Vary` entries, plus one sort of the request fields: the request fields
//! are sorted by name once, and each `Vary` name finds its lines with a
//! binary search. The only allocation of the digests is that index (one
//! reference for each request field line). The adapter limits the size of
//! the request and response heads; the store limits the size of an entry.
//!
//! `Debug` of the types of this module writes no field value, digest or key
//! byte: only counts.

use core::cmp::Ordering;
use core::fmt;

use hmac::digest::Key;
use hmac::{Hmac, KeyInit, Mac};
use rivqen_cache::header::{Vary, parse_vary};
use rivqen_cache::key::{VaryDigest, VaryEntry};
use rivqen_model::http::FieldLine;
use rivqen_model::safe::Secret;
use sha2::Sha256;

/// The key of the keyed digests of the `Vary` values of the RQP record
/// (identity section 1, DL-127, H-147): HMAC-SHA256 with a key of the key
/// port of the adapter. `Debug` writes no byte of it.
///
/// The legacy record has a type of the same form
/// (`legacy::types::VaryKey`); both give the same digests for the same key
/// bytes.
#[derive(Clone)]
pub struct VaryKey(pub Secret<[u8; 32]>);

impl fmt::Debug for VaryKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("VaryKey(..)")
    }
}

/// The request values that the `Vary` names of a response read: the fields
/// of the request of the session and the fields that the platform adds.
///
/// - Legacy (CL-12): the legacy request fields of the session (CL-09), the
///   `cookie` field included.
/// - RQP: the request fields of the navigation that the app or the adapter
///   sets, the `cookie` field included. The fields of the RQP request plan
///   do not count (their names never count for RQP).
#[derive(Clone, Copy)]
pub struct RequestValues<'a> {
    /// The request fields of the session, the `cookie` field included.
    pub session_fields: &'a [FieldLine],
    /// The fields that the platform adds.
    pub platform_fields: &'a [FieldLine],
}

impl fmt::Debug for RequestValues<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RequestValues")
            .field("session_fields", &self.session_fields.len())
            .field("platform_fields", &self.platform_fields.len())
            .finish()
    }
}

/// The rule of a record for the lower-case `Vary` names that never count:
/// true for a name that the record leaves out.
pub(crate) type IgnoredName = fn(&str) -> bool;

/// The `Vary` entries of a record for a response with `response_fields`:
/// the names of every `Vary` line except the names that `ignored` gives, in
/// lower case and sorted, each with the keyed digest of the request value,
/// or no value for an absent field. `None` for `Vary: *` (no record).
///
/// A `Vary` member that is not a field name counts as `*` ([`parse_vary`]):
/// the response is not stored.
pub(crate) fn vary_entries(
    response_fields: &[FieldLine],
    values: &RequestValues<'_>,
    key: &Secret<[u8; 32]>,
    ignored: IgnoredName,
) -> Option<Vec<VaryEntry>> {
    let names = match parse_vary(response_fields) {
        Vary::Any => return None,
        Vary::None => return Some(Vec::new()),
        Vary::Names(names) => names,
    };
    let index = RequestIndex::new(values);
    Some(
        names
            .into_iter()
            .filter(|name| !ignored(name))
            .map(|name| {
                let value = index.digest(&name, key);
                VaryEntry { name, value }
            })
            .collect(),
    )
}

/// True when `vary` has the form of a result of [`vary_entries`] with
/// `ignored`: each name a lower-case token that `ignored` does not give, the
/// names in strictly increasing byte order.
pub(crate) fn stored_form(vary: &[VaryEntry], ignored: IgnoredName) -> bool {
    let names_ok = vary.iter().all(|entry| {
        !entry.name.is_empty() && entry.name.bytes().all(is_lower_tchar) && !ignored(&entry.name)
    });
    names_ok
        && vary
            .windows(2)
            .all(|pair| matches!(pair, [a, b] if a.name.as_bytes() < b.name.as_bytes()))
}

/// True when each stored entry equals the entry of its name for `values`:
/// the same presence and the same digest (compared in constant time).
pub(crate) fn same_values(
    vary: &[VaryEntry],
    values: &RequestValues<'_>,
    key: &Secret<[u8; 32]>,
) -> bool {
    if vary.is_empty() {
        return true;
    }
    let index = RequestIndex::new(values);
    vary.iter().all(|stored| {
        same_value(
            stored.value.as_ref(),
            index.digest(&stored.name, key).as_ref(),
        )
    })
}

/// The domain tag of the HMAC input of a `Vary` digest (module
/// documentation).
const DIGEST_TAG: &[u8] = b"rivqen-vary-v1";

/// The separator of two lines of one name in one value (RFC 9110 section
/// 5.3).
const LINE_SEPARATOR: &[u8] = b", ";

/// HMAC-SHA256.
type HmacSha256 = Hmac<Sha256>;

/// A `tchar` of RFC 9110 section 5.6.2 that is not an upper-case letter.
const fn is_lower_tchar(b: u8) -> bool {
    matches!(
        b,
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
            | b'0'..=b'9'
            | b'a'..=b'z'
    )
}

/// True when the two optional digests are equal: both absent, or both
/// present with the same bytes. The bytes are compared in constant time.
fn same_value(stored: Option<&VaryDigest>, request: Option<&VaryDigest>) -> bool {
    match (stored, request) {
        (None, None) => true,
        (Some(a), Some(b)) => {
            let diff = a
                .as_bytes()
                .iter()
                .zip(b.as_bytes())
                .fold(0_u8, |acc, (x, y)| acc | (x ^ y));
            diff == 0
        }
        _ => false,
    }
}

/// The order of two field names after ASCII lower case.
fn cmp_lower(a: &str, b: &str) -> Ordering {
    a.bytes()
        .map(|byte| byte.to_ascii_lowercase())
        .cmp(b.bytes().map(|byte| byte.to_ascii_lowercase()))
}

/// The request field lines, session fields first, sorted by the lower-case
/// name; lines of one name keep their order (a stable sort).
struct RequestIndex<'a> {
    lines: Vec<&'a FieldLine>,
}

impl<'a> RequestIndex<'a> {
    fn new(values: &RequestValues<'a>) -> Self {
        let mut lines: Vec<&'a FieldLine> = values
            .session_fields
            .iter()
            .chain(values.platform_fields)
            .collect();
        lines.sort_by(|a, b| cmp_lower(&a.name, &b.name));
        Self { lines }
    }

    /// The lines of the lower-case `name`, in request order.
    fn lines_of(&self, name: &str) -> &[&'a FieldLine] {
        let start = self
            .lines
            .partition_point(|line| cmp_lower(&line.name, name) == Ordering::Less);
        let rest = self.lines.get(start..).unwrap_or_default();
        let len = rest.partition_point(|line| cmp_lower(&line.name, name) == Ordering::Equal);
        rest.get(..len).unwrap_or_default()
    }

    /// The keyed digest of the value of the lower-case `name`, or `None`
    /// when the request has no line of that name.
    fn digest(&self, name: &str, key: &Secret<[u8; 32]>) -> Option<VaryDigest> {
        let lines = self.lines_of(name);
        if lines.is_empty() {
            return None;
        }
        let mut mac = new_mac(key);
        mac.update(&len_prefix(DIGEST_TAG.len()));
        mac.update(DIGEST_TAG);
        mac.update(&len_prefix(name.len()));
        mac.update(name.as_bytes());
        for (n, line) in lines.iter().enumerate() {
            if n > 0 {
                mac.update(LINE_SEPARATOR);
            }
            mac.update(line.value.as_bytes());
        }
        let bytes: [u8; 32] = mac.finalize().into_bytes().into();
        Some(VaryDigest::from_bytes(bytes))
    }
}

/// HMAC-SHA256 with the 32 bytes of `key`. HMAC pads a key shorter than
/// the block of SHA-256 (64 bytes) with zeros (RFC 2104 section 2), so the
/// padded block gives the HMAC of the 32-byte key, with no error path.
fn new_mac(key: &Secret<[u8; 32]>) -> HmacSha256 {
    let mut block = Key::<HmacSha256>::default();
    for (slot, byte) in block.iter_mut().zip(key.expose()) {
        *slot = *byte;
    }
    <HmacSha256 as KeyInit>::new(&block)
}

/// `n` as 8 bytes big-endian. Every Rust target has a `usize` of at most 64
/// bits, so the fallback is never used.
fn len_prefix(n: usize) -> [u8; 8] {
    u64::try_from(n).unwrap_or(u64::MAX).to_be_bytes()
}
