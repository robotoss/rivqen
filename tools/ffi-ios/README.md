# ffi-ios — iOS and the Mac checks of rivqen-ffi

<Badge type="info" text="DESIGN" /> WP-09 S3 T-07 (H-186; DL-248, DL-276,
H-165, H-181, H-182, H-183; replaces the Mac brief M-01). `run.sh` runs every
iOS and Mac check of the FFI library in one command. It runs only on macOS.
`tools/ffi-mobile/mac.sh` runs it after the Android device run (see
[Run everything on the Mac](../ffi-android/README.md#run-everything-on-the-mac)).

## Steps

`run.sh` runs these steps in this order. Each step gets a status (`pass`,
`fail` or `skipped`), a reason and a log in the report.

| Step | What it does |
|---|---|
| `toolchain` | The tools of all steps (`rustup`, `cargo`, `rustc`, `node`, `java` 21 or newer, `kotlinc`, `swiftc`; one line for each missing tool), `xcode-select -p`, `xcodebuild -version`, the iPhone simulator SDK, the iOS simulator runtime of the simulator version, the Rust targets `aarch64-apple-ios`, `aarch64-apple-ios-sim` (and `x86_64-apple-ios` on an Intel Mac), `aarch64-linux-android` and `x86_64-linux-android`, then `cargo fetch --locked`. A missing tool fails the step at the end; the other checks still run |
| `xcframework` | Its own Rust check: `rustup`, `cargo`, `rustc`, the iOS Rust targets (a missing target is added after a message) and `cargo fetch --locked`. Then the static library (feature `legacy`, DL-276) for each Rust target, the UniFFI Swift bindings and header (`tools/ffi-bindgen`), `RivqenFFI.xcframework`, the symbol check and the sizes |
| `macos-host` | `sh tools/ffi-host/run.sh` (the Swift and Kotlin host suites) and the H-181/H-182 text form cases of the Swift suite on macOS |
| `ios-smoke` | The smoke test of DL-248 as an app on a temporary simulator `rivqen-p2-ffi3-<os>` |
| `ios-bench` | `LAB_SIM_TAG=ffi sh tools/platform-spikes/ffi-bench/run.sh ios-sim <os>` as it is (H-165) |
| `android-r30` | The Android Rust targets (added when missing) and `cargo fetch --locked`, then `sh tools/ffi-android/build.sh` with NDK r30 `30.0.16138531`, and its `sizes.json` next to the sandbox sizes (R-17) |

### xcframework

First, before any check, the step removes `RivqenFFI.xcframework`, `bindings/`
and `headers/` from the build directory, so a failed step leaves no output of
an earlier run.

1. For each Rust target the step runs:

   ```sh
   IPHONEOS_DEPLOYMENT_TARGET=18.0 cargo rustc --locked --offline --release \
       -p rivqen-ffi --features legacy --crate-type staticlib --target <triple> \
       -- --print native-static-libs
   ```

   The crate keeps the crate type `lib` (DL-276). The deployment target is
   the one of the `ffi-bench` app. The `native-static-libs` note of `rustc`
   gives the system libraries that an app links with the archive.
2. `tools/ffi-bindgen --features legacy` writes `rivqen_ffi.swift` and
   `rivqen_ffiFFI.h`. The step copies `rivqen_ffiFFI.h` and
   `crates/rivqen-ffi/include/rivqen_stream.h` to `headers/` and writes a
   module map for the module `rivqen_ffiFFI`. `rivqen_stream.h` stays a plain
   header: the Swift wrapper `RivqenStream.swift` imports it in the bridging
   header.
3. On an Intel Mac, `lipo` joins `aarch64-apple-ios-sim` and
   `x86_64-apple-ios` into one simulator archive.
4. `xcodebuild -create-xcframework` makes `RivqenFFI.xcframework` with a
   device slice and a simulator slice.
5. For each library of the XCFramework, as `Info.plist` lists it
   (`LibraryIdentifier`, `LibraryPath` and `SupportedPlatformVariant`, read
   with `plutil`; not the directory names):
   - `lib/check-archive.sh` reads `xcrun nm -gU --no-llvm-bc` of the archive.
     <Badge type="tip" text="FACT" /> Mac run 4 (2026-12-22): the objects of
     the Rust standard library carry LLVM bitcode of LLVM 23 (Rust 1.99.1).
     The `nm` of Xcode 27.3 reads it with an older LLVM, prints `Unknown
     attribute kind` and exits 1. With `--no-llvm-bc`, `nm` reads only the
     Mach-O symbol table: exit 0 and the full list (checked in the sandbox
     on the archive of that run with `llvm-nm` 21). When `nm` fails, the log
     has its exit status and its messages, and the reason has the first
     message.
   - The archive check. Every `rq_`
     function of the C header and `ffi_rivqen_ffi_uniffi_contract_version`
     must be defined (type `T`). No `Java_` symbol is allowed (no feature
     `jni`). A static library also has the global symbols of the Rust
     standard library and SQLite, so the list is not exact (the Android
     check is exact).
   - Sizes: the raw archive, the archive after `strip -S` (debug symbols
     removed), the gzip of that file, and the size that a linked app adds.
     The step links the smoke app with the library and a one-line app
     without it (both with `-O` and `-dead_strip`) and gives the difference
     (`linked_delta`) and the `__TEXT` and `__DATA` sizes (`size`). The
     difference also holds the bindings, `RivqenStream.swift` and the smoke
     code.
   - Size budget (H-190): after `xcframework.json` is written, the
     `linked_delta` of each slice must be at most its budget in
     `tools/ffi-mobile/size-budget.json` (read with `plutil`). A slice above
     its budget, or a slice without an entry, fails the step with one line,
     for example `ios-arm64 4600000 bytes is above the budget 4541000 bytes
     (tools/ffi-mobile/size-budget.json, H-190)`. The file has entries for
     `ios-arm64` and `ios-arm64-simulator` only, so the simulator slice of an
     Intel Mac (`ios-arm64_x86_64-simulator`) fails until it gets an entry.
     `RQ_SIZE_BUDGET` names another budget file (a test seam).

     <Badge type="tip" text="FACT" /> The budget is the `linked_delta`
     measured on the Mac with Xcode 27.3 on 2026-12-23 + 10 %: `ios-arm64`
     4,541,000 bytes (base 4,127,920), `ios-arm64-simulator` 4,593,000 bytes
     (base 4,175,376).

### macos-host

The step runs `sh tools/ffi-host/run.sh`. It needs a JDK 21, `kotlinc` 2.4
and the Swift of Xcode. Set `RQ_IOS_HOST_ONLY=swift` to run only the Swift
suite. Then the step needs these Swift cases to pass on macOS (H-181,
H-182):

- `marker_scan_finds_a_planted_marker`, `marker_scan_records_and_enums`,
  `marker_scan_engine_output`, `redacted_text_is_exact`: the text forms
  (`description`, `debugDescription`, string interpolation, `localizedDescription`)
  of the records and enums hold no marker on Apple Foundation.
- `dump_shows_the_fields`: `dump()` and `Mirror` show the stored fields,
  markers included. This is the known exception of H-181: the SDK rule is
  "no `dump()` of an FFI type".

### ios-smoke

The smoke code is in `smoke/`:

| File | Content |
|---|---|
| `smoke/Smoke.swift` | The checks. No platform code: it also compiles with Swift for Linux |
| `smoke/main.swift` | Arguments, paths, the out and status files |
| `smoke/Info.plist` | The app bundle `dev.rivqen.ffi.smoke`, iOS 18.0 or later, simulator only |

The checks are the checks of `tools/ffi-android/smoke/Smoke.kt`, through the
generated bindings and the C ABI wrapper `RivqenStream.swift`:

| Check | Pass when |
|---|---|
| `sha256_known_answers` | The SHA-256 of the app gives the FIPS 180-4 example values |
| `page_sha256` | The page in the app has the SHA-256 in the app |
| `load_library` | `ffi_abi_version` gives a value (the library is linked) |
| `abi_version` | The value is `0x80000001` (the `legacy` build) |
| `store_open` | `FfiStore.open` with a key port in the run directory of the app container |
| `first_navigation_stores_the_page` | The first navigation of `fixtures/legacy/pages/a.html` commits the page (`APPLIED`) |
| `stored_navigation` | The second navigation sends the stored `if-none-match` or `template-tag` and gives a document |
| `document_sha256_c_abi` | The document read through `rq_stream_read` ends with `END`, has the length of `LoadDocument` and the SHA-256 of the page; `rq_stream_close` gives `OK` |
| `document_read_started` | A third navigation gives a document; its first read gives `OK` |
| `engine_release_during_read_gives_closed` | After the engine is released, read, available and close of that stream give `CLOSED` (H-183) |
| `store_shutdown` | `FfiStore.shutdown` |

The app prints one JSON line per check and a summary line, in the form of the
Android smoke test. `simctl launch` gives no exit status of the app, so the
app also writes the lines to `Documents/smoke.jsonl` and then `ok` or
`FAIL: ...` to `Documents/status.txt`.

The step does these steps:

Before step 1, the step checks where the XCFramework comes from:

- The step `xcframework` passed in this run: the step uses its XCFramework and
  bindings.
- The step `xcframework` failed in this run: the step fails with `the step
  xcframework failed in this run: ios-smoke does not use an XCFramework of an
  earlier run`.
- The step `xcframework` was not selected (`--only ios-smoke`, `--skip
  xcframework`): the step uses the XCFramework in the build directory, prints
  a warning that it comes from an earlier run, and writes
  `"xcframework_from_earlier_run": true` to `data/ios-smoke.json`.

1. It compiles the app with `xcrun --sdk iphonesimulator swiftc` for
   `<arch>-apple-ios18.0-simulator` against the simulator slice of the
   XCFramework. It copies `Info.plist`, the page and its SHA-256 into the
   bundle and signs it ad hoc (`codesign --sign -`, no identity).
2. It chooses the device type: `RQ_IOS_SIM_DEVICE_TYPE` when set, else the
   newest iPhone that the runtime supports (the last iPhone of
   `supportedDeviceTypes` in `xcrun simctl list runtimes --json`; simctl
   lists the types from the oldest to the newest). It prints the type, and
   `data/ios-smoke.json` records it (`device.type`).
   <Badge type="tip" text="FACT" /> Mac run 4: the iOS 27.1 runtime refused
   `iPhone-16-Pro` ("Incompatible device", code 403).
3. It deletes `rivqen-p2-ffi3-<os>` if an earlier run left it, then creates
   and boots it with `tools/platform-spikes/lab/sim.sh`,
   `LAB_SIM_TAG=ffi3` and `LAB_SIM_DEVICE_TYPE` set to that type.
4. It installs the app and starts it with `xcrun simctl launch --console-pty`.
5. It waits for the status file (at most `RQ_IOS_SMOKE_TIMEOUT` seconds,
   default 300). It stops the app when the time is over.
6. It deletes the simulator. The runner also deletes it after a failed step
   and on exit (also after Ctrl-C).

The script acts only on the simulator `rivqen-p2-ffi3-<os>`. It never boots,
changes or deletes another simulator. `sim.sh` looks up each device by its
exact name. The step `ios-bench` does not use this simulator: `ffi-bench`
makes, boots and deletes its own simulator `rivqen-p2-ffi-<os>`
(`LAB_SIM_TAG=ffi`).

Do not start two runs at the same time on one Mac. They use the same
simulator names, and a run deletes an old `rivqen-p2-ffi3-<os>` before it
makes its own, also when another run uses it.

### ios-bench and android-r30

- `ios-bench` needs the volume of `LAB_HOME` (`lab-env.sh`) to be mounted:
  `ffi-bench` writes its build there. Export `LAB_HOME` in the same shell
  before the run (`export LAB_HOME=/Volumes/<disk>/<dir>`). When the volume
  is not mounted, the reason gives the `LAB_HOME` value and whether it came
  from the environment or is the default of `lab-env.sh`. `ffi-bench`
  manages its own simulator `rivqen-p2-ffi-<os>`, with the device type of
  `ios-smoke` (`LAB_SIM_DEVICE_TYPE`). `RQ_BENCH_QUICK=1` sets `RQ_FFI_WARMUP=5` and
  `RQ_FFI_DOCS=20`, and `ffi-bench` then writes the result to
  `$LAB_OUT/ffi-bench/results/`, not to `evidence/`. The step copies the
  result file into the report.
- `android-r30` looks for `ndk/30.0.16138531` in `ANDROID_HOME`, then in
  `MAIN_SDK` of `lab-env.sh` (`~/Library/Android/sdk`). It runs `build.sh`
  without `RQ_ANDROID_CLANG_DIR`, so the NDK `clang` builds the library.
  The report has the r30 `sizes.json` and the sandbox sizes of FFI §11
  (`lib/sandbox-android-sizes.json`).

## Run

Run these commands from the repository root on the Mac:

1. Run `sh tools/ffi-ios/run.sh`.
2. To run some steps only, add `--only <step>` one time for each step. To
   leave out a step, add `--skip <step>`.
3. To use another simulator version, add `--sim-os <version>`. The default
   is the newest available iOS runtime of `xcrun simctl list runtimes`; the
   script prints the version that it uses. The simulator is
   `rivqen-p2-ffi3-<version>`, and `ios-bench` uses the same version. With
   `--sim-os` or `RQ_IOS_SIM_OS`, the runtime of that version must be
   installed.
4. Read the last lines. They give `PASS` or `FAIL` and the report directory.

Environment: `RQ_BENCH_QUICK=1` (a short benchmark), `RQ_IOS_SIM_OS`,
`RQ_IOS_BUILD_DIR`, `RQ_REPORT_ROOT`, `RQ_IOS_NO_INSTALL=1` (do not add a
missing Rust target; the step fails), `RQ_IOS_HOST_ONLY`,
`RQ_IOS_SMOKE_TIMEOUT`. The file header of `run.sh` lists them.

Each step checks and prepares only what it needs, so it does not depend on
the step `toolchain`. A missing `kotlinc` fails only `toolchain` and
`macos-host`. `cargo fetch --locked` runs one time in a run, before the first
`--offline` build. A step that needs a missing tool (`rustup`, `cargo` and
`rustc` for `xcframework` and `android-r30`; `cargo` for `ios-bench`;
`cargo`, `java`, `kotlinc` and `swiftc` for `macos-host`) fails
at once with the line of that tool. A step that needs a simulator
(`toolchain`, `ios-smoke`, `ios-bench`) fails when there is no available iOS
runtime.

The script adds a missing Rust target with `rustup target add` after a
message on the terminal. It downloads nothing else itself. `cargo fetch
--locked` gets the crates of `Cargo.lock` (checksums pinned). The called
scripts can fetch on the first run: `tools/ffi-host/run.sh` the JNA jar
(SHA-256 checked), `ffi-bench` the crates of its own `Cargo.lock`.

## Output

- Build: `$LAB_HOME/ffi-ios-build/` when the volume of `LAB_HOME` is
  mounted, else `out/ffi-ios-build/`. It holds the cargo
  target directory, `RivqenFFI.xcframework`, `bindings/`, `headers/`,
  `sizes.json` and the smoke app.
- Report: `out/ffi-ios-report-<YYYYMMDD-HHMM>/`:
  - `report.json` (schema `rivqen-ffi-ios-report/1`): the result, the host
    (macOS version, architecture, Xcode), the simulator, and one entry per
    step with its status, seconds, reason, log and data (toolchain versions,
    the sizes of each slice, the smoke checks, the benchmark result, the
    Android sizes).
  - `summary.txt`: one line per step and the result.
  - `<step>.log` for each step, `ios-smoke.jsonl` and
    `ios-smoke-console.log`.

`run.sh` and `tools/ffi-mobile/mac.sh` do not call git (H-187). `mac.sh`
reads the commit id of the summary from `out/commit.txt`; without a valid id
it prints a warning and writes `commit unknown`. A build or report directory
in the repository must be below `out/` (the root `.gitignore` has `/out/`).
See [No git](../ffi-android/README.md#no-git).

The exit status is 0 only when each selected step passed. It is 1 when a step
failed or a directory cannot be made; 2 for a usage error, on another OS than
macOS, and for a build or report directory in the repository but not below
`out/`; 130 after Ctrl-C.

## Tests without a Mac

1. Run `sh tools/ffi-ios/lib/test.sh`. It runs `run.sh` and
   `tools/ffi-mobile/mac.sh` with fake `uname`, `xcrun`, `xcodebuild`,
   `xcode-select`, `rustup`, `cargo`, `java`, `kotlinc`, `swiftc`, `node`,
   `codesign`, `plutil`, `adb` and `git`, and
   fake `sim.sh`, `ffi-bench`, `ffi-host`, `ffi-bindgen`, Android build and
   `device.sh` (the `RQ_IOS_*` and `RQ_MOBILE_*` test seams; without a seam,
   `run.sh` and `mac.sh` run the script of the repository as
   `sh "<repository>/<path>"`, so a repository path with a space works). The cases cover
   the arguments, the refusal of another OS, the simulator name rule, the
   cleanup after a failure, a time-out and a signal, the report form, the
   summary of `mac.sh`, `out/commit.txt` present, missing and malformed, and
   the directory rule, the choice of the simulator version (fake runtimes:
   newest available, none, an explicit version that is not installed), the
   missing tools (a `PATH` without them; `cargo` in `~/.cargo/bin`; an old
   `java`), the variables that `mac.sh` passes through, and the size budget
   (a test budget file: under, equal, above, a missing entry, a missing file,
   another schema). The fake `git`
   fails each case in which a script calls it. It needs `python3` to read `report.json`.
2. Run `sh tools/ffi-ios/lib/host-smoke.sh`. It compiles `smoke/*.swift` with
   the host Swift against the host build of `rivqen-ffi` (feature `legacy`)
   and runs the smoke checks.

<Badge type="tip" text="FACT" /> Measured on 2026-12-20 in the sandbox (Linux
arm64, Rust 1.99.1, Swift 6.4 for Linux): `lib/test.sh` 91 cases pass (2026-12-23, with a copy of the scripts in a path with a space, a fake git that fails any call, fake runtimes for the simulator version and the device types (JSON), a `PATH` without the tools, a fake cargo whose `--offline` build fails before `cargo fetch`, a fake `nm` that fails with a message, and a fake `plutil` that reads `Info.plist` and JSON);
`lib/host-smoke.sh` 11 checks pass. With the engine kept alive by a test
change, `engine_release_during_read_gives_closed` fails (read `OK` after the
release), so the check finds a broken H-183.

<Badge type="warning" text="RESEARCH" /> Not run on a Mac yet. These parts
need macOS and Xcode and are checked only by reading and with fakes: every
`xcrun`, `xcodebuild`, `codesign`, `plutil` and `simctl` call, the link of the
Rust archive into a Swift app for iOS (the native libraries of `rustc`), the
module map in the XCFramework, the app container paths on the simulator, the
host suites on macOS, the benchmark and the NDK r30 build. On Linux the smoke
code links a shared library, not the static archive.
