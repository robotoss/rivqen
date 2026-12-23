# FFI boundary

The FFI boundary connects the Rust core to Kotlin and Swift. It is the most safety-critical code in Rivqen, because the compiler cannot check memory rules across languages.

**Status:** <Badge type="tip" text="FACT" /> for the built parts (§7 to §11; WP-09). <Badge type="info" text="DESIGN" /> for the rules of §2 to §5 that the SDKs implement (WP-10, WP-11). [ADR-002](/engineering/architecture/adr/ADR-002-ffi-technology), [ADR-009](/engineering/architecture/adr/ADR-009-streaming-abi) and [ADR-019](/engineering/architecture/adr/ADR-019-ffi-abi) are Accepted (H-135, H-171 to H-173). Planned API — not released.

[[toc]]

## 1. Options

| Option | How it works | Strengths | Weaknesses |
|---|---|---|---|
| **UniFFI** | Generates Kotlin and Swift bindings from Rust definitions | Typed API, less hand-written glue, async support, used in production by Mozilla | Byte buffers are serialized/copied per call; generated code size |
| **C ABI + JNI + Swift wrapper** | Hand-written `extern "C"` functions | Full control of memory and copies | More `unsafe`, more glue code, more review |
| **Hybrid** | UniFFI for the control plane; small C ABI for document bytes | Typed API where it matters, control where copies matter | Two mechanisms to maintain |

<Badge type="tip" text="FACT" /> The human chose the **hybrid** (option 3) in [ADR-002](/engineering/architecture/adr/ADR-002-ffi-technology) (H-135, 2026-11-09), after the benchmark of §6. UniFFI carries the control plane. A narrow C ABI byte channel carries the document bytes in both directions (JNI on Android, a C header in Swift). [ADR-019](/engineering/architecture/adr/ADR-019-ffi-abi) gives the ABI of the two parts (H-171 to H-173). The first text of this section ("start with UniFFI; add the C ABI only for a real cost") is older than ADR-002 and is not in force.

<Badge type="tip" text="FACT" /> The UniFFI version is `=0.32.2` with `default-features = false` (H-164, root `Cargo.toml`). Every `uniffi*` crate is MPL-2.0. The generated Kotlin code needs JNA at run time. The license rules for the crates, for JNA and for the generated Kotlin and Swift code (H-178) are in [Third-party dependencies](/legal/third-party) §2 and §4.

## 2. Ownership rules

| ID | Rule |
|---|---|
| `FFI-01` | Every object that crosses the boundary is an **opaque handle** with an explicit `free`/`close`. Kotlin uses `AutoCloseable` + a `Cleaner` as a safety net. Swift uses `deinit`. |
| `FFI-02` | A handle is valid until it is closed: `rq_stream_close` for a stream, `shutdown` for an engine or a store object (H-176). A call on a closed handle gives a defined result: `CLOSED` in the byte channel; an empty action list for a closed session ([core API](/engineering/core/api) §2 rules 4 and 5); the fixed result of ADR-019 §5 for an engine object that is closed. It never crashes. (ADR-019 Q-A/3: no catalog code has the category `Cancelled`.) |
| `FFI-03` | Byte buffers have one owner. The receiver copies or takes ownership; the sender never reads the buffer after the transfer. |
| `FFI-04` | Strings cross as UTF-8 with explicit length. No NUL-terminated assumptions. |
| `FFI-05` | No panic crosses the boundary. Every exported function catches unwinding and returns an error. Release builds still keep this guard. |
| `FFI-06` | Callbacks from Rust into Kotlin/Swift are not used for the main flow. The core returns actions instead. |
| `FFI-07` | The exported symbol list is minimal and versioned. Tests and debug functions are not exported in release builds. |
| `FFI-08` | The core checks an ABI version number at engine creation. A mismatch is a hard error. |

## 3. Threading

| Platform | Rule |
|---|---|
| Kotlin | Calls into the core happen on the engine's single-threaded dispatcher. The JNI environment is never cached across threads. |
| Swift | Calls happen inside the engine `actor`. Values returned to the main actor are value types. |
| Rust | Core types used across threads are `Send`. Session state is not shared across threads without a lock. |

## 4. Error transport

Errors cross the boundary as a typed enum with a stable numeric code, a category and a redacted message. See [Errors](/engineering/core/errors). The message never contains URLs with query strings, headers, cookies or HTML.

## 5. Verification

| Test | Tool |
|---|---|
| Use after close, double close, close during a call | Kotlin and Swift unit tests; Rust tests with Miri on the handle table |
| Unwinding guard | Test that injects a panic in each exported function |
| Leak check | Android: LeakCanary in instrumented tests; iOS: Instruments Leaks; Rust: counters per handle type |
| Concurrency | Stress test with cancel during every action type |
| Fuzz | `cargo fuzz` targets on every exported function that takes bytes |

## 6. WP-04 benchmark

<Badge type="warning" text="RESEARCH" /> Data for ADR-002 and Q-06. All numbers are **indicative (H-129)**: Mac host, iOS simulator and Android emulator, no device. This section does not choose the ADR-002 option; the human decides it at G2.

### 6.1 What was measured

<Badge type="tip" text="FACT" /> The crate `tools/platform-spikes/ffi-bench` gives a deterministic document of 1 MiB (byte `i` is `(i * 31 + 7) mod 251`) in chunks, pull model ([contract](https://github.com/robotoss/rivqen/blob/main/tools/platform-spikes/CONTRACT.md) §10). Five paths:

| Path | Interface | Copies per byte | Live copies |
|---|---|---|---|
| `uniffi-kotlin` | UniFFI 0.32.2, JNA 5.19.1 | 3 | 2, then 1 garbage |
| `jni-direct` | C ABI through JNI, reused direct `ByteBuffer` | 1 | 1 |
| `jni-bytearray` | C ABI through JNI, reused `ByteArray` | 1 | 1 |
| `uniffi-swift` | UniFFI 0.32.2 | 4 | 3, then 1 |
| `c-swift` | Hand-written C header, Swift-owned buffer | 1 | 1 |

The UniFFI copies: Rust copies the chunk into a `Vec`; UniFFI writes it into a `RustBuffer`; Kotlin copies the buffer into a new `ByteArray`; Swift copies it into a `[UInt8]` and then into a new `Data`. The C ABI paths copy once, from the Rust document into memory that the caller owns. Each `nextChunk` of UniFFI Kotlin makes three JNA calls (clone handle, method, free buffer). The result files split the copies into `rust_copied_bytes` (counted by Rust at run time) and `glue_copied_bytes` (counted from the generated UniFFI code).

"Live copies" is the number of buffers that hold the bytes of one chunk at the same time (counted from the code; the document itself is a static table). In Rust, UniFFI writes the `Vec` into a new buffer while the `Vec` is still alive (2); growth of that buffer can add a short-lived third one. Kotlin holds the `RustBuffer` and the new `ByteArray` (2), frees the `RustBuffer`, and leaves one `ByteArray` per chunk to the garbage collector. Swift holds the `RustBuffer`, the `[UInt8]` and the `Data` (3); reference counting frees the `Data` when the caller drops it. The C ABI paths write into one buffer that the caller reuses (1).

Method: one process per case; 200 warm-up and 1000 measured documents; document time is the sum of the open, read and close calls (the SHA-256 update between reads is not timed); nearest-rank median and p95; peak RSS from `getrusage` (`ru_maxrss`), measured documents and warm-up together. Every document is checked with SHA-256 against the Rust digest. Details: [`ffi-bench/README.md`](https://github.com/robotoss/rivqen/blob/main/tools/platform-spikes/ffi-bench/README.md).

| Target | How it runs |
|---|---|
| `host-jvm` | Kotlin 2.4.20 on JDK 21.0.11 (`-Xmx512m`, default collector) |
| `host-swift` | Swift 6.4.2 (`-O`), command-line program |
| `ios-sim-27.0` | The same Swift code as an app (iOS 18.0 and later) on the lab simulator `rivqen-p2-ffi-27.0` (iPhone 16 Pro, iOS 27.0 24A434); one `simctl launch` per case |
| `android-37` | The same Kotlin code as DEX (d8 9.2.4) under `app_process` on ART, emulator `rivqen-p2-api37` (Android 17, `CE2A.260420.051.A3`, 4 KB pages, heap growth limit 192 MB); library from `cargo ndk` with NDK r30, `LOAD` segments aligned to 16 KB |

Set-up: Apple M4 Pro (14 cores), macOS 26.6.2, Rust 1.99.0, UniFFI 0.32.2, Xcode 27.2, 2026-11-08. Other projects of the user ran mutation tests on the Mac. One-minute load average at the start and end of each target: `android-37` 25 and 22, `host-jvm` 26 and 33, `host-swift` 47 and 50, `ios-sim-27.0` 217 and 254.

S2 review fixes (S1 security review): the JNI read refuses a read-only direct `ByteBuffer` (L-1), so `jni-direct` now calls `ByteBuffer.isReadOnly()` once per read from Rust and once from Kotlin. The JVM harness builds with a Gradle wrapper that checks the distribution SHA-256 and with dependency verification metadata (L-3). The C header has the pointer contracts (L-5).

### 6.2 Results

<Badge type="tip" text="FACT" /> Indicative (H-129). Time per 1 MiB document in µs; per-chunk median in µs; RSS Δ in MiB. Files: `evidence/spikes/wp-04/ffi/android-37.json`, `host-jvm.json`, `host-swift.json`, `ios-sim-27.0.json`.

Android 17 emulator, ART:

| Path | Chunk | Median | p95 | Chunk | RSS Δ |
|---|---|---|---|---|---|
| `uniffi-kotlin` | 16 KiB | 2370 | 4132 | 23.8 | 5.9 |
| `uniffi-kotlin` | 64 KiB | 1685 | 2348 | 77.1 | 4.9 |
| `jni-direct` | 16 KiB | 25.2 | 31.9 | 0.38 | 1.1 |
| `jni-direct` | 64 KiB | 38.1 | 49.3 | 2.29 | 0.8 |
| `jni-bytearray` | 16 KiB | 22.0 | 43.9 | 0.33 | 0.8 |
| `jni-bytearray` | 64 KiB | 24.5 | 47.6 | 1.50 | 0.4 |

JVM (Mac host, HotSpot):

| Path | Chunk | Median | p95 | Chunk | RSS Δ |
|---|---|---|---|---|---|
| `uniffi-kotlin` | 16 KiB | 834 | 7155 | 12.7 | 368 |
| `uniffi-kotlin` | 64 KiB | 476 | 3668 | 29.1 | 336 |
| `jni-direct` | 16 KiB | 30.6 | 106 | 0.46 | 2.6 |
| `jni-direct` | 64 KiB | 27.5 | 73.5 | 1.67 | 1.6 |
| `jni-bytearray` | 16 KiB | 21.2 | 74.8 | 0.33 | 1.3 |
| `jni-bytearray` | 64 KiB | 22.6 | 47.6 | 1.42 | 0.5 |

Swift (Mac host):

| Path | Chunk | Median | p95 | Chunk | RSS Δ |
|---|---|---|---|---|---|
| `uniffi-swift` | 16 KiB | 496 | 1793 | 7.71 | 0.4 |
| `uniffi-swift` | 64 KiB | 409 | 1399 | 25.4 | 1.4 |
| `c-swift` | 16 KiB | 12.2 | 31.8 | 0.21 | 0.1 |
| `c-swift` | 64 KiB | 13.2 | 40.5 | 0.83 | 0.1 |

iOS 27.0 simulator:

| Path | Chunk | Median | p95 | Chunk | RSS Δ |
|---|---|---|---|---|---|
| `uniffi-swift` | 16 KiB | 982 | 1102 | 15.1 | 0.4 |
| `uniffi-swift` | 64 KiB | 691 | 773 | 42.4 | 0.5 |
| `c-swift` | 16 KiB | 10.7 | 11.1 | 0.17 | 0.0 |
| `c-swift` | 64 KiB | 12.1 | 13.0 | 0.75 | 0.0 |

Copied bytes per document: 3 MiB (`uniffi-kotlin`: 1 MiB Rust, 2 MiB glue), 4 MiB (`uniffi-swift`: 1 MiB Rust, 3 MiB glue), 1 MiB (C ABI paths, Rust only).

<Badge type="tip" text="FACT" /> Repeatability: in S1 (load average 13 to 15, four host runs) the medians of a case differed by at most 12 % and the p95 values by up to 2.6 times. In S2 the host p95 values are 3 to 9 times the medians because the load changed during the runs; use the medians. A first S2 run at load average 300 (host) and 600 (simulator) gave medians within 15 % of these for every case.

<Badge type="tip" text="FACT" /> **16 KB pages (supplementary, H-133).** One run on the human's own emulator (Play image `sdk_gphone16k_arm64`, Android 17, API 37, `PAGE_SIZE` 16384), with the same harness: both 16 KB aligned libraries load and the self-check passes; UniFFI Kotlin 6,678 µs, JNI `ByteArray` 39 µs and JNI direct buffer 69 µs median per 1 MiB in 16 KiB chunks (load average 14–16). It is not the main Android result (another image than the lab AVD): `evidence/spikes/wp-04/ffi/android-37.2-16k.json`.

### 6.3 Observations

<Badge type="tip" text="FACT" /> Measured on the Mac host, the iOS simulator and the Android emulator:

1. The C ABI paths move 1 MiB in 11 to 38 µs on every target. A read costs about the time of the copy itself.
2. UniFFI 0.32.2 is about 15 to 110 times slower per document than the C ABI path of the same runtime. Most of the cost is in Rust: a separate S1 measurement of the UniFFI lowering of `Option<Vec<u8>>` took 5.8 µs per 16 KiB and 20.5 µs per 64 KiB (median of 18 000 calls), against 0.2 µs and 1.4 µs for the `Vec` copy. UniFFI 0.32.2 writes a `Vec<u8>` element by element (`uniffi_core` 0.32.2, `src/ffi_converter_impls.rs`, `impl Lower for Vec<T>`).
3. On ART, UniFFI Kotlin is about 3 times slower than on HotSpot (2370 µs against 834 µs at 16 KiB); the JNI paths are about as fast as on the host.
4. Memory (Q-06). On HotSpot, the UniFFI path made the peak RSS grow by about 330 to 375 MiB in every run (S1 and S2): each document leaves about 1 MiB of `ByteArray` garbage (one per chunk), and the collector grows the heap toward the `-Xmx512m` limit. On ART, the same path grew by 4.9 to 5.9 MiB: the runtime collects the garbage in a heap with a 192 MB growth limit, so the garbage costs time (included in item 3), not resident memory. The JNI paths reuse one buffer and grew by less than 3 MiB on both runtimes. On Swift (host and simulator), both paths grew by less than 2 MiB: reference counting frees each `Data` at once, so the 3 live copies are short-lived.
5. The read-only check of L-1 costs one JNI call into Java per read: the `jni-direct` read median is above `jni-bytearray` by 0.13 µs on HotSpot (0.46 against 0.33 µs) and by 0.05 µs on ART (0.38 against 0.33 µs). In S1, without the check, `jni-direct` was the faster path (0.29 µs). At 64 KiB on ART, `jni-direct` is slower than `jni-bytearray` (2.29 against 1.50 µs per read); the cause is not known.
6. In the simulator, `c-swift` is as fast as on the host, and `uniffi-swift` takes about twice the host time in both S2 runs (load average 600 and 217); the cause is not known (the simulator uses the libraries of the iOS runtime, not of macOS).
7. Larger chunks help UniFFI (fewer calls) and do not help the C ABI paths (the copy dominates).

<Badge type="warning" text="RESEARCH" /> Open: device numbers in WP-09 (H-129); a run on a 16 KB page image (the libraries are aligned, but the API 37 image used here has 4 KB pages). `run.sh` has an opt-in path for one supplementary run on the human's 16 KB emulator (`android-<sdk>-16k.json`, not the main result); it is not run yet. Whether a later UniFFI release writes `Vec<u8>` in one copy: not checked (NOT FOUND for 0.32.2).

### 6.4 The direction into the core (WP-09 S1)

<Badge type="tip" text="FACT" /> WP-09 S1 task T-04 added the write direction (Kotlin or Swift into Rust) to the benchmark: C ABI `rq_bench_write` (JNI `writeDirect` with a direct `ByteBuffer`, `writeArray` with a `ByteArray`; Swift through the C header) and UniFFI 0.32.2 `DocSink::write_chunk(&[u8])`. Contract: [CONTRACT §10](https://github.com/robotoss/rivqen/blob/main/tools/platform-spikes/CONTRACT.md). Files: [host-jvm.json](https://github.com/robotoss/rivqen/blob/main/evidence/spikes/wp-09/ffi/host-jvm.json), [host-swift.json](https://github.com/robotoss/rivqen/blob/main/evidence/spikes/wp-09/ffi/host-swift.json).

Mac host (Apple M4 Pro), 1 MiB, 200 warm-up and 1000 measured documents, 1-minute load average 14.5 to 17.7, 2026-11-30. Indicative (H-129). Median µs per document:

| Path | Read 16K | Read 64K | Write 16K | Write 64K |
|---|---|---|---|---|
| `uniffi-kotlin` | 1267.7 | 787.9 | 360.9 | 113.7 |
| `jni-direct` | 30.6 | 25.3 | 21.3 | 22.0 |
| `jni-bytearray` | 21.5 | 21.6 | 34.5 | 25.0 |
| `uniffi-swift` | 1063.9 | 740.8 | 16.7 | 25.8 |
| `c-swift` | 14.2 | 21.2 | 10.5 | 13.7 |

Copies per byte: every write path copies each byte once (the Rust counter; 0 copies in the UniFFI glue, counted from the generated code). The read paths copy 3 (`uniffi-kotlin`), 4 (`uniffi-swift`) and 1 (C ABI) times, as in §6.2.

<Badge type="tip" text="FACT" /> Observations:

1. The C ABI write costs about the same as the C ABI read: the one copy into the core buffer.
2. UniFFI Swift writes with no glue copy (`Data.withUnsafeBytes`) at 1.6 to 1.9 times the C ABI time.
3. UniFFI Kotlin writes with no glue copy, but each call makes JNA objects and three JNA calls: about 5 µs per call at any size, and the peak RSS grew by about 507 MiB at 16 KiB (`-Xmx512m`).
4. UniFFI 0.32.2 takes a Kotlin `&[u8]` as a direct `ByteBuffer` and reads from the start of the buffer memory, not from its position: a buffer with a position other than 0 sends the wrong bytes (the JVM self-check of the benchmark shows it). A product use needs `ByteBuffer.slice()` first.
5. The emulator and the simulator are the quiet run of S3 (H-165).

## 7. The handle table

<Badge type="tip" text="FACT" /> `crates/rivqen-ffi/src/handle.rs` (WP-09 S1, T-02). The table maps opaque 64-bit handles to values (FFI-01, FFI-02). It is safe Rust: a handle is a key of the table, never a pointer (DL-242). The first version was the registry of the WP-04 benchmark (`tools/platform-spikes/ffi-bench/src/registry.rs`, DL-245). The new table differs in four points: the handle is a `u64` on every target, a slot retires at the end of its generation (L-2), the table is generic and has no global instance (one table per engine, ADR-002), and the memory never grows above the capacity.

<Badge type="info" text="DESIGN" /> The table has no lock. The owner of the table (the registry of the byte channel and the engine object of S2) serializes the calls (DL-243).

### 7.1 Handle layout

<Badge type="tip" text="FACT" /> The layout is the same on every target:

| Bits | Field |
|---|---|
| 0 to 23 | Slot index + 1. The value 0 is never given |
| 24 to 62 | Generation of the slot (39 bits) |
| 63 | Always 0 |

- The raw value 0 is never a valid handle.
- A handle is below 2<sup>63</sup>: it is a non-negative Java `long`.
- A new slot starts at generation 0. The first handle of a new table is 1.

### 7.2 Rules

<Badge type="tip" text="FACT" /> Each rule has its tests in `crates/rivqen-ffi/tests/ffi_handle_unit.rs`, `tests/ffi_handle_prop.rs` and the unit tests of `src/handle.rs`.

| Rule | Tests |
|---|---|
| The raw value 0 is never given and is never valid | `ffi_handle_zero_is_invalid`, `ffi_handle_layout` |
| `get`, `get_mut` and `remove` give `None` for a removed handle, an older or newer generation, and a value that the table did not give. A failed call changes nothing | `ffi_handle_stale_*`, `ffi_handle_forged_*` |
| `remove` gives the value once | `ffi_handle_double_remove` |
| A removed slot is used again with the next generation. The first removed slot is used first | `ffi_handle_reuse_new_generation`, `ffi_handle_full_capacity` |
| A remove at generation 2<sup>39</sup> − 1 retires the slot. A retired slot is never used again: no generation wraps (L-2) | `ffi_handle_generation_never_wraps` (unit test in `src/handle.rs`) |
| `insert` gives `None` when `capacity` values are live, when every slot that is not live is retired, or when the memory for a new slot cannot be reserved. The refused value is dropped and the table does not change | `ffi_handle_full_*`, `ffi_handle_drop_of_a_refused_value` |
| A capacity above 2<sup>24</sup> − 1 becomes 2<sup>24</sup> − 1 | `ffi_handle_full_capacity_limit` |
| `new` reserves no memory. The slot list grows in steps (4, then double) and never above the capacity. `remove` reserves no memory | `ffi_handle_memory_never_above_capacity`, `ffi_handle_growth_steps` (unit tests) |
| `Debug` writes the raw handle in hexadecimal, and the counts of the table. It never writes a value | `ffi_handle_debug_exact_text`, `ffi_handle_debug_exact_text_retired` |
| The answers equal a `HashMap` model; no handle is given twice | `ffi_handle_prop_model` |
| No call panics on any raw value | `ffi_handle_prop_no_panic_any_raw` |
| The internal invariants hold after every call (free queue, counts, memory) | `ffi_handle_prop_invariants` (unit test) |

<Badge type="info" text="DESIGN" /> Two tables give the same handle values: a handle of one engine can name a value in the table of another engine. This is not a memory error. <Badge type="tip" text="FACT" /> Since WP-09 S2 the engine object `FfiEngine` holds its own stream registry, so the engine and its handles are in one object (ADR-019 §2, H-171; §10). Keep each handle with the engine that gave it (§8.4 rule 8).

### 7.3 Public items

<Badge type="tip" text="FACT" /> Module `rivqen_ffi::handle`:

| Item | What it does |
|---|---|
| `Handle` | An opaque 64-bit handle (`Copy`, `Eq`, `Hash`, `Ord`). `Debug` writes `Handle(0x…)` with 16 hexadecimal digits |
| `Handle::from_raw(u64)` | The handle of a raw value from a foreign caller. Any value is allowed |
| `Handle::raw()` | The raw value that crosses the boundary |
| `HandleTable<T>` | The bounded table. `Debug` writes `capacity`, `len`, `slots`, `free` and `retired`, never a value |
| `HandleTable::new(capacity)` | An empty table for at most `capacity` live values |
| `HandleTable::capacity()` | The capacity after the limit `MAX_CAPACITY` |
| `HandleTable::insert(value)` | Stores the value and gives its new handle, or `None` (rules above) |
| `HandleTable::get(handle)`, `get_mut(handle)` | The value of a live handle, or `None` |
| `HandleTable::remove(handle)` | The value, once |
| `HandleTable::len()`, `is_empty()` | The number of live values |
| `MAX_CAPACITY` | 16 777 215 (2<sup>24</sup> − 1): the largest capacity |
| `GENERATION_MAX` | 2<sup>39</sup> − 1: the last generation of a slot |

<Badge type="info" text="DESIGN" /> The architect froze the signatures of `new`, `insert`, `get`, `get_mut`, `remove`, `len`, `is_empty`, `from_raw` and `raw` in the [sprint record](/engineering/plan/sprints/WP-09-S1) §2. `capacity`, `MAX_CAPACITY` and `GENERATION_MAX` are additions of T-02.

### 7.4 How to check the table

Run these commands from the repository root:

1. Run the tests: `RUST_TEST_THREADS=4 cargo test -p rivqen-ffi`.
2. Run the tests under Miri: `MIRIFLAGS=-Zmiri-strict-provenance cargo +nightly-2026-11-01 miri test -p rivqen-ffi`.
3. Run the check of DL-242: `sh tools/rust-core/check-unsafe.sh`.

<Badge type="tip" text="FACT" /> Under Miri, each property test runs 4 cases (256 on the host).

## 8. The byte channel

<Badge type="tip" text="FACT" /> `crates/rivqen-ffi/src/abi/` and `crates/rivqen-ffi/include/rivqen_stream.h` (WP-09 S1, T-06). Four C exports move document bytes between a buffer of the foreign caller and a `DocumentStream` ([Streaming](/engineering/core/streaming) §6) that a handle names. Each byte crosses with one copy, during the call (ADR-002 copy budget, ADR-009 option 1). The first version was the C ABI of the WP-04 benchmark (`tools/platform-spikes/ffi-bench/src/abi/c.rs`, DL-245). The new channel differs: the handle is a `u64` of the handle table (§7), not a pointer value; the registry is an object that Rust code makes, not a process-wide global (INV-11); it has a write direction; and a caught panic closes the registry for ever.

<Badge type="tip" text="FACT" /> The names, the status values, the catalog numbers and the registry pointer are the ABI of [ADR-019](/engineering/architecture/adr/ADR-019-ffi-abi) §3 (Accepted, H-171). They are in one module (`src/abi/status.rs`) and in the header, so a change is one edit in each. The platform wrappers use the same four exports. Planned API — not released.

### 8.1 The registry

<Badge type="tip" text="FACT" /> Module `rivqen_ffi::abi`. `StreamRegistry` holds one `HandleTable<DocumentStream>` behind one `Mutex`. The engine and each `FfiStreamChannel` share ownership through `Arc` (H-183). The producer side of the core calls `finish` and `fail` in Rust: the core decides when a document is complete (DL-249).

| Name in the code | What it does |
|---|---|
| `StreamRegistry::new(capacity)` | An empty registry for at most `capacity` live streams (at most `MAX_CAPACITY`). Reserves no memory |
| `StreamRegistry::open(limits)` | Makes an open stream with these `StreamLimits` and gives its `Handle` |
| `StreamRegistry::open_document(bytes, chunk)` | Moves a complete document into a finished read handle without a copy. Each read gives at most one chunk |
| `StreamRegistry::finish(handle)` | The document is complete (`DocumentStream::finish`) |
| `StreamRegistry::fail(handle, code)` | The document failed with this catalog code (`DocumentStream::fail`) |
| `StreamRegistry::copied_bytes(handle)` | The bytes that the stream copied in and out (the metric `ffi_copy_bytes`) |
| `StreamRegistry::live_streams()` | The number of live streams (the leak counter of §5) |
| `StreamRegistry::is_broken()` | `true` after a caught panic or with a poisoned lock. It never changes back |
| `RegistryError::Full` | `open`: the table takes no new stream |
| `RegistryError::UnknownHandle` | The handle names no live stream of this registry |
| `RegistryError::Broken` | A panic was caught before: the registry takes no call |

`Debug` of `StreamRegistry` writes the broken flag and the counts of the table, never a stream or a document byte. It does not wait for the lock. Example: `StreamRegistry { broken: false, table: HandleTable { capacity: 3, len: 1, slots: 1, free: 0, retired: 0 } }`. A held lock writes `table: <busy>`, a poisoned lock `table: <poisoned>`.

### 8.2 The exports

<Badge type="tip" text="FACT" /> Each C export is `extern "C"`, runs its body in `catch_unwind` (DL-244) and returns an `int32_t` status. `RqStreamRegistry *` in C is the `*const StreamRegistry` of Rust.

| Export | What it does |
|---|---|
| `rq_stream_read(registry, handle, buf, cap, out_len)` | Copies at most `min(cap, maxChunkBytes)` bytes of the stream to the start of `buf`. `*out_len` is the count |
| `rq_stream_write(registry, handle, buf, len, out_taken)` | Copies the first bytes of `buf` that fit into the stream (at most `len`). `*out_taken` is the count |
| `rq_stream_close(registry, handle)` | Drops the stream and its buffer. The handle is never valid again |
| `rq_stream_available(registry, handle, out_len)` | `*out_len` is the count of the next read (DL-249). Never gives `END` |

Pointer contracts. They are the `# Safety` sections of the Rust exports and the `Safety:` lines of the header (review L-5). A call that breaks one is undefined behavior:

- `registry` is NULL or points to a live registry that Rust code made, for the whole call.
- `buf` is NULL or valid for writes (`read`) of `cap` bytes or reads (`write`) of `len` initialized bytes. A read accepts fresh storage (H-174). Use only the first `out_len` bytes after `OK`.
- `buf` does not point into the registry or into the buffer of a stream.
- `out_len` and `out_taken` are NULL or valid for one aligned `size_t` write. They do not overlap `buf`.
- No other thread uses `buf`, `out_len` or `out_taken` during the call (`write` lets other threads read `buf`).
- `handle` can be any value.

### 8.3 Status codes

<Badge type="tip" text="FACT" /> `rivqen_ffi::abi::status` and the header (`RQ_STREAM_<name>`). A status of 0 or more says that the stream can still give or take bytes later. A negative status says that it never will, or that the call was wrong. So a failure is never `END` (ADR-009 item 5).

| Name | Value | Meaning |
|---|---|---|
| `OK` | 0 | Bytes moved; the out value is the count (1 or more). `close`: closed |
| `END` | 1 | `read`: the document is complete and read, also on every later read. `write`: the stream is complete |
| `PENDING` | 2 | `read`: no byte now and no end. `write`: the stream is full |
| `CLOSED` | −1 | A closed or unknown handle (FFI-02) |
| `FAILED` | −2 | The producer failed the stream. The out value is the catalog number |
| `INVALID_ARGUMENT` | −3 | A null pointer, a `cap` or `len` of 0, or above `isize::MAX` |
| `PANIC` | −4 | A panic was caught, now or before. Every later call on the registry gives it |

<Badge type="tip" text="FACT" /> The catalog number of `FAILED` is 1 to 20, in the order of `ErrorCode::ALL` (`error_number`; header `RQ_STREAM_ERROR_<code>`, for example `RQ_STREAM_ERROR_TRANSPORT_DISCONNECTED` is 12). A number never changes its code. A code that the table does not know yet reads as 18 (`INTERNAL_ERROR`); a test fails first.

<Badge type="tip" text="FACT" /> When the out pointer is not NULL, the export always writes it: the count with `OK`, the catalog number with `FAILED`, and 0 with every other status (also with `PANIC`).

### 8.4 Rules

<Badge type="tip" text="FACT" />

1. **Order of the checks.** A non-null out pointer gets 0. A null registry gives `INVALID_ARGUMENT`. A broken registry gives `PANIC`. Then the other arguments, the lock and the handle, the stream. A call with a bad argument does not change the stream.
2. **A capacity or a length of 0 is never a wait.** `cap == 0` and `len == 0` give `INVALID_ARGUMENT`, never `PENDING` (DL-249).
3. **Bounds.** `read` forms a slice over `min(cap, available)` bytes and writes only there. `write` forms a slice over `min(len, free)` bytes and reads only there. Neither keeps a pointer after the call (FFI-03).
4. **One copy.** The stream copies each byte once in (`write`) and once out (`read`). The exports make no other copy. `copied_bytes` counts both directions.
5. **The lock.** One `Mutex` of the registry serializes every call. Under the lock the code calls only this crate, `rivqen-stream` and the standard library. The copy between the stream and the foreign buffer runs under the lock: it is a plain memory copy in this process, not a call out of the crate, so DL-243 allows it.
6. **Fail closed.** A panic in an export sets the broken flag of the registry. A panic under the lock also poisons the lock. Both make every later call give `PANIC`; the lock is never taken over (DL-243, DL-244). A payload whose own `Drop` panics is leaked, so no panic leaves the export.
7. **`available` never gives `END`.** At the end it gives `OK` with 0. So a failure before the read that sees the end still reaches the reader (DL-249).
8. **Handles.** A handle of another registry names a stream of this registry when the values are equal (DL-250). Keep each handle with the channel of the engine that supplied it.

<Badge type="info" text="DESIGN" /> A test hook makes a call panic at two points of each export (before the lock, under the lock). The hook is a field of each registry and exists only under `cfg(test)`, so no release build has it and the parallel tests of one binary do not touch each other's registry.

#### Request lifetime

<Badge type="tip" text="FACT" /> Each `SendHttpRequest` opens an input with room for `prefixBufferBytes + maxChunkBytes`. Retry the unwritten suffix after `HttpBodyAvailable`. On this event or `HttpCompleted`, the engine takes a count of the waiting bytes. It reads at most this count in chunks and releases the registry lock before each core call. A concurrent writer cannot extend the loop.

<Badge type="tip" text="FACT" /> The engine puts no head or progress deadline of its own on a request: the core deadlines decide (`ScheduleTimer`, `Tick`; DL-234 (d), DL-274 (3)). The SDK sends `Tick` for the last `ScheduleTimer`. An early tick arms the next deadline. A fallback request, an incomplete streamed answer or a closed core session can leave a writer active. The channel then drops pending and later input without storage until completion, failure, cancellation or the drain deadline: `timeoutFirstByte` after the core stopped reading (DL-262). Expiry removes the input; the core gets no event. Discarded bytes never extend the deadline.

<Badge type="tip" text="FACT" /> A live intercept holds `maxDocumentBytes` + `maxChunkBytes`, as a complete answer does (DL-274 (4)). An answer that cannot fit fails closed. For a complete legacy answer the core can give the head, the whole body and the end together. The registry takes that body or a `LoadDocument` allocation directly. The copy counter starts at zero.

#### Platform calls

<Badge type="tip" text="FACT" /> The header defines `RQ_ABI_VERSION_BASE` (1) and `RQ_ABI_LEGACY_BIT` (0x80000000). Call `FfiEngine::stream_channel()` to get an `abi::FfiStreamChannel` (H-183). Its `address()` gives the registry address as a `u64`. Keep the channel alive through every call that uses the address. Do not explicitly destroy it during a call. Shutdown or release of the engine closes all handles, including detached documents. The registry replaces the table under the lock with a table of zero capacity. It drops the old streams after it releases the lock. No handle value can be reused. A reader that still holds the channel gets `CLOSED` on its next call.

- With feature `jni`, the static methods of `dev.rivqen.NativeStream` map to `Java_dev_rivqen_NativeStream_*`. Pass two Java longs (registry and handle) to `available` and `close`. For `readDirect`, `writeDirect`, `readArray` and `writeArray`, append a direct `ByteBuffer` or a `byte[]`, then two ints (absolute offset and length). Give exclusive access for the call. Offsets start at the buffer base. Use a writable destination. The Kotlin wrapper gets its own private channel from the engine. Its no-argument `close()` waits for running calls before it releases the channel. Later operations give `CLOSED`. The wrapper calls `Reference.reachabilityFence` after each native call. For arrays, JNI validates the entire range and uses `GetByteArrayRegion` or `SetByteArrayRegion` for at most one chunk inside that range. Retry the unwritten suffix of a partial write. Direct buffers avoid the temporary copy. Keep direct memory mapped during the call. Initialize the source bytes before a write. The result is a long with the signed C status in the high word and the out value in the low word. The low word is zero unless the status is `OK` or `FAILED`. Only the native `close` gives the status as an int.
- The Swift initializer `RivqenStream(engine:handle:)` gets its private channel from the engine. Give the call exclusive access to the buffer. For a write, initialize the bytes. For a read, use storage with no initialized values of a non-trivial type. The stream retains the channel and uses `withExtendedLifetime` during each call. Its `read(into:)`, `write(_:)` and `available()` give a `Reply` with the status and out value. Its `close()` gives the status. Import `rivqen_stream.h` in the bridging header.

<Badge type="tip" text="FACT" /> If the JVM array copy fails or panics after a read consumes bytes, the JNI wrapper fails the stream with `INTERNAL_ERROR` (DL-278). A copy error gives `INVALID_ARGUMENT` with zero bytes. The next read of the live stream gives `FAILED`. A panic also breaks the registry permanently (DL-244). The call gives `PANIC` with zero bytes. All later calls on any handle of this registry give `PANIC`. Use one reader per stream.

### 8.5 Tests

<Badge type="tip" text="FACT" /> `crates/rivqen-ffi/tests/ffi_stream_unit.rs`, `tests/ffi_stream_prop.rs`, `tests/ffi_header.rs` and `src/abi/tests.rs` (the tests that need the hook).

| Rule | Tests |
|---|---|
| `read`: bytes, at most `cap` and the chunk, `PENDING`, `END` again, a failure is never `END`, a fail after `END` has no effect | `ffi_stream_read_*` |
| `read`: `cap` 0, a null pointer, `cap` above `isize::MAX` give `INVALID_ARGUMENT` | `ffi_stream_read_cap_zero_is_invalid_argument`, `ffi_stream_read_null_pointer_is_invalid_argument`, `ffi_stream_read_cap_over_isize_max_is_invalid_argument` |
| `write`: backpressure, only `len` bytes, `END` after `finish`, `FAILED` after `fail`, `len` 0, a null pointer, `len` above `isize::MAX` | `ffi_stream_write_*` |
| Closed, old and forged handles; close twice; a null registry | `ffi_stream_closed_handle_*`, `ffi_stream_double_close`, `ffi_stream_forged_handle`, `ffi_stream_null_registry` |
| `available` is the count of the next read and never `END` | `ffi_stream_available_*` |
| A panic in each export gives `PANIC` and closes the registry; a poisoned lock; the hook is per registry | `ffi_stream_panic_guard_*` |
| One copy per byte and direction | `ffi_stream_one_copy` |
| Engine drop or handle close during reads through the channel | `channel_reader_races_engine_drop_or_handle_close` |
| JNI array copy failure and panic after a read | `failed_region_copy_invalidates_remaining_document`, `region_copy_panic_breaks_registry_for_all_handles` |
| One producer thread and one reader thread | `ffi_stream_two_threads` |
| The catalog numbers and the status values | `ffi_stream_error_numbers_cover_the_catalog`, `ffi_stream_status_values` |
| A full registry; a chunk of 0 fails closed; `Debug` texts | `ffi_stream_registry_full`, `ffi_stream_zero_chunk_fails_closed`, `ffi_stream_registry_debug_exact_text`, `ffi_stream_registry_error_debug_exact_text` |
| Any write sizes, `cap` values and interleaving: the bytes are equal | `ffi_stream_prop_bytes_equal` |
| Any call order, also bad arguments and forged handles: no panic, the model holds | `ffi_stream_prop_any_call_order_no_panic` |
| The header equals the Rust source: constants, declarations, pointer contracts | `ffi_header_*` |

<Badge type="tip" text="FACT" /> Under Miri, each property test runs 4 cases (256 on the host) and the thread test moves 300 bytes (64 KiB on the host). `ffi_stream_panic_guard_payload_drop_panics` does not run under Miri: it leaks a payload on purpose.

### 8.6 How to check the byte channel

Run these commands from the repository root:

1. Run the tests: `RUST_TEST_THREADS=4 cargo test -p rivqen-ffi -p rivqen-stream`.
2. Run the tests under Miri: `MIRIFLAGS=-Zmiri-strict-provenance cargo +nightly-2026-11-01 miri test -p rivqen-ffi`.
3. Run the check of DL-242: `sh tools/rust-core/check-unsafe.sh`.
4. Check that the header compiles: `cc -fsyntax-only -Wall -Wextra -Wpedantic -std=c11 -x c crates/rivqen-ffi/include/rivqen_stream.h`.
5. Fuzz the channel: `cd fuzz && cargo fuzz run ffi_byte_channel -- -max_total_time=60`.

<Badge type="info" text="DESIGN" /> The fuzz target `fuzz/fuzz_targets/ffi_byte_channel.rs` runs steps of write, read, fail, finish, close, available, a forged handle and a new stream against a model of the stream. A forged handle is a random 64-bit value, a handle that the target closed before (also after a new stream took its slot, so with a stale generation), or the live handle with one slot bit or one generation bit flipped. Every such call must give `CLOSED` and change no live stream. The target also reads a complete document into fresh storage and checks the input drain of one request: the input stays open at `timeoutFirstByte` while the core reads, and gives `CLOSED` at the latest `timeoutFirstByte` after the core ends the request (DL-262, DL-274 (3)).

<Badge type="tip" text="FACT" /> The Kotlin host suite runs with `-Xcheck:jni`. It checks invalid buffers and ranges through `NativeStream` and closes the channel during a read. The separate Java fixture also checks partial transfers with a two-byte chunk and large array offsets. To run it on Linux with JDK 21, build the test fixture separately. The test JVM owns the registry until exit. The SDK does not export the fixture.

```sh
cargo build -p rivqen-stream -p rivqen-ffi --features jni
rustc --edition 2024 --cfg 'feature="jni"' --crate-type cdylib \
  crates/rivqen-ffi/tests/ffi_jni_host.rs -L dependency=target/debug/deps \
  --extern rivqen_ffi=target/debug/librivqen_ffi.rlib \
  --extern rivqen_stream=target/debug/librivqen_stream.rlib \
  -o target/debug/libffi_jni_host.so
RQ_JNI_FIXTURE="$PWD/target/debug/libffi_jni_host.so" \
  cargo test -p rivqen-ffi --features jni --test ffi_jni_host -- --ignored
sh tools/ffi-host/run.sh
```

## 9. The store

<Badge type="tip" text="FACT" /> `FfiStore` owns the file driver. Use one store per directory. Supply Unix seconds from the host. Run the calls on the I/O thread.

1. Call `open(root, key_provider, now_wall_s)` to run recovery. Use a nonempty path of at most 4096 UTF-8 bytes.
2. Call `lookup(token, now_wall_s)` once. Send the same token to the engine after a completed read, including a failed read.
3. Call `commit(token)`. Both `FfiCommitOutcome.Applied` and `Refused` consume the token.
4. Call `shutdown()` to invalidate all tokens and close the driver.

<Badge type="tip" text="FACT" /> `FfiStoreError.Busy` consumes nothing. Retry after the active call. `Failed` gives the catalog `number`, operation `op` and `token_kept`. Every driver failure on a revoke or all-site clear keeps the token, including errors before or after key deletion (DL-274). Retry with the same token when `token_kept` is true. Dropping the store invalidates all tokens, even if the engine still holds the table. The driver controls the order of key deletion and metadata changes (ADR-011 §4).

<Badge type="tip" text="FACT" /> Implement `FfiKeyProvider` without calls to Rivqen. For `data_key(name)`, get or create a persistent 32-byte key. Names are `public` and `p-` with 64 lowercase hex digits. For `random(len)`, give exactly the requested number of system random bytes (maximum 256). All-zero keys and all-zero random buffers of at least eight bytes fail. For `delete_key(name)`, confirm absence with true. Return `FfiKeyError.Unavailable` on failure. A JVM `Error` can give false for deletion or cause a Rust decode panic for bytes (T-01 probe). A caught panic gives `INTERNAL_ERROR` and closes both the driver and the table.

<Badge type="tip" text="FACT" /> In Rust, `tokens()` shares a `TokenTable` (64 entries, 4 of them only for maintenance commits (DL-269), 32 MiB of variable payload). Use `insert_lookup` and `insert_commit` to allocate increasing ids from 1. Use `take_lookup` once for `LookupOutcome::Ready` or `Failed`. Use `discard` for rollback. The engine and the store each take the table lock last.

## 10. The engine

<Badge type="tip" text="FACT" /> `FfiEngine` (`crates/rivqen-ffi/src/control/`) is the control plane object of the library (ADR-019 §1 to §6, H-171, H-173). It holds the core engine, its own session table, one stream registry and a log queue behind one `Mutex` (DL-243). Under the lock it calls only `rivqen-core`, `rivqen-stream`, this crate and the standard library: no foreign function and no callback. Lock order: the engine lock, then the registry lock, then the token lock (a leaf). The C exports take only the registry lock.

### 10.1 Calls

| Call | Result |
|---|---|
| `FfiEngine::new(config, abi_version, store)` | The engine. With a store it shares `store.tokens()`; without a store every lookup goes to the network at once (`CacheFailed`), every commit of a session is dropped, and `on_partition_changed` has nothing to revoke |
| `open(now, request, partition, vary_key, nonce)` | `FfiSessionActions { session, actions }` |
| `handle(now, session, event)` | The actions; `NavigationCancelled` is `cancel` |
| `handle_cookie(now, session, cookie)` | The actions (legacy; an empty list without the feature `legacy`) |
| `cancel(now, session)` | The actions; frees the entry of the session |
| `reload(now, session, nonce, network_valid)` | `FfiSessionActions` with the next generation (H-177) |
| `on_partition_changed(now, partition)` | Groups: first the id 0 with the revoke token, then one group per stopped session; `RevokeLost` when no token carries the revoke (H-184) |
| `on_memory_pressure(now, level)` | One group per stopped session |
| `shutdown()` | Drops the core engine and closes every stream of the engine (H-176: not `close`); later `on_partition_changed` calls give `RevokeLost` |
| `stream_channel()` | A shared `FfiStreamChannel` whose `address()` supplies the registry pointer (§8.4, H-183) |
| `take_log(max)` | At most 64 records and the count of dropped records |
| `ffi_abi_version()`, `ffi_default_engine_config()` | Free functions |

<Badge type="tip" text="FACT" /> Every exported method returns `Result` (probe fact of S2 §1). `FfiNow` is `{ mono_ms, wall_s }`. `FfiSession` is `{ id, generation }`; the id 0 names no session. Secrets go only as method arguments (H-181): `partition` and `vary_key` (32 bytes each), `nonce` (16 bytes), the cookie of `handle_cookie`. The engine wipes the argument buffers of the key and the nonce that it receives. The wipe is best effort (security review I-1): the buffers of UniFFI (the lowered `RustBuffer` and the copies of the generated code), the copies on the stack and the copies that the core keeps are not wiped.

<Badge type="tip" text="FACT" /> `reload` (DL-274 (1), (2)): for an RQP session the old generation is a navigation that reads no more. Its input streams, its core timer and its waiting lookups go. A legacy refresh (CL-35) is the same session: it keeps its input streams, its open intercept answers, its core timer and a running lookup, and asks no new lookup. A `CacheLookupDone` of that lookup goes to the new generation. The engine reads the protocol of a session at `open` (DL-234 (f): RQP when the origin is in the RQP allowlist).

### 10.2 Rules for the SDK

1. Pass `ffi_abi_version()` of your bindings to `new`. Another value gives `ConfigInvalid` with the number 19 and both versions (`library_abi`, `sdk_abi`).
2. Call `cancel` for every navigation when it ends (R-9). The core `SessionHandle` has no public constructor, so the engine keeps its own table of at most 2048 entries, and only `cancel` frees an entry. A full table gives a normal load with no session and a `SessionLimit` record.
3. Give the nonce from the system CSPRNG. A nonce that is not 16 bytes or is all zeros becomes no nonce: no delta, a full load, and a `BadNonce` record (DL-265). A partition or a `Vary` key that is not 32 bytes gives a normal load with no session and a `BadKey` record. A partition of `on_partition_changed` that is not 32 bytes gives `InvalidArgument`.
4. For `SendHttpRequest`, write the body into `body_stream` with `rq_stream_write`, then send `HttpBodyAvailable`. On `PENDING`, stop the network read and send `HttpBodyAvailable`; the engine drains the stream. After the last write send `HttpCompleted`, or `HttpFailed`: one terminal event per request. When the engine already gave the core `HttpFailed` for the request (the stream could not give its bytes), your terminal event stops in the engine (DL-274 (6)).
5. Keep one timer per session. Arm it with the last `ScheduleTimer` and send `Tick` when it fires. The engine puts no head or progress deadline of its own on a request: the core deadlines decide (DL-234 (d), DL-274 (3)). The deadline of the engine only ends a discarding drain (DL-262).
6. For `CacheLookup`, call `FfiStore::lookup(token)`, then send `CacheLookupDone { token }`, also after a failed read. For `CommitCache`, call `FfiStore::commit(token)`.
7. For `LoadDocument` and `InterceptHead`, read `stream` with `rq_stream_read` until `END` or `FAILED`, then close it with `rq_stream_close`. These streams stay after `cancel` until the reader closes them. After `on_partition_changed`, the streams of the navigations of that partition give `FAILED` with `AUTH_PARTITION_CHANGED`, also the streams of cancelled navigations (DL-273, DL-277). After `FfiEvent::PartitionChanged` of a session, the streams of that session give the same failure (DL-277). A stream that already gave `END` does not change. Show nothing more of a failed stream.
8. When `on_partition_changed` gives `RevokeLost` (H-184), the store table is closed or the engine is shut down, so the revoke of the old account has no token. The sessions of the partition stopped and their streams closed before the error, but the groups are lost. Load the navigations of the partition normally. Open the store again. Call `on_partition_changed` again with the same partition (after `shutdown`, on a new engine), and commit the revoke token of its first group.
9. After `EngineFailed`, load each open navigation normally and drop the engine. `take_log` still works and gives the `Panic` record.

### 10.3 The map

<Badge type="tip" text="FACT" /> The FFI enums are closed. A core action that the map does not carry ends the session fail-closed: `[LoadNormally, Result { Fallback(INTERNAL_ERROR), INTERNAL_ERROR }, SessionClosed]`, a `MapDefect` record, and the core session gets its cancel (H-173). The streams and tokens that the call made roll back. This applies to `StreamDocument`, `ApplyDataPatch`, `ShowCachedDocument`, `InvalidateCache` (no session engine gives the last two today) and to every variant that a later core adds.

| Core action | FFI action |
|---|---|
| `SendHttpRequest` | `SendHttpRequest { request, fields, fallback, body_stream }`, a new input stream |
| `CacheLookup` | `CacheLookup { token }`, or `CacheFailed` to the session at once |
| `CommitCache` | `CommitCache { token }`, or dropped with a `CommitDropped` record |
| `LoadDocument` | `LoadDocument { status, fields, stream, len }` |
| `Intercept` (legacy) | `InterceptNull`, `InterceptHead { stream }`, `InterceptEnd`; the chunk bytes go into the stream |
| `StoreCookies`, `ReadCookie`, `PageMessage` (legacy) | The same names |
| Other actions | The same names, with the codes as `FfiErrorCode` |

<Badge type="tip" text="FACT" /> `CacheLookupDone` gives `CacheResult` to the session only for a `Ready` answer of a token of that session. A token of another session, a failed read, or a token that the store did not complete gives `CacheFailed` (H-179); the token of another session stays for its owner.

### 10.4 Bounds and failure

| Bound | Value |
|---|---|
| Sessions | 2048 |
| Input streams per session | 8 |
| Output streams per session (not closed by the reader) | 8 |
| Waiting lookups per session | 4 |
| Registry capacity | `maxActiveSessions` × 4, from 4 to 64 |
| Log | 64 records and a dropped counter |
| Tokens | 64; lookups and navigation commits use at most 60 (DL-269) |

<Badge type="tip" text="FACT" /> A live legacy intercept stream holds `maxDocumentBytes` + `maxChunkBytes`, as a complete answer does (DL-274 (4)): a page that arrived before the intercept goes into the stream in one chunk.

<Badge type="tip" text="FACT" /> The engine keeps the partition of each entry (DL-273). `on_partition_changed` first stops the sessions of the partition (the groups of the core), then fails every output stream of the entries of that partition with `AUTH_PARTITION_CHANGED`. An entry stays until `cancel`, so this covers a session that closed before the change.

<Badge type="tip" text="FACT" /> DL-277 (H-80): `cancel` moves the output streams of the navigation, with its partition, to a list of the engine. Each `cancel` first drops the streams that the reader closed, so the list holds only streams of the registry (at most its capacity). `on_partition_changed` fails the streams of the list that have its partition, and removes them from the list. `FfiEvent::PartitionChanged` of a session fails every output stream of that session with `AUTH_PARTITION_CHANGED` after the core stops the session; the other sessions of the partition do not change (the event names one session). A `PartitionChanged` event for a cancelled or an old session reaches no entry and changes nothing: the SDK calls `on_partition_changed` when the account changes. Tests: `ffi_lifecycle_legacy_dl277_*` (each fails without the fix); in the default build (RQP, Miri) `ffi_lifecycle_rqp_partition_change_fails_the_unread_outputs_of_the_partition`, `ffi_lifecycle_rqp_partition_changed_event_fails_the_unread_outputs_of_its_session` and `control_dl277_cancel_keeps_only_the_outputs_that_the_reader_keeps`.

<Badge type="tip" text="FACT" /> The `EmitMetric` action: an RQP delta whose content the client rejects (`PATCH_CONTENT_REJECTED`, it counts for the kill switch) gives `EmitMetric { code }` before the fallback result. The test `ffi_lifecycle_store_rejected_delta_content_emits_the_metric` runs the fixtures `FX-RQ-C05-TYPE-UPPERCASE` (first visit, stored by `FfiStore`) and `FX-RQ-C08-SCRIPT` (the delta) through `FfiEngine`.

<Badge type="tip" text="FACT" /> `RevokeLost { number: 20, op }` (`STORAGE_UNAVAILABLE`, H-184): no token carries the revoke of `on_partition_changed`. Causes: the store table is closed (`FfiStore::shutdown`; a `CommitDropped` record), or the engine is shut down (a store may still hold the data of the old account). An engine without a store has no cache data: it gives the groups, the group with the id 0 has no action, and no record (DL-274). A full table is not a cause: the revoke takes a reserved entry (DL-269).

<Badge type="tip" text="FACT" /> A refused stream (a full registry or a bound of the session) ends the session fail-closed with `MEMORY_BUDGET_EXCEEDED` and a `StreamRefused` record. A full token table sends the lookup to the network at once with a `LookupDropped` record. The 4 reserved token entries keep the revoke of `on_partition_changed` possible when 60 entries are in use.

<Badge type="tip" text="FACT" /> One broken flag: the flag of the registry. A panic in a method or in a C export sets it. The method gives `EngineFailed { code: INTERNAL_ERROR, number: 18, op }`, and every later method except `take_log` gives the same; every export gives `PANIC`.

<Badge type="tip" text="FACT" /> Log records hold a URL only as its origin (the strict parser `rivqen_url::parse`; INV-18, DL-152 S-4), never a path or a query. Records that can hold a URL, a field value, a cookie or page text have a redacted `Debug` and `Display`, exported to Kotlin `toString` and Swift `description` (H-181). Whether Swift uses the `debugDescription` of a child in a compound `description` is NOT FOUND (T-08).

<Badge type="tip" text="FACT" /> ABI version: `RQ_ABI_VERSION_BASE = 1`; a build with the feature `legacy` sets `RQ_ABI_LEGACY_BIT = 0x80000000` (`rivqen_ffi::control`, and the two constants in `rivqen_stream.h`; test `ffi_header_*`). The record types have one form in every build; a build without `legacy` refuses non-empty `legacy_origins` with `CONFIG_INVALID`.

<Badge type="warning" text="RESEARCH" /> R-10 still has the ×4 rule of the registry capacity. Section 8 describes the document transfer, the live intercept bound and the input drain.

### 10.5 How to check the engine

1. Run the tests: `RUST_TEST_THREADS=4 cargo test -p rivqen-ffi` and `cargo test -p rivqen-ffi --features legacy`.
2. Run the lifecycle suite without a store under Miri: `MIRIFLAGS=-Zmiri-strict-provenance cargo +nightly-2026-11-01 miri test -p rivqen-ffi --test ffi_lifecycle_rqp`.
3. Run the unsafe check: `sh tools/rust-core/check-unsafe.sh`.

### 10.6 The bindings and the host suites

<Badge type="tip" text="FACT" /> `tools/ffi-bindgen` (own workspace) builds `librivqen_ffi` as a `cdylib` for the host (`cargo rustc --crate-type cdylib`, no change of the crate manifest) and writes the Kotlin and Swift bindings with `uniffi_bindgen` 0.32.2 in library mode. The bindings are build output (DL-247, H-178). `tools/ffi-host` has the lifecycle suites in Kotlin (host JVM, JNA 5.19.1) and Swift (Swift 6 for Linux). They have the cases of the Rust layer (§10.5), the H-181 marker scan, and the byte channel through `dev.rivqen.NativeStream` and `RivqenStream.swift` (§8.4). Both suites release the engine between two reads of one stream. They check that a partition change gives `RevokeLost` after store shutdown and succeeds without a store (H-184). Measured on 2026-12-18 on Linux aarch64 (after FX-10, DL-278): `sh tools/ffi-host/run.sh` gives 64 `PASS` lines on the `default` (`jni`) and `legacy` (`legacy,jni`) builds ([tools/ffi-host/README.md](https://github.com/robotoss/rivqen/blob/main/tools/ffi-host/README.md)).

<Badge type="tip" text="FACT" /> The redacted text forms hold no marker: Kotlin `toString`, templates and collections; Swift `description`, `debugDescription`, `String(reflecting:)` and interpolation. Swift `dump()` and `Mirror` show the stored fields: the SDK never dumps an FFI value (H-181).

<Badge type="info" text="DESIGN" /> No host input makes the engine panic, and the library has no test hook (DL-272). The host suites match `FfiEngineError` exhaustively, so a renamed or removed variant breaks their build. The Rust layer covers the panic. <Badge type="tip" text="FACT" /> The variant `RevokeLost` (H-184, FX-07) has its case in both suites (`partition_change_after_store_shutdown`).

<Badge type="warning" text="RESEARCH" /> Apple Foundation text forms, the `NSError` bridge of the errors, the XCFramework link and the key port thread on iOS move to S3 (H-182, DL-261).

Run these commands from the repository root:

1. Set `KOTLIN_STDLIB` when `kotlinc` is not the standard distribution.
2. Run `sh tools/fulltest.sh ffi-host`.

## 11. The mobile library builds

<Badge type="info" text="DESIGN" /> The build scripts make the mobile library with `cargo rustc --crate-type cdylib` (Android) or `staticlib` (iOS). The crate keeps the crate type `lib`, so the host tests still link the `rlib` (DL-276). Android: ABIs `arm64-v8a` and `x86_64`, API 26, no 32-bit ABI. Two variants: `legacy` (features `legacy,jni`) and `default` (feature `jni`; Android always needs JNI, DL-271).

<Badge type="info" text="DESIGN" /> `tools/ffi-android/build.sh` builds each ABI and variant out of the source tree, links with 16 KiB pages (`-z max-page-size=16384`), strips the file and checks it. The export list must be the `rq_` functions of `rivqen_stream.h`, the `Java_` functions of `abi/jni.rs` and the UniFFI scaffolding, and nothing else. Every `LOAD` segment must be aligned to 16 KiB. `NEEDED` can name only `libc`, `libm`, `libdl` and `liblog`. The script writes the sizes (unstripped, stripped, gzip of stripped) to `sizes.json`. See `tools/ffi-android/README.md`.

<Badge type="tip" text="FACT" /> Measured on 2026-12-18 in the sandbox (Rust 1.99.1, Swift `clang` 21 with the sysroot of NDK r31 beta1, API 26): the four builds pass. Each exports 4 C ABI, 6 JNI and 117 UniFFI functions and 68 UniFFI metadata symbols, and needs only `libdl`, `libm` and `libc`.

| ABI | Variant | Stripped (bytes) | gzip (bytes) |
|---|---|---|---|
| `arm64-v8a` | `legacy` | 3 721 048 | 1 772 072 |
| `arm64-v8a` | `default` | 3 509 592 | 1 671 487 |
| `x86_64` | `legacy` | 3 946 144 | 1 879 029 |
| `x86_64` | `default` | 3 686 432 | 1 767 868 |

<Badge type="warning" text="RESEARCH" /> The sandbox compiler is not the NDK compiler, and the NDK is a beta (R-17). The release build and its sizes come from NDK r30 on the Mac (T-07: step `android-r30` of `tools/ffi-ios/run.sh`). The size budget is in the paragraph "Size budget" below (Q-D, H-190). The 68 `UNIFFI_META_*` symbols are metadata for the binding generator; removing them from a release file is a size option for Q-D.

Run these commands from the repository root:

1. Set `RQ_ANDROID_CLANG_DIR`, or set `ANDROID_NDK_HOME` on a host where the NDK `clang` runs.
2. Run `sh tools/fulltest.sh ffi-android`.

<Badge type="info" text="DESIGN" /> iOS (WP-09 S3 T-07, H-186): `tools/ffi-ios/run.sh` runs on macOS only. It builds the static library (feature `legacy`) for `aarch64-apple-ios` and `aarch64-apple-ios-sim` (and `x86_64-apple-ios` on an Intel Mac) with `IPHONEOS_DEPLOYMENT_TARGET=18.0`, writes the UniFFI Swift bindings and headers, and makes `RivqenFFI.xcframework`. Each slice must define every `rq_` function of `rivqen_stream.h` and the UniFFI scaffolding, and must have no `Java_` symbol. A static library also holds the symbols of the Rust standard library and SQLite, so the list is not exact as on Android. The sizes per slice: the raw archive, the archive without debug symbols, its gzip, and what a linked app adds (the smoke app with the library minus a one-line app, both `-dead_strip`). The same run does the macOS host suites with the H-181 text form cases, the smoke test of DL-248 as an app on a temporary simulator `rivqen-p2-ffi3-<os>`, the quiet benchmark on the simulator (H-165) and the Android build with NDK r30 (R-17). `tools/ffi-mobile/mac.sh` runs the Android device run and then `run.sh`. See `tools/ffi-ios/README.md`.

<Badge type="tip" text="FACT" /> The Mac run of 2026-12-23 (commit `2d5ce8e`; Xcode 27.3, iOS 27.1 simulator, device type iPhone-Duo) passed every iOS step: the XCFramework with the symbol check, the macOS host suites (64 cases, both builds, the H-181 text form cases), the smoke test on the simulator (11 checks) and the benchmark (indicative: the Mac load was high). The step `android-r30` failed at once because NDK r30 (`30.0.16138531`) is not in the Mac SDK; it is the only failed step (H-189: release WP). The Android device run of the same commit on emulator-5600 (API 37, arm64-v8a) passed: 34 test binaries (390 passed, 0 failed), the smoke test (10 checks) and the benchmark. Evidence: `evidence/spikes/wp-09/ffi/ios-mac-run.json`, `ios-sim-27.1.json`, `android-emulator-api37.json`.

| Slice | Linked app delta (bytes) | Archive without debug symbols | gzip |
|---|---:|---:|---:|
| `ios-arm64` | 4 127 920 | 9 031 296 | 2 906 440 |
| `ios-arm64-simulator` | 4 175 376 | 9 044 448 | 2 921 802 |

**Size budget.** <Badge type="tip" text="FACT" /> H-190 closes Q-D: the budget is the measured size + 10 %, rounded up to 1000 bytes, in `tools/ffi-mobile/size-budget.json` (schema `rivqen-ffi-size-budget/1`, each entry with its base, date and source). Android, stripped `librivqen_ffi.so` per ABI, base = the `legacy` build (the largest; every variant is checked): `arm64-v8a` 4 094 000 bytes (base 3 721 048), `x86_64` 4 341 000 bytes (base 3 946 144); base measured on 2026-12-18 in the sandbox with the NDK r31 beta. iOS, linked app delta per XCFramework slice: `ios-arm64` 4 541 000 bytes (base 4 127 920), `ios-arm64-simulator` 4 593 000 bytes (base 4 175 376); base measured on 2026-12-23 on the Mac with Xcode 27.3. An Intel Mac simulator slice has no entry yet and fails. `tools/ffi-android/build.sh` and the step `xcframework` of `tools/ffi-ios/run.sh` compare each size with the budget after they write the sizes. A size above the budget, or a build without an entry, fails with one line: `<ABI or slice> <size> bytes is above the budget <n> bytes (tools/ffi-mobile/size-budget.json, H-190)`.

## Related

- [Streaming](/engineering/core/streaming)
- [ADR-002](/engineering/architecture/adr/#adr-002), [ADR-009](/engineering/architecture/adr/#adr-009)
- [Security control SEC-22](/engineering/security/controls)
