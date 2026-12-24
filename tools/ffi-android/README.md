# ffi-android — the Android library of rivqen-ffi

<Badge type="info" text="DESIGN" /> `build.sh` builds `librivqen_ffi.so` for
Android and checks each file (WP-09 S3 T-01, DL-276). The crate keeps the crate
type `lib`. The script runs, for each ABI and variant:

```sh
cargo rustc --locked --offline --release -p rivqen-ffi --features <features> \
    --crate-type cdylib --target <triple> -- -C link-arg=-Wl,-z,max-page-size=16384
```

| ABI | Rust target | Variant | Features |
|---|---|---|---|
| `arm64-v8a` | `aarch64-linux-android` | `legacy` | `legacy,jni` |
| `arm64-v8a` | `aarch64-linux-android` | `default` | `jni` |
| `x86_64` | `x86_64-linux-android` | `legacy` | `legacy,jni` |
| `x86_64` | `x86_64-linux-android` | `default` | `jni` |

The API level is 26. The script builds no 32-bit ABI (DL-276). Both variants
have the feature `jni`, because the Android SDK calls the byte channel through
`dev.rivqen.NativeStream` (DL-271).

## Checks

The script stops with exit status 1 at the first build that fails a check.

1. **Exports.** `lib/check-exports.sh` reads `llvm-nm -D --defined-only` of the
   stripped file. The list must be exactly:
   - the `rq_` functions that `crates/rivqen-ffi/include/rivqen_stream.h`
     declares,
   - the `Java_` functions of `crates/rivqen-ffi/src/abi/jni.rs`,
   - the UniFFI scaffolding: the functions `uniffi_rivqen_ffi_*` and
     `ffi_rivqen_ffi_*`, and the read-only metadata `UNIFFI_META_RIVQEN_FFI_*`
     and `UNIFFI_META_NAMESPACE_RIVQEN_FFI`.

   Every header function, every `Java_` function and
   `ffi_rivqen_ffi_uniffi_contract_version` must be present. Any other export
   (for example a `sqlite3_` function of the bundled SQLite) fails the build.
2. **ELF.** `lib/check-elf.sh` reads `llvm-objdump -p` of the stripped file.
   Every `LOAD` segment must be aligned to 16 KiB (`2**14`) or more. `NEEDED`
   can name only `libc.so`, `libm.so`, `libdl.so` and `liblog.so`.
3. **Sizes.** The script writes `sizes.json`: for each ABI and variant, the
   size of the unstripped file, of the stripped file (`llvm-objcopy
   --strip-all`) and of the stripped file after `gzip -9 -n`, in bytes.
4. **Size budget (H-190).** After `sizes.json` is written, the stripped size
   of each build must be at most the budget of its ABI in
   `tools/ffi-mobile/size-budget.json`. The script reads the file with
   `plutil` when it is on `PATH` (macOS), else with `python3`. A build above
   its budget, or an ABI without an entry, gives one line and exit status 1,
   for example:

   ```text
   ffi-android: build legacy: x86_64 4400000 bytes is above the budget 4341000 bytes (tools/ffi-mobile/size-budget.json, H-190)
   ```

   `sizes.json` stays, so you can see all sizes. `RQ_SIZE_BUDGET` names
   another budget file (a test seam).

<Badge type="tip" text="FACT" /> The budget (H-190) is the measured size of
the legacy build (the largest) + 10 %: `arm64-v8a` 4,094,000 bytes (base
3,721,048), `x86_64` 4,341,000 bytes (base 3,946,144). Base measured on
2026-12-23 in the sandbox with NDK r31 beta. The file holds each base, its date
and its source.

`lib/test.sh` tests the two checkers on the fixture lists in `lib/fixtures/`
and on names from the real header and `jni.rs`. It also tests `lib/repo.sh`,
alone and through `build.sh` and `kit.sh`: `out/commit.txt` present, missing
and malformed, and the directory rule. It runs `build.sh` with a fake build
toolchain (`cargo`, `rustc`, the LLVM tools and the compiler) against a test
budget: under, equal, above and a missing entry. A case checks the numbers of
`tools/ffi-mobile/size-budget.json`. A fake git on `PATH` fails the test
when a script calls it. A case checks that the root `.gitignore` has the line
`/out/`. It needs no compiler.

## Run

1. Install the Rust targets once: `rustup target add aarch64-linux-android
   x86_64-linux-android`. The script does not install them.
2. Fetch the crates once: `cargo fetch --locked`. The script runs cargo with
   `--offline` and downloads nothing.
3. Set the compiler:
   - On a host where the NDK `clang` runs (for example macOS with NDK r30
     `30.0.16138531`), set `ANDROID_NDK_HOME`. The script uses
     `toolchains/llvm/prebuilt/<host>/bin/<triple>26-clang`.
   - Else set `RQ_ANDROID_CLANG_DIR` to a directory with `<triple>-clang` or
     `<triple><api>-clang`. A `<triple>-clang` wrapper gets the API level in
     `RQ_ANDROID_API`.
4. Optional: set `RQ_ANDROID_LLVM_DIR` to a directory with `llvm-nm`,
   `llvm-objcopy`, `llvm-objdump` and `llvm-ar`. Else the script uses the
   first of these that runs: the NDK, `RQ_ANDROID_CLANG_DIR`, then `PATH`.
5. Run `sh tools/ffi-android/build.sh` from the repository root.
6. Check the exit status. Read the size table at the end of the output.

To build less, set `RQ_ANDROID_ABIS` (default `arm64-v8a x86_64`) or
`RQ_ANDROID_VARIANTS` (default `legacy default`).

To check only for a compiler, run `sh tools/ffi-android/build.sh --probe`. It
gives exit status 0 when it finds a compiler directory, and 1 with the reason
when it finds none. It builds nothing.

## Output

All output goes to `RQ_ANDROID_BUILD_DIR`, default `out/ffi-android-build/`
of the repository. An outer `CARGO_TARGET_DIR` does not apply. See
[No git](#no-git) for the directory rule and the commit id.

| Path | Content |
|---|---|
| `cargo/` | The cargo target directory |
| `unstripped/<variant>/<abi>/librivqen_ffi.so` | The library as cargo gives it |
| `jniLibs/<variant>/<abi>/librivqen_ffi.so` | The stripped library |
| `exports-<variant>-<abi>.txt` | The dynamic symbols that the export check read |
| `objdump-<variant>-<abi>.txt` | The program headers that the ELF check read |
| `sizes.json` | The size table, the commit, `rustc` and the compiler |

## Results

<Badge type="tip" text="FACT" /> Measured on 2026-12-18 in the sandbox (Linux
arm64 with 16 KiB pages, Rust 1.99.1, Swift `clang` 21 with the sysroot of NDK
r31 beta1 `31.0.16996043`, API 26, commit `f0e0b0d` with the T-01 files). All
four builds pass both checks. Each has 195 dynamic exports: 4 C ABI, 6 JNI,
117 UniFFI functions and 68 UniFFI metadata symbols. Each has 3 `LOAD`
segments aligned to `2**14` and needs `libdl.so`, `libm.so` and `libc.so`.

| ABI | Variant | Unstripped | Stripped | gzip of stripped |
|---|---|---|---|---|
| `arm64-v8a` | `legacy` | 4 793 312 | 3 721 048 | 1 772 072 |
| `arm64-v8a` | `default` | 4 493 480 | 3 509 592 | 1 671 487 |
| `x86_64` | `legacy` | 4 721 704 | 3 946 144 | 1 879 029 |
| `x86_64` | `default` | 4 388 920 | 3 686 432 | 1 767 868 |

<Badge type="warning" text="RESEARCH" /> These files are evidence of the code,
not of the release toolchain (R-17): the compiler is not the NDK compiler and
the NDK is a beta. The release build uses NDK r30 on the Mac (M-01).

<Badge type="warning" text="RESEARCH" /> The 68 `UNIFFI_META_*` symbols are
UniFFI metadata for `uniffi-bindgen` in library mode. The SDK does not read
them at run time. Removing them from the release file is a size question for
Q-D.

## Run everything on the Mac

<Badge type="info" text="DESIGN" /> WP-09 S3 T-07 (H-186). One command on the
Mac runs the Android device run of this page and every iOS and Mac step of
[`tools/ffi-ios`](../ffi-ios/README.md).

Do these steps one time:

1. Install Xcode and an iOS simulator runtime (Xcode, Settings,
   Components). Without `RQ_IOS_SIM_OS`, the run uses the newest available
   one.
2. Install NDK r30 `30.0.16138531` in the Android SDK
   (`sdkmanager "ndk;30.0.16138531"`). The script looks in `ANDROID_HOME`,
   then in `~/Library/Android/sdk`.
3. Make sure that `rustup`, `cargo`, `node`, a JDK 21 (`java`), `kotlinc` 2.4
   and `swiftc` are on `PATH`. The step `toolchain` gives one line for each
   missing tool. When `cargo` is only in `~/.cargo/bin`, run
   `. "$HOME/.cargo/env"` in the shell first. The script adds a missing Rust
   target with `rustup` after a message.
4. Mount the lab volume of `LAB_HOME` (`tools/platform-spikes/lab-env.sh`).
   The benchmark writes its build there.

Do these steps for each run:

1. Make sure that the architect has put `wp/WP-09` on the shared disk and
   written `out/commit.txt` (see [No git](#no-git)).
2. Make sure that the kit is in `out/ffi-android-kit/` (see [The kit](#the-kit)).
3. Connect a phone with USB debugging on, or start the lab emulator on port
   5600: `LAB_PORT=5600 sh tools/platform-spikes/lab/emulator.sh start 37`.
   The scripts never use `emulator-5554`; it can stay online. To run only the
   iOS part, connect no device.
4. Run `sh tools/ffi-mobile/mac.sh`. For a short benchmark, run
   `RQ_BENCH_QUICK=1 sh tools/ffi-mobile/mac.sh`.
5. Read the summary at the end. It is also in
   `out/ffi-mobile-summary-<YYYYMMDD-HHMM>.txt`.

`mac.sh` does these steps:

1. It reads the commit id from `out/commit.txt` (see [No git](#no-git)).
   Without a valid id, it prints a warning and writes `commit unknown` in
   the summary. The run goes on.
2. It looks at the online devices of `adb devices` other than
   `emulator-5554`. With one such device, it runs
   `sh tools/ffi-android/device.sh` with `RQ_ANDROID_SERIAL` set to it. With
   none, or with two or more and no `RQ_ANDROID_SERIAL`, it marks the step
   `skipped` with the reason. With `RQ_ANDROID_SERIAL` set, it passes it on.
3. It runs `sh tools/ffi-ios/run.sh`.
4. It writes the summary: one line per step (`android-device` and
   `ios/<step>`), the report directories and the result.

The reports go to `out/`: `out/ffi-android-report-<model>-<date>/` and
`out/ffi-ios-report-<date>/`. The exit status is 0 only when each step that
ran passed.

### No git

<Badge type="info" text="DESIGN" /> H-187. On the Mac, the repository is on a
shared disk that another user owns, and git refuses it. So `build.sh`,
`kit.sh`, `device.sh`, `tools/ffi-ios/run.sh` and `tools/ffi-mobile/mac.sh`
do not call git. `lib/repo.sh` gives them two rules:

- **Commit id.** The scripts read it from `out/commit.txt`: one line, 7 to 40
  characters `0-9` and `a-f`. The architect writes the file in the sandbox
  before each Mac run: `git rev-parse --short HEAD >out/commit.txt`. When the
  file is missing, empty or malformed, the script prints a warning line that
  ends with `commit: unknown`, uses `unknown` and goes on. The id has no
  `-dirty` mark.
- **Directories.** A build, kit or report directory must be outside the
  repository, or `out/` or below it (the root `.gitignore` has `/out/`). For
  any other path in the repository, the script stops with a line that names
  the directory (exit status 1 for `build.sh` and `kit.sh`, 2 for `run.sh`
  and `mac.sh`).

## Run on a device

<Badge type="info" text="DESIGN" /> WP-09 S3 T-02 and T-03 (DL-248, DL-275,
H-165, H-183). Two scripts split the work. `kit.sh` builds a device kit and
needs no device. `device.sh` pushes the kit to a device, runs it, removes it
and writes a report. `device.sh` needs only `sh` and `adb`.

### The kit

`sh tools/ffi-android/kit.sh [--out DIR]` writes the kit to
`out/ffi-android-kit/` (default). In the repository, the kit directory and
`RQ_KIT_BUILD_DIR` (default `out/ffi-android-kit-build/`) must be below `out/`
(see [No git](#no-git)). The script replaces an older kit, and refuses a directory that has other files.

| Path | Content |
|---|---|
| `lib/<abi>/librivqen_ffi.so` | The stripped `legacy` build of `build.sh` (features `legacy,jni`) |
| `lib/<abi>/libjnidispatch.so` | The native part of JNA 5.19.1 from `jna-5.19.1.aar` (Maven Central) |
| `lib/<abi>/libffi_bench.so` | The `ffi-bench` library, release, stripped |
| `tests/<abi>/<name>`, `list.txt` | The `cargo test --no-run` binaries, stripped |
| `tests.json` | The test manifest: configurations, host files, skipped tests |
| `smoke.dex`, `page.html`, `page.sha256` | The smoke test and the page that it serves |
| `bench.dex` | The `ffi-bench` JVM harness for ART |
| `kit.json` | Commit, build host, tools, versions, and size and SHA-256 of each file |

The ABIs are `arm64-v8a` and `x86_64` (`RQ_KIT_ABIS`). Every `.so` file must
have `LOAD` segments aligned to 16 KiB.

The test binaries come from three configurations: `ffi-legacy`
(`-p rivqen-ffi --features legacy,jni`), `ffi-default` (`-p rivqen-ffi
--features jni`) and `stream` (`-p rivqen-stream`). No test reads a host file
at run time. `ffi_header`, `ffi_lifecycle_store` and `ffi_lifecycle_legacy`
compile their fixtures in (`include_bytes!`, `include_str!`). The stores use
`TMPDIR`. The test `ffi_jni_host` needs a JDK on the host and has `#[ignore]`,
so it does not run. If a new test reads the environment or starts a process,
`kit.sh` stops until its manifest names that test.

The JNA AAR has a pinned SHA-256
(`b57125cb7d16253f0d65a80f7d3a4c3664effa711b8bdbb7f87fb572ce1624ed`, the value
in the Gradle verification metadata of `ffi-bench`) and a pinned SHA-1
(`af25a9b1e286a62e2786388671c703b9a1f75a65`). After a download, the script
also compares the published `.sha1` file with the pin. To use a local copy,
set `RQ_JNA_AAR`. The script checks the local copy the same way. Cargo
downloads crates only through the lockfiles (`--locked`).

`smoke.dex` holds the generated bindings, `dev.rivqen.NativeStream`, JNA, the
Kotlin standard library and `smoke/*.kt`. `kotlinc` compiles the smoke sources
against `android.jar`, not the JDK, so a call that ART does not have fails in
the build. `bench.dex` holds the unchanged harness of
`tools/platform-spikes/ffi-bench/jvm` and its UniFFI bindings. The harness
compiles against the JDK, as its Gradle build does: with `android.jar`,
`ByteBuffer.flip()` gives a `Buffer`, and `Main.kt` does not compile.

### The smoke test

`SmokeKt` prints one JSON line per check, then a `summary` line:

| Check | What it does |
|---|---|
| `page_sha256` | The served page has the SHA-256 of the kit |
| `load_library` | `System.load` of `librivqen_ffi.so` (the JNI functions); UniFFI loads the same file through JNA |
| `abi_version` | `ffiAbiVersion()` is `0x80000001` (the `legacy` build) |
| `store_open` | `FfiStore.open` in the run directory, with a key port that keeps its keys in the run directory |
| `first_navigation_stores_the_page` | A legacy quick navigation. The main serves the page through the events and the byte channel. The commit of the page gives `APPLIED` |
| `stored_navigation` | The second navigation finds the stored page (its request has `if-none-match` and `template-tag`) and gives `LoadDocument` |
| `document_sha256_jni_direct` | Reads the document with `NativeStream.readDirect` (JNI, direct buffer) and compares the SHA-256 |
| `document_sha256_uniffi_channel_c_abi` | Reads the next document with `rq_stream_read` through JNA. The registry address comes from the UniFFI object `FfiStreamChannel`. Compares the SHA-256 |
| `engine_release_during_read_gives_closed` | Reads 8 bytes, releases the engine, then gets `CLOSED` from read, `available` and `close` (H-183) |
| `store_shutdown` | The store closes |

<Badge type="warning" text="RESEARCH" /> The UniFFI interface has no read
function for the byte channel: UniFFI gives the channel object and its address,
and the C ABI moves the bytes (FFI §8.4). The check
`document_sha256_uniffi_channel_c_abi` is this path.

### Steps on the Mac

Do these steps one time:

1. Make sure that the architect has put `wp/WP-09` on the shared disk and
   written `out/commit.txt` (see [No git](#no-git)).
2. Get the kit. The architect builds it in the sandbox into
   `out/ffi-android-kit/` on the shared disk. To build it on the Mac, do
   these steps:
   1. Install the Rust targets: `rustup target add aarch64-linux-android x86_64-linux-android`.
   2. Set `ANDROID_NDK_HOME` to NDK r30 (`30.0.16138531`), and set
      `ANDROID_HOME` to the SDK with `build-tools` and `platforms`.
   3. Make sure that `java` (JDK 21), `kotlinc` (2.4) and `curl` are on
      `PATH`. If `kotlinc` is not the standard distribution, set
      `KOTLIN_STDLIB`.
   4. Run `sh tools/ffi-android/kit.sh`.

Do these steps for each run:

1. Connect a phone with USB debugging on, or start the emulator on port 5600.
   Do not use `emulator-5554`: the script refuses it.
2. Run `adb devices`. Make sure that the device shows `device`.
3. Run `sh tools/ffi-android/device.sh`.
4. To select the device explicitly, add `--serial <serial>`. This is
   necessary when more than one device is connected. Without `--serial`, the
   script selects the only online device and prints its model and masked
   serial before the push.
5. Read the last two lines. They give `PASS` or `FAIL`, the counts and the
   report directory.

Options: `--kit DIR` (default `out/ffi-android-kit`), `--serial S` (or
`RQ_ANDROID_SERIAL`), and one step: `check` (device and kit ABI only, no
push), `test`, `smoke`, `bench` or `all` (default). `RQ_BENCH_QUICK=1` gives a
short benchmark (5 warm-up and 20 measured documents). The sandbox does not
connect to a device: the human runs the device steps on the Mac with
`sh tools/ffi-mobile/mac.sh`.

### What the runner does

1. Before any `adb` call, it checks the names: each test binary in
   `list.txt` and each file and ABI directory of `lib/` and `tests/` must
   match `[A-Za-z0-9._-]+`, must not be `.` or `..`, and must not start with
   `-`. It refuses the kit when a name does not match.
2. It picks the device: `--serial` (explicit), else `RQ_ANDROID_SERIAL`, else
   the only online device other than `emulator-5554`. It refuses
   `emulator-5554`, no device, and two or more devices (other than
   `emulator-5554`) without a serial. The terminal shows the serial masked (the
   first and the last 4 characters, for example `emul…5600`). Only the error
   lines that tell you which `--serial` to give show the full serial. When it
   selects the only device, it prints a `selected <model> (<masked serial>)`
   line before the push; the line also says when `emulator-5554` was online
   and left out. It compares the serial with the `adb devices` list as a fixed
   string (`grep -Fx`), not as a pattern.
3. It reads only the model, the Android version, the API level, the ABI list,
   the CPU count and the load. It removes the control characters (other than
   the newline) from this device text before it prints or writes it, so an
   escape sequence of a device cannot reach the terminal. It picks the first ABI of the device that the
   kit has. With API 27 or lower, steps `all` and `smoke` stop before the
   push. Step `test` goes on.
4. Before the push, it compares the SHA-256 of each file to push with
   `kit.json` (`sha256sum` on Linux, `shasum -a 256` on macOS). A changed
   file, a missing file, or a file that `kit.json` does not list stops the
   run. It pushes only these files, file by file, not directories. It keeps
   the SHA-256 list in a variable (no temporary file), and gives each file
   path to `adb push` as one argument, so a kit path with a space works.
5. It makes the run directory `/data/local/tmp/rivqen-<run id>` with `mkdir`
   (without `-p`). If the directory exists, the run stops and the directory
   stays. The script removes only a directory of the form
   `/data/local/tmp/rivqen-<digits>-<digits>`, and only one that it made.
6. It runs each test binary with `TMPDIR` in the run directory, and reads the
   exit status and the `test result:` line.
7. It runs the smoke test with `app_process` (`CLASSPATH=smoke.dex`, and
   `java.library.path`, `jna.boot.library.path` and `jna.library.path` set to
   the `lib` directory). The smoke test needs API 28 or later
   (`Reference.reachabilityFence`).
8. It runs the benchmark: the self-check, then one `app_process` per case
   (read and write; `uniffi-kotlin`, `jni-direct`, `jni-bytearray`; chunks of
   16 KiB and 64 KiB; documents of 1 MiB). It reads `/proc/loadavg` at the
   start and the end, and warns when the 1-minute load is above half of the
   CPUs.
9. It removes the run directory at the end, also after a failure, a lost
   connection or a signal (Ctrl-C).

Each `adb` call reads `/dev/null`: `adb shell` forwards its standard input to
the device, so it must never get the list that the test loop reads. The loop
reads the list on descriptor 3, and the run fails when fewer binaries ran than
the kit lists (`binaries_listed` in `report.json`).

Each shell command on the device ends with its exit status. The line
`RQ_EXIT=<status>` must be the last line of the output. If it is missing, or
another line comes after it, the connection is lost: the script writes the report so far, tries to
remove the run directory, and stops with exit status 1. It reads no logcat.

### The report

The report directory is `out/ffi-android-report-<model>-<YYYYMMDD-HHMM>/`
(`RQ_REPORT_ROOT` changes `out/`):

| Path | Content |
|---|---|
| `report.json` | Result, device, the `kit.json` content, the count of listed and run test binaries, each test binary (result, exit, passed, failed, ignored), the smoke checks, the benchmark result and load, start and end times |
| `tests/<name>.log` | The output of each test binary |
| `smoke.log`, `smoke.jsonl` | The smoke output and its JSON lines |
| `bench/<direction>-<path>-<chunk>.json`, `.log` | Each benchmark case |
| `bench/android-device.json` | The cases in the form of the other `ffi-bench` targets (`merge.mjs`), when `node` is on `PATH`. `bench/merge-command.txt` always has the command; each value in it is in single quotes (a `'` becomes `'\''`), so a model name or a load text with a quote stays text when you paste the command |
| `push.log` | The output of `adb push` |

The exit status is 0 only when each test binary, each smoke check and each
benchmark case passed. The report has no serial number. The architect copies
`bench/android-device.json` to `evidence/spikes/wp-09/ffi/android-device.json`
and the result to `evidence/wp-09/`.

### Tests of the scripts

1. Run `sh tools/ffi-android/lib/device-test.sh`. It runs `device.sh` with a
   fake `adb` that records each call and gives fixed output. It needs
   `python3` to read `report.json`. The cases of the security review: the
   names `.`, `..` and `-rf`, a serial with a `.`, a kit path with a space, a
   model with a quote in the pasted merge command, a model with control
   characters, a line after the status line, and no temporary file in
   `TMPDIR`.
2. After `kit.sh`, run `sh tools/ffi-android/lib/host-smoke.sh`. It runs the
   smoke sources and the benchmark harness on the host JVM with the host
   builds of the libraries.

<Badge type="tip" text="FACT" /> Measured on 2026-12-18 in the sandbox (Linux
arm64, Rust 1.99.1, Swift `clang` 21 with the sysroot of NDK r31 beta1, d8
9.0.3-dev, `android.jar` 36.1, Kotlin 2.4.20, OpenJDK 21.0.13):

- `kit.sh` finishes with exit status 0: 79 files, 194 148 KiB. Each ABI has
  32 test binaries (`arm64-v8a` 87 088 KiB, `x86_64` 92 608 KiB). The
  `arm64-v8a` libraries: `librivqen_ffi.so` 3 725 400 bytes,
  `libjnidispatch.so` 176 520 bytes, `libffi_bench.so` 696 536 bytes.
  `smoke.dex` 2 752 904 bytes, `bench.dex` 2 561 048 bytes.
- `host-smoke.sh`: the 10 smoke checks pass on the JVM. The bench self-check
  and the six cases with chunks of 16 KiB pass.
- `device-test.sh`: 31 cases pass (2026-12-20, with the cases of `emulator-5554` next to another device).

<Badge type="warning" text="RESEARCH" /> Not yet run on a device (the sandbox
has none). Open points for the first device run:

- d8 9.0.3 warns that the Kotlin 2.4 metadata is newer than it can read. The
  warnings do not stop the build. The ffi-bench README reports the same for
  d8 of build-tools 36 and none for 37.
- The harness calls `ByteBuffer.flip()` with the return type `ByteBuffer`
  (Java 9). The lowest API level of ART that has this method: NOT FOUND. The
  harness ran on API 37 in WP-04.
- The sandbox kit has a beta NDK and a compiler that is not the NDK compiler
  (R-17).
