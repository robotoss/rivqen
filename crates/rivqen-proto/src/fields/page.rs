// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! Shared CL-21 page field filter (DL-263). The caller checks the full
//! head before delivery. Dropping an invalid line alone can lose a policy
//! field (DL-257).

use std::collections::BTreeSet;

use rivqen_model::http::FieldLine;

/// Field name `connection`, lower case.
pub const CONNECTION: &str = "connection";

/// Field name `content-type`, lower case.
const CONTENT_TYPE: &str = "content-type";

/// The names of CL-21 that never go to the web view or the cache, in the
/// order and spelling of the legacy list (lower case). See [`page_fields`]
/// for the protocol-specific etag rule.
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

/// RFC 9110 §5.6.2 `tchar`.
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

/// RFC 9110 §5.6.2 `token` (`1*tchar`): not empty, only `tchar` bytes.
#[must_use]
pub fn is_token(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(is_tchar)
}

/// A control byte that no field value may hold (DL-226 (b)): `0x00`–`0x08`,
/// `0x0A`–`0x1F`, `0x7F`. HTAB (`0x09`) is allowed.
const fn is_forbidden_value_byte(byte: u8) -> bool {
    (byte < 0x20 && byte != b'\t') || byte == 0x7f
}

/// DL-226 (b): true when the name is an RFC 9110 token (`1*tchar`) and the
/// value has no control byte other than HTAB (SP and bytes from `0x80` are
/// allowed).
#[must_use]
pub fn is_valid_field_line(line: &FieldLine) -> bool {
    is_token(&line.name) && !line.value.bytes().any(is_forbidden_value_byte)
}

/// Apply CL-21 with the resolved legacy etag name (including the default
/// `etag`), or pass `None` for RQP. RQP ignores the legacy pointer and
/// removes both `etag` and `content-type`. Neither view excludes `Rq-*`
/// by prefix (DL-255). Return lowercase names in stable name order.
#[must_use]
pub fn page_fields(fields: &[FieldLine], legacy_etag: Option<&str>) -> Vec<FieldLine> {
    // A Connection token or legacy pointer cannot remove a security field
    // or Content-Type. RQP removes Content-Type independently (H-66).
    let mut drop = BTreeSet::new();
    let tokens = fields
        .iter()
        .filter(|line| line.is(CONNECTION))
        .flat_map(|line| line.value.split(','))
        .map(|token| token.trim_matches([' ', '\t']));
    for name in tokens.chain(legacy_etag) {
        if !name.is_empty() && !name.eq_ignore_ascii_case(CONTENT_TYPE) && !is_protected_field(name)
        {
            drop.insert(name.to_ascii_lowercase());
        }
    }
    let mut out: Vec<FieldLine> = fields
        .iter()
        .filter(|line| is_valid_field_line(line))
        .filter_map(|line| {
            let name = line.name.to_ascii_lowercase();
            let fixed = CL21_FIELDS.contains(&name.as_str())
                || (legacy_etag.is_none() && RQP_ONLY_FIELDS.contains(&name.as_str()));
            (!fixed && !drop.contains(&name)).then(|| FieldLine::new(name, line.value.clone()))
        })
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

#[cfg(test)]
mod tests {
    use super::{CL21_FIELDS, PROTECTED_FIELD_PREFIX, PROTECTED_FIELDS, is_tchar, is_token};

    #[test]
    fn proto_fields_page_cl21_fields_are_lowercase_and_unique() {
        for name in CL21_FIELDS {
            assert_eq!(name, name.to_ascii_lowercase());
            let count = CL21_FIELDS.iter().filter(|n| **n == name).count();
            assert_eq!(count, 1, "{name} repeats");
        }
    }

    #[test]
    fn proto_fields_page_protected_fields_are_lowercase_tokens_and_never_not_page_fields() {
        for name in PROTECTED_FIELDS.iter().chain([&PROTECTED_FIELD_PREFIX]) {
            assert_eq!(*name, name.to_ascii_lowercase());
            assert!(is_token(name), "{name}");
            assert!(!CL21_FIELDS.contains(name), "{name}");
        }
    }

    #[test]
    fn proto_fields_page_tchar_is_the_set_of_rfc_9110() {
        let tchars: String = (0_u8..=255)
            .filter(|b| is_tchar(*b))
            .map(char::from)
            .collect();
        assert_eq!(
            tchars,
            "!#$%&'*+-.0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ^_`abcdefghijklmnopqrstuvwxyz|~"
        );
        assert!(!is_token(""));
    }
}
