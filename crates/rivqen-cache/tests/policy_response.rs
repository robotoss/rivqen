// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! The freshness inputs of a stored response from its field lines
//! (`policy::from_response_fields`; WP-08 S3 T-02; DL-228 item 8): the
//! `Cache-Control`, `Expires`, `Date` and `Age` fields, several lines of one
//! name, and the times.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects
)]

use proptest::prelude::*;
use rivqen_cache::header::{CacheControl, parse_age, parse_cache_control, parse_http_date};
use rivqen_cache::policy::{Expires, from_response_fields};
use rivqen_model::http::FieldLine;
use rivqen_model::time::UnixTime;

const SENT: UnixTime = UnixTime(1_800_000_000);
const RECEIVED: UnixTime = UnixTime(1_800_000_003);
const A: &str = "Sun, 06 Nov 1994 08:49:37 GMT";
const B: &str = "Sun, 06 Nov 1994 08:50:37 GMT";

fn line(name: &str, value: &str) -> FieldLine {
    FieldLine::new(name, value)
}

fn date(text: &str) -> UnixTime {
    parse_http_date(text).unwrap()
}

fn policy(fields: &[FieldLine]) -> rivqen_cache::policy::EntryPolicy {
    from_response_fields(fields, SENT, RECEIVED)
}

#[test]
fn policy_response_without_fields_has_no_freshness_information() {
    let p = policy(&[]);
    assert_eq!(p.cache_control, CacheControl::default());
    assert_eq!(p.expires, Expires::Absent);
    assert_eq!(p.date, None);
    assert_eq!(p.age, None);
}

#[test]
fn policy_response_keeps_the_times_and_has_no_manifest_members() {
    let p = from_response_fields(&[line("cache-control", "max-age=60")], SENT, RECEIVED);
    assert_eq!(p.request_time, SENT);
    assert_eq!(p.response_time, RECEIVED);
    assert_eq!(p.ttl_seconds, None);
    assert!(!p.offline);
    // The times are taken as given, also in the wrong order.
    let q = from_response_fields(&[], RECEIVED, SENT);
    assert_eq!((q.request_time, q.response_time), (RECEIVED, SENT));
}

#[test]
fn policy_response_cache_control_reads_every_line() {
    let fields = [
        line("Cache-Control", "private, max-age=60"),
        line("x-other", "no-store"),
        line("cache-control", "stale-while-revalidate=30"),
        line("CACHE-CONTROL", "stale-if-error=90"),
    ];
    let p = policy(&fields);
    assert_eq!(p.cache_control, parse_cache_control(&fields));
    assert!(p.cache_control.private);
    assert!(!p.cache_control.no_store);
    assert_eq!(p.cache_control.max_age, Some(60));
    assert_eq!(p.cache_control.stale_while_revalidate, Some(30));
    assert_eq!(p.cache_control.stale_if_error, Some(90));
}

#[test]
fn policy_response_age_is_the_first_valid_member() {
    let fields = [line("Age", "x, 5"), line("age", "7")];
    let p = policy(&fields);
    assert_eq!(p.age, Some(5));
    assert_eq!(p.age, parse_age(&fields));
    assert_eq!(policy(&[line("age", "soon")]).age, None);
}

#[test]
fn policy_response_one_expires_and_one_date() {
    let p = policy(&[line("Date", A), line("Expires", B)]);
    assert_eq!(p.date, Some(date(A)));
    assert_eq!(p.expires, Expires::At(date(B)));
    assert_eq!(date(B), date(A).plus(60));
}

#[test]
fn policy_response_expires_lines_must_give_one_valid_date() {
    // The same date on two lines, in any case of the name.
    assert_eq!(
        policy(&[line("expires", A), line("EXPIRES", A)]).expires,
        Expires::At(date(A))
    );
    // Two dates.
    assert_eq!(
        policy(&[line("expires", A), line("expires", B)]).expires,
        Expires::Invalid
    );
    // A value that is not a date: already expired (RFC 9111 section 5.3).
    assert_eq!(policy(&[line("expires", "0")]).expires, Expires::Invalid);
    // A value that is not a date before or after a valid one.
    assert_eq!(
        policy(&[line("expires", "0"), line("expires", A)]).expires,
        Expires::Invalid
    );
    assert_eq!(
        policy(&[line("expires", A), line("expires", "0")]).expires,
        Expires::Invalid
    );
    // An empty value is a line that is not a date.
    assert_eq!(policy(&[line("expires", "")]).expires, Expires::Invalid);
}

#[test]
fn policy_response_date_lines_must_give_one_valid_date() {
    assert_eq!(
        policy(&[line("date", A), line("DATE", A)]).date,
        Some(date(A))
    );
    assert_eq!(policy(&[line("date", A), line("date", B)]).date, None);
    assert_eq!(policy(&[line("date", "yesterday")]).date, None);
    assert_eq!(policy(&[line("date", "x"), line("date", A)]).date, None);
    assert_eq!(policy(&[line("date", A), line("date", "x")]).date, None);
}

#[test]
fn policy_response_expires_and_date_do_not_mix() {
    // A Date line never counts as Expires, and an Expires line never as Date.
    let p = policy(&[line("date", A), line("expires", B), line("date", A)]);
    assert_eq!(p.date, Some(date(A)));
    assert_eq!(p.expires, Expires::At(date(B)));
    let q = policy(&[line("expires", A)]);
    assert_eq!(q.date, None);
    let r = policy(&[line("date", A)]);
    assert_eq!(r.expires, Expires::Absent);
}

fn config() -> ProptestConfig {
    ProptestConfig {
        cases: 512,
        failure_persistence: None,
        ..ProptestConfig::default()
    }
}

/// Field lines from a small set of names and values, with dates.
fn fields() -> impl Strategy<Value = Vec<FieldLine>> {
    let name = prop_oneof![
        Just("date"),
        Just("Date"),
        Just("expires"),
        Just("EXPIRES"),
        Just("age"),
        Just("cache-control"),
        Just("x-other"),
    ];
    let value = prop_oneof![
        Just(A.to_owned()),
        Just(B.to_owned()),
        Just("0".to_owned()),
        Just("max-age=60".to_owned()),
        Just(String::new()),
        any::<String>(),
    ];
    proptest::collection::vec((name, value), 0..8).prop_map(|lines| {
        lines
            .into_iter()
            .map(|(name, value)| FieldLine::new(name, value))
            .collect()
    })
}

/// The dates of every line of `name`, in order (`None` for a line that is
/// not a date).
fn dates(fields: &[FieldLine], name: &str) -> Vec<Option<UnixTime>> {
    fields
        .iter()
        .filter(|line| line.is(name))
        .map(|line| parse_http_date(&line.value))
        .collect()
}

proptest! {
    #![proptest_config(config())]

    /// The rule of the module: one date when every line gives that date.
    #[test]
    fn policy_response_prop_dates_follow_the_line_rule(fields in fields()) {
        let p = policy(&fields);
        let expires = dates(&fields, "expires");
        let expected_expires = match expires.first() {
            None => Expires::Absent,
            Some(Some(first)) if expires.iter().all(|d| *d == Some(*first)) => Expires::At(*first),
            Some(_) => Expires::Invalid,
        };
        prop_assert_eq!(p.expires, expected_expires);
        let date_lines = dates(&fields, "date");
        let expected_date = match date_lines.first() {
            Some(Some(first)) if date_lines.iter().all(|d| *d == Some(*first)) => Some(*first),
            _ => None,
        };
        prop_assert_eq!(p.date, expected_date);
        prop_assert_eq!(p.cache_control, parse_cache_control(&fields));
        prop_assert_eq!(p.age, parse_age(&fields));
    }

    /// A reversed order of the lines gives the same dates.
    #[test]
    fn policy_response_prop_line_order_does_not_change_the_dates(fields in fields()) {
        let mut reversed = fields.clone();
        reversed.reverse();
        let p = policy(&fields);
        let q = policy(&reversed);
        prop_assert_eq!(p.expires, q.expires);
        prop_assert_eq!(p.date, q.date);
    }
}
