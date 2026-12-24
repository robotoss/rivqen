# Dependencies

This page lists candidate dependencies for the Rust core with their license and role. A dependency is approved only when a WP adds it with a benchmark or a clear need. Fewer dependencies is better.

<Badge type="tip" text="FACT" /> **Approved for the core (human, H-138, 2026-11-09, [WP-05 S1](/engineering/plan/sprints/WP-05-S1)):** runtime `sha2` =0.11.1 (=0.11.0 until the human decision H-149 of 2026-11-15, DL-193) and `base64` =0.23.1; tests and `rivqen-testkit` only: `serde_json` =1.0.151 and `proptest` =1.11.0; fuzz only (own workspace, nightly): `libfuzzer-sys` through `cargo-fuzz` 0.13.2. The same pins as the reference server (H-113). Not in WP-05: `serde`, `thiserror`, `sfv` (no `forbid(unsafe_code)`, no length limit, MSRV 1.95; DL-144) and `tracing` (there is no `tracing` dependency; the log sink moved to WP-09, DL-239). **Added for WP-06 (human, H-143, 2026-11-12, [WP-06 S1](/engineering/plan/sprints/WP-06-S1)):** runtime `sha1` =0.11.0, `default-features = false`, in `rivqen-integrity` only, optional under the feature `legacy` (DL-164); it shares `digest`, `cpufeatures` and `cfg-if` with `sha2`. Not needed (measured, DL-162): `memchr`, `regex`. **Decided for WP-07 (human, H-146 and H-147, 2026-11-15, [WP-07 S1](/engineering/plan/sprints/WP-07-S1)):** `rusqlite` =0.42.0 with `default-features = false` and the feature `bundled`, in the storage driver crate `rivqen-store` only (DL-180); `chacha20poly1305` =0.11.0, `hmac` =0.13.0 and `zeroize` =1.9.1 for the cache encryption. `rusqlite`, `chacha20poly1305` (with its feature `zeroize`, DL-210) and `zeroize` are in `Cargo.toml` since WP-07 S2, for `rivqen-store` only; `hmac` is a dependency of `rivqen-session` since WP-08 (`crates/rivqen-session/Cargo.toml`, used in `src/vary.rs`; DL-206); the adapters add it with their code (WP-10, WP-11). Measured: `cargo deny check` passes for both sets; bundled SQLite adds 1.2 MB for each Android ABI, the encryption set 7 to 17 KB. All other rows below are candidates.

**Status:** <Badge type="tip" text="FACT" /> versions and licenses from crates.io on 9 October 2026; the rows `sha2`, `tokio` and `uniffi` were checked again on 15 November 2026 (DL-193, DL-195). <Badge type="info" text="DESIGN" /> recommendations.

[[toc]]

## 1. Rust crates

| Crate | Version | License (SPDX) | Role | Recommendation |
|---|---|---|---|---|
| `uniffi` | 0.32.2 | **MPL-2.0** | Kotlin/Swift bindings | Use (see license note). 0.32.2 takes `basic-toml` 0.1.10 (RUSTSEC-2026-0374, unmaintained) only through the binding generator. Decided (H-164, 2026-11-30): `uniffi` =0.32.2 in `rivqen-ffi`, the advisory ignored with that reason; WP-09 adds the pin and the `deny.toml` entries with the crate |
| `serde` | 1.0.229 | MIT OR Apache-2.0 | Serialization | Use |
| `serde_json` | 1.0.151 | MIT OR Apache-2.0 | JSON | Use |
| `thiserror` | 2.0.21 | MIT OR Apache-2.0 | Error types | Use |
| `sha2` | 0.11.1 | MIT OR Apache-2.0 | SHA-256 | Use (MSRV 1.88) |
| `sha1` (RustCrypto) | 0.11.0 | MIT OR Apache-2.0 | SHA-1 for legacy compatibility only | Use |
| `bytes` | 1.12.1 | MIT | Ref-counted buffers | Use if FFI design benefits |
| `rusqlite` (+ bundled SQLite) | 0.42.0 (2026-11-11) | MIT (SQLite: public domain) | Cache metadata | Use (H-146, ADR-004). Not 0.40.2: its `libsqlite3-sys` 0.38.2 has RUSTSEC-2026-0459. 0.43.0 is of 2026-11-15 with the same `libsqlite3-sys` 0.40.0 (SQLite 3.54.1) |
| `tracing` | 0.1.44 | MIT | Instrumentation | Use, behind a feature |
| `zeroize` | 1.9.1 | Apache-2.0 OR MIT | Key buffers | Use |
| `chacha20poly1305` | 0.11.0 | Apache-2.0 OR MIT | AEAD (XChaCha20-Poly1305) | Use (H-147, ADR-011) |
| `hmac` | 0.13.0 | MIT OR Apache-2.0 | Keyed digests (HMAC-SHA256) | Approved (H-147); a dependency of `rivqen-session` since WP-08 (DL-206, `src/vary.rs`); the adapters add it with their code (WP-10, WP-11) |
| `url` | 2.5.9 (2026-11-20) | MIT OR Apache-2.0 | WHATWG URL parser of `rivqen-url` | Use (H-156, WP-08). Not below 2.5.9: RUSTSEC-2026-0592. With the direct pin `idna_adapter` =1.0.0 (Apache-2.0 OR MIT): no Unicode data, a host that is not ASCII or that has an `xn--` label is rejected (DL-225, H-159); 8 crates, +50 KB on the host ([WP-08 S1](/engineering/plan/sprints/WP-08-S1) §1) |
| `aes-gcm` | 0.11.1 | Apache-2.0 OR MIT | AEAD | Not chosen (H-147) |
| `ring` | 0.17.14 | Apache-2.0 AND ISC | Crypto | Not chosen for ADR-011 (C and assembly; H-147 chose `chacha20poly1305`) |
| `aws-lc-rs` | 1.18.1 | ISC AND (Apache-2.0 OR ISC) | Crypto (FIPS option) | Candidate; larger build |
| `sfv` | 0.16.0 | MIT / Apache-2.0 | Structured Field Values (RQP headers) | Candidate for WP-17 |
| `moka` | 0.12.16 | (MIT OR Apache-2.0) AND Apache-2.0 | Concurrent memory cache | Compare with simple LRU |
| `smallvec` | 1.16.2 | MIT OR Apache-2.0 | Small vectors | Only if profiled |
| `bumpalo` | 3.20.3 | MIT OR Apache-2.0 | Arenas | Only if profiled |
| `memmap2` | 0.9.11 | MIT OR Apache-2.0 | Memory-mapped reads | Not in MVP |
| `blake3` | 1.8.7 | CC0-1.0 OR Apache-2.0 OR Apache-2.0 WITH LLVM-exception | Fast hash | Not needed (SHA-256 for interop) |
| `tokio` | 1.54.1 | MIT | Async runtime | **Avoid in core** (adapters own the executor). Not below 1.53.3: RUSTSEC-2026-0386 |
| `lol_html` | 3.0.1 | BSD-3-Clause | Streaming HTML rewriter | Candidate for RQP regions only |
| `html5ever` | 0.40.1 | MIT OR Apache-2.0 | HTML parser | Not needed for legacy (textual grammar) |

Reference server (`server/rust-reference`, WP-03): <Badge type="tip" text="FACT" /> human decision H-113 (2026-10-31): own HTTP/1.1 reader on `std`, no async runtime, and only `sha1` 0.11.0, `sha2` 0.11.1 (0.11.0 until DL-193), `base64` 0.23.1, `serde_json` 1.0.151 plus the path dependency `tools/rqp-markup/rust` (DL-085); about 20 crates in all, every license MIT, Apache-2.0, BSD-3-Clause, Unicode-3.0 or `Unlicense OR MIT`. hyper and axum were measured and not taken: they lowercase request field names, and the `legacy-php` profile compares them byte for byte (D-01).

Dev and test only:

| Crate | Version | License | Role |
|---|---|---|---|
| `proptest` | 1.11.0 | MIT OR Apache-2.0 | Property tests |
| `criterion` | 0.8.2 | Apache-2.0 OR MIT | Benchmarks |
| `libfuzzer-sys` (via `cargo-fuzz`) | 0.4.13 | (MIT OR Apache-2.0) AND NCSA | Fuzzing |

## 2. License note: UniFFI is MPL-2.0

<Badge type="tip" text="FACT" /> The `uniffi` crate is licensed under the Mozilla Public License 2.0 ([repository](https://github.com/mozilla/uniffi-rs)). MPL-2.0 is a **file-level** copyleft license.

What this means for Rivqen (general information, not legal advice):

1. Rivqen can depend on UniFFI and distribute binaries that include it.
2. If Rivqen **modifies** MPL-licensed files of UniFFI, those files must stay under MPL-2.0 and their source must be available.
3. Rivqen's own files keep Apache-2.0.
4. UniFFI also generates Kotlin and Swift binding code. The license status of generated code must be confirmed in WP-09 (check UniFFI's documentation and templates). Record the result in `THIRD_PARTY_NOTICES.md`.
5. The `cargo-deny` policy explicitly allows MPL-2.0 **only** for `uniffi*` crates.

## 3. Policy

| Rule | Detail |
|---|---|
| Allowed licenses | MIT, Apache-2.0, BSD-2-Clause, BSD-3-Clause, ISC, Zlib, Unicode-3.0, CC0-1.0, 0BSD, NCSA |
| Allowed by exception | MPL-2.0 (listed crates only) |
| Not allowed | GPL, LGPL, AGPL, SSPL, BUSL, "non-commercial" licenses |
| Enforcement | `cargo deny check licenses` in CI |
| Size | Report the binary size impact of each new dependency |
| Maintenance | Prefer crates with recent releases and a security policy |

## Related

- [Third-party dependencies](/legal/third-party)
- [Technology stack](/engineering/architecture/technology-stack)
