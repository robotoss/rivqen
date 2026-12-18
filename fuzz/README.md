<!-- SPDX-License-Identifier: Apache-2.0 -->
<!-- SPDX-FileCopyrightText: The Rivqen Authors -->

# Rivqen fuzz targets

Fuzz targets for the parsers of `rivqen-proto`, the template engine `rivqen-template`, the cache engine `rivqen-cache` and the storage driver `rivqen-store` (DL-148, DL-154, DL-165, DL-182, DL-204). This directory is its own Cargo workspace. It is not part of the root workspace or of a release build.

## Requirements

- The nightly toolchain in `rust-toolchain.toml` (`nightly-2026-11-01`). Install it with `rustup toolchain install nightly-2026-11-01 --profile minimal`.
- `cargo-fuzz` 0.13.2: `cargo install --locked cargo-fuzz --version 0.13.2`.

## Targets

| Target | Function under test | Invariant beyond "no panic" |
|---|---|---|
| `ffi_byte_channel` | The C ABI byte channel exports and `StreamRegistry::fail`/`finish` with arbitrary call sequences against a model of one stream; a complete document; with first byte `0xff` also one RQP request of a store-less `FfiEngine` through its drain. Seeds: `seeds/ffi_byte_channel/` | Bytes read are the bytes written, in order; no write past `cap`; no `END` after a failure; a closed or forged handle gives `CLOSED` and changes no live stream; the request input stays open at `timeoutFirstByte` while the core reads, and gives `CLOSED` at the latest `timeoutFirstByte` after the core ends the request (DL-262, DL-274 (3)) |
| `ffi_engine_events` | Store-less `FfiEngine` (RQP and legacy) with all event kinds, stale handles, partition changes, memory pressure and byte channel calls; at most 96 steps. Seeds: `seeds/ffi_engine_events/` | No panic and no cache token; no `Debug` or log text holds the URL path or query; session and stream counts stay in the limits; no `END` after a failure; after shutdown no new session, and stream calls give `CLOSED` |
| `sf_fields` | `sf::parse_item`, `parse_list`, `parse_dictionary` on the same UTF-8 text | A parsed value serializes, and the text parses again to the same value |
| `json_reader` | `json::Reader::next_event` to the end | After an error the reader returns the same error; events are not more than input bytes |
| `manifest` | `manifest::parse_manifest` | none |
| `envelope` | `envelope::parse_envelope`, limit 65 536, manifest limits `None`, empty and 1 024 | `TooLarge` if and only if the body is over `envelope_limit` |
| `split_v1` | `legacy::split_v1` with default limits, then `render_v1` on an applied split | `{title}` is the first entry; the rebuild equals the input when each key stands once in the template (P-TPL-1, DL-166, DL-167); outside that domain the rebuild may differ or give `Mismatch`; the page is at most `max_document_bytes` |
| `render_v1` | `legacy::render_v1` on a template and data built from the bytes (split at U+0001 and U+0002), default and small limits | An `Ok` page is at most `max_document_bytes` |
| `diff_v1` | `legacy::diff_v1` and `legacy::Rebuilt::new` on a template and two data lists built from the bytes (split at U+0003, then U+0001 and U+0002); the first byte selects default or small limits | The diff contains exactly the server entries that changed, in server order. Applied to the stored data, it gives every server value. A repeated key is the typed error. `Rebuilt` gives the rebuild of the template and the server data only with its own hash, and never a page other than the split input (P-DIFF-5) |
| `split_rqp` | `rqp::split_rqp` with default limits | On `Ok`: blocks in order, not overlapping, in bounds, at most 256; the template and the contents give the input back |
| `patch_content` | The input is the new content of the `price` block of `fixtures/rqp/protocol/pages/page-a.html` (embedded); `render_rqp`, `split_rqp`, then `check_patch_content` on the patched block | The rule gives the same result on a second call; an accepted content has no start tag with a `PATCH_FORBIDDEN` name in HTML context (by the scan) and no attribute name that starts with `on` |
| `cache_control` | `header::parse_cache_control`, `parse_age` and `parse_vary` on two field lines (the first LF of the input splits them), and `parse_cache_offline` on the whole input | Each number is at most 2^31; the order of the lines does not matter; two lines without `"` equal one line joined with a comma; a further `no-store` line sets only `no_store`, a further `max-age=x` line sets only `invalid_freshness` and removes `max_age`; the serialized result parses to the same result; `Age` and `Vary` give the same result for the lines and the joined line; `Vary` names are sorted, unique, lower-case tokens, and a `*` member gives `Any`; `cache-offline` ignores ASCII case and is `False` for any other value |
| `http_date` | `header::parse_http_date` | ASCII case and white space at both ends do not change the result; a date is at most 9999-12-31T23:59:59Z; the IMF-fixdate and the asctime text of a parsed date (from a calendar in the target) parse to the same second |
| `store_file_decode` | `crypto::decode_file` (the plain text of an entry file of `rivqen-store`) with the default limits and with small limits | A decoded value encodes to the same bytes; a value that decodes with the small limits decodes to the same value with the default limits; the content is not larger than the input |
| `store_row_decode` | `crypto::decode_row` (the plain text of the `sealed` column of a row) with the default limits and with small limits | A decoded value encodes to the same bytes; a value that decodes with the small limits decodes to the same value with the default limits; each page field line and each `Vary` name is at most `max_header_bytes`, all lines and all names at most `max_headers_total_bytes`; the host is at most 253 bytes; `RowContent::fits` accepts every decoded value |
| `legacy_response` | `rivqen-proto-legacy`: the first byte selects the `BodyLimits` (low 4 bits × 256 bytes, high 4 bits depth); the rest is the head lines (`name:value`, LF) and the body after the first empty line. Calls `LegacyHead::read`, `is_legacy_response`, `is_safe_head`, `etag_value`, `is_utf8_text`, `charset`, `page_fields`, `merge_page_fields`, `read_data_body`, `message` | A head that passes CL-14 has one `Content-Type` line and the four fields with one non-empty value each, only token names, no value with a control byte other than HTAB, no forbidden `sonic-etag-key` value and no `Connection` token that names `Content-Type` or a protected field (DL-226); page fields have lowercase token names, values without control bytes, are sorted, never a `NOT_PAGE_FIELDS` name or the etag field, keep every valid `Content-Type` and protected line, and the merge with the same head gives them again; a merge never gives an invalid line; `is_utf8_text` true means UTF-8; a read body is within the limits and its decoded data is not longer than the body; a message is one JSON object with no raw control byte |
| `url_canonical` | `rivqen_url::parse`, then `cache_url` with no names and with the name of the first query parameter | `TooLong` if and only if the text is over `MAX_URL_BYTES`; a result is ASCII, has no `#`, and is origin, path, then nothing or `?` and the query; the origin has no `@`; an accepted origin has no host label that starts with `xn--`, ASCII case-insensitive (DL-225); U parses to the same result, and the cache URL parses to itself as U with the same `cache_url` (both only when the text is within `MAX_URL_BYTES`); with the name, no parameter of that name is left; the cache URL is at most 3 times U |
| `session_events` | `rivqen_core::Engine` (RQP, legacy and no session in one engine) with arbitrary steps: `open`, lookup answers from the fake store of `rivqen-testkit` or `CacheFailed` (step 1, bit 7 of the shift byte), cookie answers, the parts of RQP and legacy fixture responses or of raw responses of the input to any request, failures, ticks, web view events, `cancel`, partition changes, `reload` (step 15) and memory pressure; then a drain. At most 64 steps, raw bodies of at most 4 096 bytes, URLs of at most 255 bytes. Seeds: `seeds/session_events/` | No action after `SessionClosed`, which is the last action of its list; a close other than `cancel` comes after a delivery (FSM-06); `cancel` gives no normal load and is idempotent; `PartitionChanged` of a handle stops only its session, with no cache write (DL-238 L-1); no session gives one normal load only; an RQP navigation sends at most twice (the second is the fallback load) and delivers once; a legacy one sends at most once per generation; `reload` keeps the id, gives a later generation and leaves the old handle with no action; `on_memory_pressure` gives no group at `Moderate` and at `Critical` one group per stopped session in handle order, each with `MEMORY_BUDGET_EXCEEDED` and no write; after `CacheFailed` an RQP session that waits for its lookup sends as a miss (no fallback, then the deadline), a legacy opening closes with only `LoadNormally` or `null` answers (at most one load, never both) and a legacy refresh gives no request, write or close, and only `Remove` and `DisableKey` can follow (H-185, RQP until a reload); every write names the request writer and the epoch of its opening lookup (zero after a failed RQP lookup); a partition change gives one maintenance revoke, then only stopped sessions of that partition; no `Debug` holds the host or the path; after the drain every RQP session is closed and every legacy one has delivered |

## Build

```sh
cd fuzz
cargo fuzz build
```

## Seed

The seed corpora are not committed (`.gitignore`). Make them with:

```sh
cd fuzz
sh seed.sh
```

The script copies files from `fixtures/malformed/seeds/fields`, `spec/rqp/examples` and the `response.body` files of `fixtures/rqp/protocol` into `corpus/<target>/`. For the template targets it copies the pages of `fixtures/legacy/pages`, `fixtures/malformed/legacy/pages`, `fixtures/malformed/seeds/pages` and `fixtures/rqp/protocol/pages`, and `fixtures/rqp/markup/*/input.html`. For `patch_content` it writes the content of every delta operation of the WP-06 fixtures of the ledger and the block contents of the protocol pages (one file for each content). For `cache_control` it copies the `cache-*` and `vary-*` files of `fixtures/malformed/seeds/fields` and writes the examples of RFC 5861 and RFC 9111 and some edge values. For `http_date` it writes the three examples of RFC 9110 section 5.6.7, a leap second, a leap day, the last second of 9999 and `0`. For `store_file_decode` and `store_row_decode` it writes plain texts from the layouts in `crates/rivqen-store/src/crypto/file.rs` and `row.rs`: a legacy entry, an RQP entry (for the row: with a snapshot of two blocks), an empty value and a value of empty items. For `session_events` it copies the step sequences of `seeds/session_events/`. It only reads the fixtures. You can run it again.

## Run

Run the seed corpus once:

```sh
cd fuzz
for t in sf_fields json_reader manifest envelope split_v1 render_v1 diff_v1 split_rqp patch_content cache_control http_date store_file_decode store_row_decode legacy_response url_canonical session_events; do cargo fuzz run $t -- -runs=0; done
```

Fuzz one target for 60 seconds. Run one target at a time:

```sh
cd fuzz
cargo fuzz run envelope -- -max_total_time=60
```

If a target crashes, libFuzzer writes the input to `artifacts/<target>/`. Do not fix the input. Keep the file, open a finding, and add a regression test to the parser crate.
