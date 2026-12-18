# ffi-bindgen — the binding generator of the FFI library

<Badge type="tip" text="FACT" /> This tool has its own workspace and its own
lockfile, like `tools/ffi-probe`. No product crate links it. It builds
`librivqen_ffi` for the host and writes the Kotlin and Swift bindings with
`uniffi_bindgen` 0.32.2 in library mode (H-164). The bindings are build
output: never commit them, never edit them (DL-247, H-178).

## What it does

1. Runs `cargo rustc --locked --package rivqen-ffi --lib --crate-type cdylib`
   in the root workspace, with the features that you give. The crate
   manifest does not change: the `cdylib` type is an argument.
2. Copies the library to `<out>/lib/`.
3. Writes `<out>/kotlin/uniffi/rivqen_ffi/rivqen_ffi.kt` and
   `<out>/swift/` (`rivqen_ffi.swift`, `rivqen_ffiFFI.h`,
   `rivqen_ffiFFI.modulemap`). The text is not formatted (no `ktlint`, no
   `swiftformat`).

## Run

1. Open a shell in `tools/ffi-bindgen`.
2. Run `unset CARGO_TARGET_DIR`.
3. Run `cargo run --locked -- --out <dir>`. Add `--features legacy,jni`
   for the legacy build with the JNI functions.
4. Optional: add `--repo <dir>` to use another checkout.

## Checks

```sh
cd tools/ffi-bindgen
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo deny --config ../../deny.toml check licenses bans sources
```

<Badge type="tip" text="FACT" /> Measured on 2026-12-16 (Linux aarch64,
Rust 1.99.1): `cargo deny` with the root `deny.toml` gives `bans ok,
licenses ok, sources ok`. The MPL-2.0 exceptions of H-164 cover
`uniffi_bindgen`, `uniffi_meta`, `uniffi_pipeline` and `uniffi_udl`. The
`advisories` check needs the advisory database from GitHub, which is
closed in the sandbox: NOT FOUND here (R-14). The `cargo metadata` layer of
`uniffi_bindgen` is off (`default-features = false`): `rivqen-ffi` has no
`uniffi.toml`.

<Badge type="tip" text="FACT" /> The mobile builds use the same
`--crate-type` argument: `cdylib` for Android, `staticlib` for iOS. The crate
manifest keeps the crate type `lib` (DL-276). The Android build is
`tools/ffi-android/build.sh` (WP-09 S3); no AAR is built in WP-09.
