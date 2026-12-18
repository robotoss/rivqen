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

`lib/test.sh` tests the two checkers on the fixture lists in `lib/fixtures/`
and on names from the real header and `jni.rs`. It needs no compiler.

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

All output goes to `RQ_ANDROID_BUILD_DIR`, default `target/ffi-android/` of
the repository (git ignores `target/`). The script refuses a build directory in
the repository that git does not ignore. An outer `CARGO_TARGET_DIR` does not
apply.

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
