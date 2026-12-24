# ffi-host — the host lifecycle suites of the FFI library

<Badge type="tip" text="FACT" /> The Kotlin suite runs on the host JVM, and
the Swift suite runs with Swift for Linux or macOS. Both call the generated
bindings of `tools/ffi-bindgen` as the SDKs will (WP-09 S2 T-08, H-182). They
have the same cases as the Rust layer `crates/rivqen-ffi/tests/ffi_lifecycle_*.rs`
(DL-248), the H-181 marker scan, and the byte channel through the platform
layers of T-07: the JNI functions `dev.rivqen.NativeStream` (feature `jni`)
and `crates/rivqen-ffi/bindings/swift/RivqenStream.swift`.

## Run

1. Install a JDK 21, `kotlinc` 2.4 and Swift 6 on Linux or macOS.
2. Optional: set `JNA_JAR` to the JNA 5.19.1 jar. If you do not set it, the
   script downloads the jar from Maven Central into `build/`. The script
   checks SHA-256 in both cases. The JNA 5.19.1 digest is
   `4fb141dd8ef6b0585ffceea4bc49602fbc6312fa977e2c488794ea3e6aafecae`.
3. If your `kotlinc` is not the standard distribution (`bin/kotlinc` next to
   `lib/kotlin-stdlib.jar`), set `KOTLIN_STDLIB` to the standard library jar.
4. Run `sh tools/ffi-host/run.sh` from the repository root.
5. Optional: set `FFI_HOST_ONLY=kotlin` or `FFI_HOST_ONLY=swift` to run one
   language.
6. Check the exit status. Each case prints one `PASS` or `FAIL` line. JNA can
   print JNI warnings with `-Xcheck:jni`. It can also print the planted callback error of `callback_jvm_error_is_contained`.

The script builds the library two times: `default` (feature `jni`) and
`legacy` (features `legacy,jni`). The bindings of the two builds must be the
same: the script stops if they differ. All output goes to `build/`, which git
ignores (DL-247).

Each build has its own copy of the library in `build/<variant>/lib/`. The
suites load that file:

- Kotlin: by its absolute path, with `System.load` (`-Drivqen.lib`) and the
  UniFFI library override for JNA
  (`-Duniffi.component.rivqen_ffi.libraryOverride`).
- Swift: through one rpath, to `build/<variant>/lib/` only. On macOS the
  script sets the install name of the copy to `@rpath/librivqen_ffi.dylib`
  (`install_name_tool -id`), signs it again ad hoc (`codesign --sign -`) and
  checks with `otool -L` that the suite names the library by `@rpath`.
  <Badge type="tip" text="FACT" /> Mac run 4 (2026-12-22), before this
  change: the Swift suite of the `default` build got the ABI version
  `0x80000001` of the `legacy` build. <Badge type="warning" text="RESEARCH" />
  The probable cause is the install name that cargo gives the library (a
  path in `target/`, where the `legacy` build comes last). Not checked on a
  Mac yet: the next Mac run shows it.

After each suite, the case `abi_version_of_the_build` must pass. Otherwise
the script prints that the suite did not load the library of its build and
fails.

## Cases

<Badge type="tip" text="FACT" /> Measured on 2026-12-18 in the sandbox
(Linux aarch64, Rust 1.99.1, OpenJDK 21.0.13, Kotlin 2.4.20, JNA 5.19.1,
Swift 6.4.4): `sh tools/ffi-host/run.sh` gives exit status 0, 64 `PASS` lines.

| Case | Build | Kotlin (JVM) | Swift (Linux) |
|---|---|---|---|
| `abi_version_of_the_build` | both | Pass | Pass, with the header constants |
| `open_events_close_then_cancel` | default | Pass | Pass |
| `navigation_cancelled_is_cancel` | default | Pass | Pass |
| `reload_gives_the_next_generation` | default | Pass | Pass |
| `old_generation_reaches_nothing` | default | Pass | Pass |
| `shutdown_then_use_after_it` | default | Pass | Pass |
| `partition_change_after_store_shutdown` | default | Pass | Pass |
| `engine_errors_are_typed` | default | Pass | Pass |
| `bad_key_is_a_normal_load_and_a_record` | default | Pass | Pass |
| `memory_pressure_stops_a_buffering_session` | default | Pass | Pass |
| `two_threads_share_one_engine` | default | Pass | Pass |
| `store_lookup_token_round_trip` | default | Pass | Pass |
| `store_answer_before_the_read_fails_closed` | default | Pass | Pass |
| `store_revoke_commit_uses_the_key_port` | default | Pass | Pass |
| `store_reload_and_shutdown_free_the_waiting_tokens` | default | Pass | Pass |
| `store_closed_sends_lookups_to_the_network` | default | Pass | Pass |
| `callback_unavailable_is_a_store_error` | default | Pass | Pass |
| `callback_jvm_error_is_contained` | default | Pass | — (no JVM Error) |
| `callback_runtime_exception_is_unavailable` | default | Pass | — |
| `callback_foreign_error_is_unavailable` | default | — | Pass |
| `marker_scan_finds_a_planted_marker` | default | Pass | Pass |
| `marker_scan_records_and_enums` | default | Pass | Pass |
| `marker_scan_engine_output` | default | Pass | Pass |
| `redacted_text_is_exact` | default | Pass | Pass |
| `dump_shows_the_fields` | default | — (no dump) | Pass |
| `bytes_body_through_the_input_stream` | default | Pass | Pass |
| `bytes_full_input_stream_drains_on_body_available` | default | Pass | Pass |
| `bytes_reload_closes_the_old_input_stream` | default | Pass | Pass |
| `bytes_invalid_jni_arguments_preserve_input` | default | Pass | — (JNI only) |
| `bytes_close_waits_for_running_read` | default | Pass | — (Kotlin channel release) |
| `bytes_engine_freed_during_read` | default | Pass | Pass |
| `bytes_shutdown_closes_every_stream` | default | Pass | Pass |
| `legacy_quick_document_and_cookie_markers` | legacy | Pass | Pass |
| `legacy_cancel_fails_an_open_intercept_answer` | legacy | Pass | Pass |
| `EngineFailed` after a panic | — | Not reachable from the host (DL-272) | Same |

<Badge type="info" text="DESIGN" /> DL-272: no host input makes the engine
panic, and the product library has no test hook. The Rust layer
(`ffi_lifecycle_panic_*`) covers the panic. The host suites have an
exhaustive `when` and `switch` over `FfiEngineError` without a default
branch. A renamed or removed variant or field breaks the build of a suite.

## Facts from the suites

<Badge type="tip" text="FACT" /> Measured on 2026-12-16 with the versions above.

- Kotlin `toString()`, string templates, collections and `String.format`
  give the redacted Rust `Display` text of every record with a URL, a field
  value, a cookie or page text. Swift `description`, `debugDescription`,
  `String(reflecting:)`, interpolation, arrays, optionals and dictionaries
  give the same text. No marker appears.
- Swift `dump()` and `Mirror` show the stored fields, markers included.
  `dump()` does not use `description`. The SDK rule "no `dump()` of an FFI
  type" (H-181) is necessary on Linux.
- A log record holds the origin of a marked URL, not the path or the query.
  The text of a `ConfigInvalid` for a refused marked origin holds no marker.
- A JVM `AssertionError`, a `RuntimeException` and `FfiKeyException.Unavailable`
  from `deleteKey` all end in `FfiStoreException.Failed(number = 20,
  op = "delete_key", tokenKept = true)`. JNA logs the `AssertionError`. In
  Swift, `FfiKeyError.Unavailable` and a foreign Swift error give the same
  result.
- On the JVM, the key port runs on the thread that calls `FfiStore.commit`.
- Two JVM threads and two Dispatch workers can use one engine: 400
  sessions, all ids distinct, no log record.
- A read into fresh storage (`UnsafeMutableRawBufferPointer.allocate`,
  H-174) gives the document bytes and then `END`.

<Badge type="warning" text="RESEARCH" /> The host suites never call
`dataKey` or `random` of the key port. No FFI flow in S2 writes a page entry
(no `CommitCache` for a page in any FFI test), and `random` runs only when
the store resets a damaged database. A JVM `Error` in a callback that returns
bytes is a UniFFI panic in the probe (`tools/ffi-probe`). Check these two
callbacks when an FFI flow commits a page.

## Apple points for S3 (H-182)

<Badge type="warning" text="RESEARCH" /> These points can differ on Apple
platforms. S3 checks them with the XCFramework and the simulator (DL-261):

- `description`, `debugDescription`, `String(reflecting:)` and `dump()`
  with Apple Foundation (the marker scan and `dump_shows_the_fields`).
- `localizedDescription` of `FfiEngineError` and `FfiStoreError` through
  the `NSError` bridge (the bindings give `errorDescription =
  String(reflecting: self)`).
- The link of a `staticlib` in an XCFramework, the bridging header for
  `rivqen_stream.h` in Xcode, and Swift 6 strict concurrency in the SDK
  target.
- The thread of the key port when the app calls the store from the main
  thread.
- JNA on the host is not the Android runtime. The Android SDK and the
  emulator check the JNI functions and the UniFFI bindings on the device.
