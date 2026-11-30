# FFI benchmark (WP-04, WP-09)

<!-- SPDX-License-Identifier: Apache-2.0 -->
<!-- SPDX-FileCopyrightText: The Rivqen Authors -->

Evidence code for ADR-002, ADR-009 and Q-06: the cost of moving a document between Rust and Kotlin or Swift through UniFFI and through a hand-written C ABI, in both directions. The read direction (Rust to Kotlin or Swift) is from WP-04; the write direction (Kotlin or Swift to Rust) is from WP-09 S1 (T-04). The interface and the result file are fixed in [`CONTRACT.md`](../CONTRACT.md) section 10. This is not an SDK API. The results are indicative (Mac host, simulator, emulator; H-129). The method and the numbers are in [FFI boundary](../../../docs/engineering/core/ffi.md), section "WP-04 benchmark".

## Run

```sh
sh tools/platform-spikes/ffi-bench/run.sh host            # JVM and Swift on the Mac
sh tools/platform-spikes/ffi-bench/run.sh host jvm        # one harness
sh tools/platform-spikes/ffi-bench/run.sh ios-sim 27.0    # Swift app on rivqen-p2-ffi-27.0
RQ_FFI_ANDROID_BUILD_ONLY=1 sh tools/platform-spikes/ffi-bench/run.sh android   # build only
RQ_FFI_EMULATOR_SLOT=1 sh tools/platform-spikes/ffi-bench/run.sh android selfcheck
RQ_FFI_EMULATOR_SLOT=1 sh tools/platform-spikes/ffi-bench/run.sh android
```

1. Run it with nothing else heavy on the machine. The result file has the load average at the start and the end of the cases (member `load`).
2. The script sources `../lab-env.sh`. Cargo, Gradle, Kotlin, Swift and the app go to `$LAB_HOME` (`/Volumes/BackCat/rivqen-p2-lab`), not to the repository.
3. The first run downloads the crates, the Gradle distribution and the Gradle plugins. After that the benchmark needs no network.
4. `RQ_FFI_WARMUP` and `RQ_FFI_DOCS` set smaller counts for a quick try. Then the results go to `$LAB_OUT/ffi-bench/results/`, not to `evidence/`.
5. The results of a full run go to `evidence/spikes/wp-09/ffi/<target>.json`. The WP-04 results stay in `evidence/spikes/wp-04/ffi/`; the script does not write there.
6. Each target runs both directions: `read` and `write`. `RQ_FFI_DIRECTIONS=read` (or `write`) runs one of them; the result file then has only those cases.
7. `JAVA_HOME` must be a JDK 21. `lab-env.sh` sets it.
8. The script unpacks the native part of JNA once to `$LAB_OUT/ffi-bench/jna` and starts the JVM with `jna.nounpack=true`. With the default (a new temporary file on each start), one JVM start blocked for minutes in `dlopen` under heavy load on the host.

iOS simulator (`ios-sim`):

1. The script sets `LAB_SIM_TAG=ffi`. It uses only the device `rivqen-p2-ffi-<os>` (default `27.0`). It refuses another tag.
2. It creates and boots the device when it is missing (`lab/sim.sh`), and deletes it at the end, also after an error. `RQ_FFI_KEEP_SIM=1` keeps it. It never opens Simulator.app.
3. It builds the Rust library for `aarch64-apple-ios-sim`, links the same `Bench.swift` and `main.swift` into `FfiBench.app` (iOS 18.0 and later, ad-hoc signature), installs it, and starts one app process per case with `simctl launch`.
4. The app writes its result and a status file (`ok`, `FAIL: …`, `usage: …`) into its `Documents` folder. The status file is the verdict: `simctl launch` gives no exit code, and it reports "did not return a process handle" when the app exits before the launch returns.
5. The pinned toolchain needs the target: `rustup target add --toolchain 1.99.1 aarch64-apple-ios-sim`.

Android (`android`):

1. The emulator is shared (CONTRACT.md section 11). The script uses it only with `RQ_FFI_EMULATOR_SLOT=1`, which the operator sets when the architect gave the slot, and only when `lab/emulator.sh status` shows the AVD `rivqen-p2-api37`. It never starts or stops an emulator. Start it with `sh tools/platform-spikes/lab/emulator.sh start 37`.
2. It builds `libffi_bench.so` with `cargo ndk -t arm64-v8a -P 29` and NDK r30 from the lab SDK (`$RQ_FFI_NDK`; default `$LAB_SDK/ndk/30.0.16248370`), and stops when a `LOAD` segment of `libffi_bench.so` or `libjnidispatch.so` is not aligned to 16 KB.
3. It converts the JVM harness to DEX with `d8` of build-tools 37.0.0 (`--min-api 29`). JNA for Android comes from the AAR of the same JNA release: its classes and its `arm64-v8a/libjnidispatch.so`.
4. It pushes the files to `/data/local/tmp/rivqen-ffi` on `emulator-5602`, runs `--selfcheck` on ART first, then one `app_process` per case (the runtime starts as for an app, with the `dalvik.vm.*` heap limits), and removes the folder at the end. Every `adb` call has `-s emulator-5602`.
5. The pinned toolchain needs the target: `rustup target add --toolchain 1.99.1 aarch64-linux-android`.
6. Supplementary run on the human's own emulator with 16 KB pages (one-time human decision, 2026-11-08, FFI task only): `RQ_FFI_EMULATOR_SLOT=1 RQ_FFI_SERIAL=emulator-5554 RQ_FFI_HUMAN_DEVICE_OK=1 sh tools/platform-spikes/ffi-bench/run.sh android [selfcheck]`. The script refuses every other serial, refuses while the lab emulator runs, never starts, stops or changes that emulator, stops when `getconf PAGE_SIZE` is not 16384, writes only `/data/local/tmp/rivqen-ffi` and removes it on every exit. The result is a separate file `android-<sdk>-16k.json`, not the main `android-37` result.
7. Every target prints the load average (1, 5, 15 min) before and after its cases (`load <target> start|end`) and writes it to the member `load` of the result file.

Rust checks (in this directory):

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
node --test merge.test.mjs
```

Miri on the C ABI and the sink (optional; the nightly pin of `fuzz/` with the component `miri`). The filter leaves out the tests with 1 MiB documents and the property tests (too slow under Miri) and the `getrusage` test (Miri runs no foreign call). 28 tests pass (2026-11-30):

```sh
MIRIFLAGS=-Zmiri-strict-provenance cargo +nightly-2026-11-01 miri test --locked --lib -- \
    abi:: doc::sink:: --skip takes_the_document --skip reads_the_document --skip _prop_ \
    --skip sink_takes_the_document --skip sink_open_limits --skip c_abi_sha --skip peak_rss
```

## Layout

| Path | Content |
|---|---|
| `src/doc.rs` | Document (byte `i` is `(i * 31 + 7) mod 251`), pull cursor, chunk rules, property test |
| `src/doc/sink.rs` | Write direction: the bounded sink (one buffer of `chunk` bytes), the byte check against the document rule, the SHA-256 of the received bytes, property test |
| `src/sha256.rs` | SHA-256 from FIPS 180-4 (no hash crate in DL-137) |
| `src/registry.rs` | Handle table of the C ABI and JNI paths: streams and sinks (at most 1024 open together) |
| `src/api.rs` | UniFFI path: `open_stream`, `DocStream::next_chunk`, `doc_sha256`; `open_sink`, `DocSink::write_chunk(&[u8])`, `check`, `finish` |
| `src/abi/` | The only module with `unsafe`: C ABI (`c.rs`), JNI glue (`jni.rs`), `getrusage` (`sys.rs`) |
| `include/rq_bench.h` | Hand-written C header with the pointer contracts (no cbindgen, DL-137) |
| `jvm/` | JVM harness (Kotlin): UniFFI through JNA, JNI with a direct `ByteBuffer`, JNI with a `ByteArray`, both directions; Gradle wrapper and dependency verification |
| `swift/` | Swift harness: UniFFI Swift, C header; `swift/ios/Info.plist` for the simulator app |
| `run.sh`, `merge.mjs`, `merge.test.mjs` | Build, self-checks, one process per case, result files |

New items of the write direction (WP-09 S1, T-04):

| Name in the code | What it does | Source |
|---|---|---|
| `doc::expected(pos, n)` | The document bytes `pos .. pos + n` as one slice of the static table | `src/doc.rs` |
| `doc::sink::Sink` (`new`, `free`, `write_with`, `check`, `finish`, `copied`, `received`) | The bounded sink; `Debug` writes counts only | `src/doc/sink.rs` |
| `doc::sink::WriteError` (`Limit`, `Data`, `Copy`), `SinkError` (`Data`, `Incomplete`) | Why a write, a check or the finish failed | `src/doc/sink.rs` |
| `Registry::open_sink`, `with_sink`, `copied` | Sinks in the handle table; `copied` for both kinds | `src/registry.rs` |
| `api::open_sink`, `api::DocSink` (`write_chunk`, `check`, `finish`, `copied_bytes`) | The UniFFI write path (`&[u8]` argument) | `src/api.rs` |
| `abi::E_DATA` (-6), `abi::sink_code`, `abi::write_code` | The new status code and the error mapping | `src/abi/mod.rs` |
| `abi::fault_point`, `abi::inject_panic` (crate-private; the hook exists only with `cfg(test)`) | Panic injection for the guard tests | `src/abi/mod.rs` |
| `rq_bench_open_sink`, `rq_bench_write`, `rq_bench_sink_check`, `rq_bench_sink_finish`, `RQ_BENCH_E_DATA` | The C ABI of the write direction | `src/abi/c.rs`, `include/rq_bench.h` |
| `NativeBench.openSink`, `writeDirect`, `writeArray`, `sinkCheck`, `sinkFinish`, `E_DATA` | The JNI functions of the write direction | `src/abi/jni.rs`, `jvm/.../NativeBench.kt` |
| `--direction read\|write` | Harness option (JVM and Swift); default `read` | `jvm/.../Main.kt`, `swift/main.swift` |
| `RQ_FFI_DIRECTIONS` | `run.sh`: the directions to run; default `read write` | `run.sh` |
| `--load-start`, `--load-end`; case members `direction`, `copies_per_byte`; result member `load` | `merge.mjs` additions; all optional, the WP-04 files merge to the same output | `merge.mjs` |

## Interface

Read direction (Rust to Kotlin or Swift; WP-04):

| Path | Calls per chunk | Copies of each document byte | Live copies of a chunk |
|---|---|---|---|
| `uniffi-kotlin` | `nextChunk()`: clone handle, method, `rustbuffer_free` (3 JNA calls) | 3: slice to `Vec` (Rust); `Vec` to `RustBuffer` (UniFFI `Vec<T>::write`, byte by byte); `RustBuffer` to `ByteArray` (`FfiConverterByteArray.read`) | 2 during the call; then 1 `ByteArray` per chunk that stays until the collector frees it |
| `jni-direct` | `NativeBench.readDirect(handle, ByteBuffer)`: `isReadOnly` in Kotlin, then the JNI function, which calls `isReadOnly()` again | 1: Rust writes into the direct buffer memory | 1 (the reused buffer) |
| `jni-bytearray` | `readArray(handle, ByteArray)` | 1: `SetByteArrayRegion` from the Rust slice | 1 (the reused array) |
| `uniffi-swift` | `nextChunk()`: clone handle, method | 4: slice to `Vec`; `Vec` to `RustBuffer`; `readBytes` to `[UInt8]`; `Data(...)` | 3 during the call (`RustBuffer`, `[UInt8]`, `Data`); then 1 `Data`, freed when the harness drops it |
| `c-swift` | `rq_bench_read(h, buf, cap, &n)` | 1: Rust writes into a Swift-owned buffer | 1 (the reused buffer) |

"Live copies" counts the buffers that hold the bytes of one chunk at the same time, without the document itself (a static table in Rust). It is counted from the code: `src/api.rs`, UniFFI 0.32.2 `Vec<T>::write` (the source `Vec` lives until the write ends), and the generated `FfiConverterByteArray.read` and `liftFromRustBuffer` (Kotlin), `FfiConverterData.read`, `readBytes` and `lift` (Swift).

Write direction (Kotlin or Swift to Rust; WP-09 S1). The harness fills one reused buffer with the next chunk (not timed: this is the network side), then calls the write (timed), then the check (not timed):

| Path | Calls per chunk | Copies of each document byte | Live copies of a chunk |
|---|---|---|---|
| `uniffi-kotlin` | `writeChunk(ByteBuffer)`: clone handle, method (2 JNA calls); `Native.getDirectBufferPointer` (1 JNA call); one new `ForeignBytes.ByValue` structure (native memory) per call | 1: the `&[u8]` slice into the sink buffer (Rust). The binding copies none: `FfiConverterByRefBytes.lower` passes `remaining()` and the address of the direct buffer | 2 (the reused direct buffer, the sink buffer) |
| `jni-direct` | `NativeBench.writeDirect(handle, ByteBuffer, len)` | 1: Rust copies from the direct buffer memory into the sink buffer | 2 (the reused buffer, the sink buffer) |
| `jni-bytearray` | `writeArray(handle, ByteArray, len)` | 1: `GetByteArrayRegion` straight into the sink buffer | 2 (the reused array, the sink buffer) |
| `uniffi-swift` | `writeChunk(bytes: Data)`: clone handle, method | 1: the `&[u8]` slice into the sink buffer (Rust). The binding copies none: `FfiConverterByRefBytes.lower` runs the call inside `Data.withUnsafeBytes` | 2 (the reused `Data`, the sink buffer) |
| `c-swift` | `rq_bench_write(h, buf, len)` | 1: Rust copies from the Swift-owned buffer into the sink buffer | 2 (the reused buffer, the sink buffer) |

The write copies are counted at run time by the sink (`rust_copied_bytes`, must equal the size); `glue_copied_bytes` is 0 for every write path, counted from the generated code (`FfiConverterByRefBytes` in `ffi_bench.kt` and `ffi_bench.swift` of UniFFI 0.32.2) and from `src/abi/jni.rs`. The sink buffer stands for the bounded buffer of the core: a real core copies the bytes there once, as here.

UniFFI 0.32.2 and `&[u8]` arguments (checked in the generated code and by the self-checks):

- Kotlin: the type is `java.nio.ByteBuffer`, and it must be direct (`require(value.isDirect)`; a heap buffer throws `IllegalArgumentException`). The binding sends `remaining()` bytes from the start of the buffer memory, not from its position: a buffer with position 4 sends the bytes at address 0 to 3. The self-check proves this; the harness keeps the position at 0.
- Swift: the type is `Data`; a `Data` slice sends its own bytes. The length is an `Int32` (`ForeignBytes.len`): the generated `Int32(count)` traps for 2 GiB or more.
- Rust: the scaffolding gets `ForeignBytes` (pointer and `i32` length) and gives the function a borrowed `&[u8]` with no copy. A null pointer with a length above 0, or a negative length, panics in `ForeignBytes::as_slice`; the scaffolding catches the panic and the binding throws.

C ABI rules (`include/rq_bench.h`):

- `RqBenchStream *` is an opaque handle: a key of the handle table, never a memory address. A null, closed, stale or forged handle gives `RQ_BENCH_E_HANDLE` (-1). `rq_bench_close` twice gives `RQ_BENCH_E_HANDLE` the second time, not a double free.
- `rq_bench_read` writes at most `min(chunk, cap)` bytes; `cap == 0` gives `RQ_BENCH_E_ARG`; a null `buf` or `out_len` gives `RQ_BENCH_E_NULL`. The end gives `RQ_BENCH_END` with `*out_len == 0`, also on every later call.
- The header has the pointer contracts of the Rust `# Safety` sections (review L-5): each pointer is NULL or valid for the stated writes for the whole call, no other thread uses that memory during the call, `buf` and `out_len` do not overlap, the library keeps no pointer. The test `header_has_the_pointer_contracts` keeps the header and `src/abi/c.rs` the same.
- No panic crosses the boundary: every exported function (C and JNI) runs in `catch_unwind` and gives `RQ_BENCH_E_PANIC`. The release profile keeps `panic = "unwind"`.
- `rq_bench_close` returns `int32_t` (the contract does not name a return type).
- `chunk` is `1..=65536`; `size` is at most 256 MiB. A bad value gives a null handle. The UniFFI `open_stream` has no error in the contract, so a bad value gives a stream that is already at its end.

Write direction (`include/rq_bench.h`, `src/abi/c.rs`, `src/doc/sink.rs`):

- `rq_bench_open_sink(size, chunk)` gives the handle of a sink, with the same limits as `rq_bench_open`. Streams and sinks share the 1024 slots. A stream handle in a sink call, or a sink handle in a stream call, gives `RQ_BENCH_E_HANDLE`.
- `rq_bench_write(s, buf, len)` copies all `len` bytes into the sink buffer during the call, or nothing, and keeps no pointer. `len` must be `1..=free`: the unchecked room of the sink buffer (`chunk` bytes) and at most the rest of the document. `len == 0` or a larger `len` gives `RQ_BENCH_E_ARG` before any byte is read, so a length above `isize::MAX` is refused too. A null `buf` gives `RQ_BENCH_E_NULL`, also with `len == 0` (the read refuses a null buffer the same way).
- `rq_bench_sink_check(s)` compares the pending bytes with the document rule at their position, adds them to the SHA-256 of the sink and empties the buffer. A wrong byte gives `RQ_BENCH_E_DATA` (-6), and every later write, check and finish gives it too (fail closed).
- `rq_bench_sink_finish(s, out, cap)` writes the SHA-256 of the received document when all bytes are written and checked; else `RQ_BENCH_E_ARG`.
- `rq_bench_copied` counts the bytes copied into a sink as well.
- Pointer contracts in the header: `buf` is NULL or valid for reads of `len` bytes, and does not point into memory that the library owns (the test `header_write_exports_have_their_contracts`).
- Panic guard: a test-only hook (`abi::fault_point`, compiled only with `cfg(test)`) panics inside each new export. The tests `abi_write_panic_guard` check `RQ_BENCH_E_PANIC` (or a null handle) and that the next call on the same handle answers; the panic in `rq_bench_write` happens while the table lock is held, so the test also covers the take-over of a poisoned lock.
- Memory: one sink buffer of `chunk` bytes (at most 64 KiB) per open sink, so at most 64 MiB for 1024 sinks.

JNI rules (`src/abi/jni.rs`):

- `readDirectRaw` gives `E_NULL` for a null buffer and `E_ARG` for a read-only buffer (review L-1): JNI `GetDirectBufferAddress` gives the address of a read-only direct buffer too. It calls `ByteBuffer.isReadOnly()` through a method id that it looks up once (the boot class loader never unloads `ByteBuffer`). A heap buffer gives `E_JNI` (no address).
- The Kotlin wrapper `NativeBench.readDirect` checks `isReadOnly` before the native call. The self-check calls both, also with a read-only heap buffer and a null buffer (through reflection).
- `writeDirect(handle, ByteBuffer, len)` reads `len` bytes from address 0 of a direct buffer (it ignores the position and the limit, as `readDirectRaw` does). It refuses what the read refuses: a negative handle (`E_HANDLE`), a null buffer (`E_NULL`), `len <= 0` or above the capacity or the free part of the sink (`E_ARG`), a heap buffer (`E_JNI`, no address). A read-only direct buffer is accepted, because the call only reads it.
- `writeArray(handle, byte[], len)` copies `len` bytes from index 0 with `GetByteArrayRegion` straight into the sink buffer; a null array gives `E_NULL`, `len` above the array length `E_ARG`. As `readArray`, the JNI copy runs while the table lock is held (benchmark only; the ADR-002 note "no JNI call while a core lock is held" is for the SDK, and a product that keeps this shape needs a lock per stream or an extra copy).
- `sinkCheck(handle)` and `sinkFinish(handle, byte[] out)` map `rq_bench_sink_check` and `rq_bench_sink_finish`. No write function keeps a pointer or a reference after the call.

## Method

- Each case runs in a new process: 200 warm-up documents, then 1000 measured documents of 1 MiB, in 16 KiB or 64 KiB chunks.
- The time of a document is the sum of the timed segments: open, each read (also the last read, which reports the end) and close. The SHA-256 update of a chunk is between two segments and is not timed. Write direction: open, each write and close; the fill of the reused buffer, its SHA-256 update and the sink check are between two segments and are not timed. Each segment includes one clock-read pair. Clocks: `System.nanoTime` (JVM, ART) and `clock_gettime_nsec_np(CLOCK_UPTIME_RAW)` (Swift); on Apple silicon both have steps of about 41.7 ns (24 MHz).
- `median_ns` and `p95_ns`: nearest rank over the 1000 document times. `chunk_median_ns`: nearest-rank median of the reads that returned data (write direction: of the writes).
- `direction`: `read` or `write`. `copies_per_byte` is `copied_bytes / size` (written by `merge.mjs` for every case with a `direction`).
- `copied_bytes = rust_copied_bytes + glue_copied_bytes` for one document. `rust_copied_bytes` is counted at run time (`copied_bytes()` / `rq_bench_copied` / `NativeBench.copied`, must equal the size). `glue_copied_bytes` are the copies inside the generated UniFFI code, counted from the generated sources and multiplied by the bytes the harness received (must equal the size). `Vec` growth inside `Vec<T>::write` can move the buffer again; that move is not counted (it depends on the allocator). `merge.mjs` refuses a split that does not add up.
- `rss_delta_kib`: `getrusage(RUSAGE_SELF).ru_maxrss` after the measured documents minus before the warm-up, in KiB (bytes on Darwin, KiB on Linux and Android). It is a peak, so it shows growth only. The JVM reads it through JNI (`NativeBench.peakRssBytes`).
- SHA-256: each harness hashes every document with the platform (Java `MessageDigest`, Swift `CryptoKit`) and compares it with the Rust digest; it also compares the Rust digest with a digest of the formula computed on the platform. Write direction: the sink checks every byte against the document rule, and the harness compares the SHA-256 of the sink, the platform SHA-256 of the bytes it sent and the expected digest. A mismatch stops the run (exit 1), and `merge.mjs` refuses a case without `sha256_ok: true`, cases with different `docs`, a bad `direction` and a second case with the same path, direction and chunk.
- Bounds: the harnesses refuse a chunk outside `1..=65536`, a size outside `1..=256 MiB` and more than 2^24 chunk times (usage error, no buffer is made).
- Self-checks before the cases: null, negative, forged and closed handles; close twice; a heap `ByteBuffer`; a read-only direct and heap `ByteBuffer`; a null `ByteBuffer`; a buffer of 0 bytes; the short last chunk; the end; the UniFFI call after `close` (an `IllegalStateException`). Write direction: the same handle cases; a stream handle in a write and a sink handle in a read; `len` 0, negative, above the buffer, above the chunk, above the end of the document; a null buffer and a null array (through reflection); a heap `ByteBuffer`; a read-only direct `ByteBuffer` (accepted); a full sink buffer; a wrong byte (`E_DATA`, then on every later call); finish before the end and with a short digest array; the UniFFI sink with a heap buffer, 0 bytes, too many bytes, after `close`, and the position rule above (Kotlin) or a `Data` slice (Swift).

## Dependencies

| Component | Version | License | Use |
|---|---|---|---|
| `uniffi` (and `uniffi_*`) | =0.32.2 | MPL-2.0 (approved exception, benchmark only) | UniFFI path; `uniffi-bindgen` (feature `bindgen`) |
| `jni` | =0.22.4 | MIT OR Apache-2.0 | JNI glue |
| `proptest` | =1.11.0 | MIT OR Apache-2.0 | Property test (dev) |
| JNA `net.java.dev.jna:jna` | 5.19.1 (`.jar` on the JVM, `.aar` on Android) | Apache-2.0 option of LGPL-2.1+ OR Apache-2.0 | UniFFI Kotlin runtime |
| Kotlin Gradle plugin | 2.4.20 | Apache-2.0 | Local toolchain |
| Gradle | 9.9.1 (wrapper) | Apache-2.0 | Local toolchain |

Every transitive crate is MIT, Apache-2.0, `Unlicense OR MIT`, Unicode-3.0 or MPL-2.0 (`uniffi*` only). The crate has its own `[workspace]` and `Cargo.lock` (DL-084) and the toolchain pin 1.99.1 (`rust-toolchain.toml`). The write direction of WP-09 S1 adds no dependency and does not change `Cargo.lock`.

Supply chain of the JVM harness (review L-3):

- `jvm/gradlew` starts Gradle 9.9.1 (DL-188; the evidence runs of WP-04 used 9.7.1). `gradle-wrapper.properties` has `distributionSha256Sum` (`d8a18a7a…`, from `services.gradle.org`), so the wrapper refuses another distribution. `gradle-wrapper.jar` is not changed: it has the published SHA-256 of the 9.7.1 wrapper (`7a9ce74c…`).
- `jvm/gradle/verification-metadata.xml` has the SHA-256 of every plugin, library and POM of the build (`--write-verification-metadata sha256`). Gradle stops when an artifact differs. The values came from the lab Gradle cache; the SHA-1 of the JNA jar and AAR, `kotlin-stdlib` and `annotations` were the same as on Maven Central (checked 2026-11-08). To add an artifact, run `./gradlew --write-verification-metadata sha256 installDist` with the `run.sh` properties and review the diff.

Lab tools (not in the repository): NDK r30 (`ndk;30.0.16248370`, 2.8 GB) and build-tools 37.0.0 (192 MB), installed into the lab SDK with `sdkmanager`.
