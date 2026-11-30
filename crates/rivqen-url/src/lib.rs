// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! Rivqen URL parser (WP-08 S1 contract; H-156, DL-218).
//!
//! The only crate with the dependency `url`. It reads one absolute `http`
//! or `https` URL from untrusted text and gives:
//!
//! - the URL U of the delta binding: the WHATWG serialization without the
//!   fragment (manifest and patch section 2.2, DL-060);
//! - the serialized origin and the path, for the manifest check (manifest
//!   and patch section 1.6);
//! - the canonical URL of the cache key (cache identity section 2, steps 1
//!   to 6);
//! - the host, for the site of a cache entry (cache identity rule 5,
//!   DL-233 L-3; WP-08 S4).
//!
//! A host that is not ASCII, a host with a punycode label (a label that
//! starts with `xn--`, ASCII case-insensitive, also after the
//! percent-decoding; DL-225), a URL with user information (H-68), another
//! scheme and a text over [`MAX_URL_BYTES`] are errors: the caller opens no
//! session and the web view loads normally; the session gives the catalog code
//! (S2). No function panics, also with debug assertions. `Debug` and
//! the error texts never hold URL bytes.
//!
//! The public items are the contract of the lanes T-04 and T-06: T-04 writes
//! the bodies and the private items.

#![forbid(unsafe_code)]

use core::fmt;

// The direct pin of H-156 (see Cargo.toml): `url` reads it through `idna`.
// This crate names no item of it.
use idna_adapter as _;

mod canon;
mod scan;

/// The longest input that [`parse`] reads, in bytes. A longer text is
/// [`UrlError::TooLong`].
pub const MAX_URL_BYTES: usize = 8192;

/// Why a text is not a URL that Rivqen handles. No variant holds input bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum UrlError {
    /// The text is over [`MAX_URL_BYTES`].
    TooLong,
    /// The WHATWG parser rejects the text, or the URL is not absolute.
    Syntax,
    /// The scheme is not `http` or `https`.
    Scheme,
    /// The URL has a user name or a password (H-68).
    UserInfo,
    /// The host is absent, it is not ASCII (H-156), or it has a punycode
    /// label: a label that starts with `xn--`, ASCII case-insensitive, also
    /// in a percent-encoded form (DL-225). Without Unicode data the parser
    /// cannot check such a label, so it rejects all of them.
    Host,
}

impl fmt::Display for UrlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::TooLong => "the URL is over the size limit",
            Self::Syntax => "the text is not an absolute URL",
            Self::Scheme => "the scheme is not http or https",
            Self::UserInfo => "the URL has user information",
            Self::Host => "the host is absent, not ASCII or punycode",
        })
    }
}

impl core::error::Error for UrlError {}

/// The scheme of a parsed URL.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scheme {
    /// `http`.
    Http,
    /// `https`.
    Https,
}

/// A parsed absolute `http` or `https` URL without user information.
#[derive(Clone, PartialEq, Eq)]
pub struct ParsedUrl {
    scheme: Scheme,
    /// The WHATWG serialization without the fragment.
    binding: String,
    /// The serialized origin (`scheme://host[:port]`, no default port).
    origin: String,
    /// Byte offset of the path in `binding`.
    path_start: usize,
    /// Byte offset of the `?` in `binding`, or its length.
    path_end: usize,
    /// Byte range of the host in `origin`.
    host_start: usize,
    host_end: usize,
}

impl fmt::Debug for ParsedUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ParsedUrl")
            .field("scheme", &self.scheme)
            .field("len", &self.binding.len())
            .finish_non_exhaustive()
    }
}

impl ParsedUrl {
    /// The scheme.
    #[must_use]
    pub const fn scheme(&self) -> Scheme {
        self.scheme
    }

    /// The URL U of the delta binding: the WHATWG serialization without the
    /// fragment (manifest and patch section 2.2).
    #[must_use]
    pub fn binding_url(&self) -> &str {
        &self.binding
    }

    /// The serialized origin (manifest and patch section 1.6).
    #[must_use]
    pub fn origin(&self) -> &str {
        &self.origin
    }

    /// The host of the serialized origin, without the scheme and the port:
    /// a domain in ASCII lower case, a dotted-decimal IPv4 address, or an
    /// IPv6 address in brackets in the one WHATWG form (`[2001:db8::1]`).
    /// A host with unusual ASCII characters stays as the WHATWG parser
    /// writes it (DL-226 I-3).
    #[must_use]
    pub fn host(&self) -> &str {
        self.origin
            .get(self.host_start..self.host_end)
            .unwrap_or_default()
    }

    /// The path, without the query (manifest and patch section 1.6).
    #[must_use]
    pub fn path(&self) -> &str {
        self.binding
            .get(self.path_start..self.path_end)
            .unwrap_or("/")
    }

    /// The canonical URL of the cache key (cache identity section 2, steps 1
    /// to 6): U with the percent-encoding normalization of step 4 and
    /// without the query parameters whose name is in `ignored_query_params`
    /// (step 6). The order of the other parameters does not change (step 5).
    #[must_use]
    pub fn cache_url(&self, ignored_query_params: &[&str]) -> String {
        canon::cache_url(
            &self.binding,
            self.path_start,
            self.path_end,
            ignored_query_params,
        )
    }
}

/// Parse one absolute URL.
///
/// # Errors
///
/// A [`UrlError`] for every text that is not an absolute `http` or `https`
/// URL with an ASCII host without a punycode label and without user
/// information.
pub fn parse(input: &str) -> Result<ParsedUrl, UrlError> {
    if input.len() > MAX_URL_BYTES {
        return Err(UrlError::TooLong);
    }
    // No host byte over 0x7F, no host label `xn--` and no user information
    // reach the parser (see the module `scan`).
    let scheme = scan::check(input)?;
    let mut url = url::Url::parse(input).map_err(|error| match error {
        url::ParseError::EmptyHost => UrlError::Host,
        _ => UrlError::Syntax,
    })?;
    // Fail closed when the parser and the scan disagree. With the scan above
    // these checks do not fail; they keep the result safe if a later `url`
    // reads the text in another way.
    let scheme_name = match scheme {
        Scheme::Http => "http",
        Scheme::Https => "https",
    };
    if url.scheme() != scheme_name {
        return Err(UrlError::Scheme);
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(UrlError::UserInfo);
    }
    if !host_is_accepted(&url) {
        return Err(UrlError::Host);
    }
    let host_len = url.host_str().map_or(0, str::len);

    url.set_fragment(None);
    let path_len = url.path().len();
    let query_len = url
        .query()
        .map_or(Some(0), |query| query.len().checked_add(1));
    let binding = String::from(url);
    if !binding.is_ascii() {
        return Err(UrlError::Syntax);
    }
    // U is `origin path [? query]`: with no user information, the text
    // before the path is the serialized origin.
    let tail_len = query_len
        .and_then(|query_len| query_len.checked_add(path_len))
        .ok_or(UrlError::Syntax)?;
    let path_start = binding
        .len()
        .checked_sub(tail_len)
        .ok_or(UrlError::Syntax)?;
    let path_end = path_start.checked_add(path_len).ok_or(UrlError::Syntax)?;
    let origin = binding
        .get(..path_start)
        .ok_or(UrlError::Syntax)?
        .to_owned();
    let (host_start, host_end) = host_range(&origin, scheme_name, host_len)?;
    Ok(ParsedUrl {
        scheme,
        binding,
        origin,
        path_start,
        path_end,
        host_start,
        host_end,
    })
}

/// The byte range of the host in a serialized origin
/// `scheme://host[:port]` whose host is `host_len` bytes long. Fail closed
/// (`Syntax`) when the origin does not have that form, or when the host is
/// empty or has an ASCII upper-case letter: the WHATWG serializer writes
/// neither, so these checks do not fail with the `url` of this build.
fn host_range(origin: &str, scheme: &str, host_len: usize) -> Result<(usize, usize), UrlError> {
    let start = scheme.len().checked_add(3).ok_or(UrlError::Syntax)?;
    let end = start.checked_add(host_len).ok_or(UrlError::Syntax)?;
    let prefix_ok = origin
        .strip_prefix(scheme)
        .is_some_and(|rest| rest.starts_with("://"));
    let host = origin.get(start..end).ok_or(UrlError::Syntax)?;
    let rest = origin.get(end..).ok_or(UrlError::Syntax)?;
    let port_ok = rest.is_empty()
        || rest
            .strip_prefix(':')
            .is_some_and(|port| !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()));
    if !prefix_ok || host.is_empty() || !port_ok || host.bytes().any(|b| b.is_ascii_uppercase()) {
        return Err(UrlError::Syntax);
    }
    Ok((start, end))
}

/// The host check after the parse: a host is present, and no label of it
/// starts with `xn--` (DL-225; the scan already rejects such a host, so this
/// is defense in depth).
fn host_is_accepted(url: &url::Url) -> bool {
    url.host_str()
        .is_some_and(|host| !host.is_empty() && !scan::has_punycode_label(host.as_bytes()))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::{UrlError, host_is_accepted, host_range};

    #[test]
    fn host_range_fails_closed_for_an_origin_of_another_form() {
        assert_eq!(host_range("https://a.example", "https", 9), Ok((8, 17)));
        assert_eq!(host_range("https://[::1]:80", "https", 5), Ok((8, 13)));
        for (origin, len) in [
            ("https://a.example", 8),    // the rest is not a port
            ("https://a.example", 10),   // over the end
            ("https://A.example", 9),    // upper case
            ("https://", 0),             // no host
            ("http://a.example", 9),     // another scheme
            ("https:/a.example", 9),     // no `://`
            ("https://a.example:", 9),   // an empty port
            ("https://a.example:8x", 9), // a port that is not digits
        ] {
            assert_eq!(
                host_range(origin, "https", len),
                Err(UrlError::Syntax),
                "{origin}"
            );
        }
    }

    #[test]
    fn host_check_after_parse() {
        // `url` alone accepts these hosts; the check after the parse rejects
        // them. (A valid punycode label does not reach a debug assertion.)
        for text in [
            "https://xn--bcher-kva.example/",
            "https://a.XN--BCHER-KVA.example/",
            "https://a.xn--bcher-kva/",
        ] {
            let url = url::Url::parse(text).unwrap();
            assert!(!host_is_accepted(&url), "{text}");
        }
        for text in [
            "https://a.example/",
            "https://ab--c.example/",
            "https://[::1]/",
            "https://127.1/",
        ] {
            let url = url::Url::parse(text).unwrap();
            assert!(host_is_accepted(&url), "{text}");
        }
        // No host (a URL that `parse` never gives to this check).
        assert!(!host_is_accepted(&url::Url::parse("data:x").unwrap()));
        assert!(!host_is_accepted(&url::Url::parse("foo://").unwrap()));
    }
}
