// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! The freshness inputs of a stored response, from its field lines (WP-08
//! S3 T-02; freshness section 1.1; DL-228 item 8). One rule for the legacy
//! record and the RQP record.
//!
//! The parsers of [`crate::header`] read each field. For `Expires` and
//! `Date` with several lines, every line of the name must give the same
//! valid date:
//!
//! - `Expires`: no line gives [`Expires::Absent`]; a line that is not a
//!   valid date, or two lines with different dates, give
//!   [`Expires::Invalid`] (already expired, RFC 9111 section 5.3).
//! - `Date`: no line, a line that is not a valid date, or two lines with
//!   different dates give no `Date` (RFC 9111 section 4.2.1: a response
//!   with two values is stale; DL-198 item b then gives the lifetime 0 for
//!   `Expires`).
//!
//! Work: one pass over the lines for each of the four fields; no
//! allocation. The adapter limits the response head first.

use rivqen_model::http::FieldLine;
use rivqen_model::time::UnixTime;

use crate::header::{parse_age, parse_cache_control, parse_http_date};
use crate::policy::{EntryPolicy, Expires};

/// The freshness inputs of a response with `fields`, sent at
/// `request_time` and received at `response_time` (module documentation).
///
/// The manifest members are not read here: `ttl_seconds` is `None` and
/// `offline` is `false`. The RQP record sets them from the manifest.
#[must_use]
pub fn from_response_fields(
    fields: &[FieldLine],
    request_time: UnixTime,
    response_time: UnixTime,
) -> EntryPolicy {
    EntryPolicy {
        cache_control: parse_cache_control(fields),
        expires: match date_field(fields, "expires") {
            DateField::Absent => Expires::Absent,
            DateField::Invalid => Expires::Invalid,
            DateField::At(at) => Expires::At(at),
        },
        date: match date_field(fields, "date") {
            DateField::At(at) => Some(at),
            DateField::Absent | DateField::Invalid => None,
        },
        age: parse_age(fields),
        request_time,
        response_time,
        ttl_seconds: None,
        offline: false,
    }
}

/// The date of every line of a name.
enum DateField {
    /// No line of the name.
    Absent,
    /// A line that is not a valid date, or two lines that differ.
    Invalid,
    /// Every line gives this date.
    At(UnixTime),
}

/// The date of every line of the lower-case `name` (ASCII
/// case-insensitive). It stops at the first line that is not valid or that
/// differs from the first date.
fn date_field(fields: &[FieldLine], name: &str) -> DateField {
    let mut found = DateField::Absent;
    for line in fields.iter().filter(|line| line.is(name)) {
        match (parse_http_date(&line.value), &found) {
            (Some(at), DateField::Absent) => found = DateField::At(at),
            (Some(at), DateField::At(first)) if at == *first => {}
            _ => return DateField::Invalid,
        }
    }
    found
}
