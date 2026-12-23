#!/bin/sh
# SPDX-License-Identifier: Apache-2.0
# SPDX-FileCopyrightText: The Rivqen Authors
#
# Tests of tools/ffi-ios/run.sh, tools/ffi-mobile/mac.sh and
# lib/check-archive.sh without a Mac (WP-09 S3 T-07). Fake uname, xcrun,
# xcodebuild, xcode-select, rustup, cargo, codesign, plutil, adb and git go
# first on PATH (the fake git marks the case as failed: the scripts never call
# git, H-187); fake sim.sh, ffi-bench, ffi-host, ffi-bindgen, Android build and
# device.sh go into the test seams (RQ_IOS_*, RQ_MOBILE_*). Each fake writes
# its calls to one log, so a case can check what ran.
#
# Usage: sh tools/ffi-ios/lib/test.sh
# Needs: a POSIX shell, awk, sed, grep and python3 (the JSON check).
# Exit code: 0 when every case passes, 1 otherwise.
set -u
here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../../.." && pwd)
work=$(mktemp -d "${TMPDIR:-/tmp}/rq-ffi-ios-test.XXXXXX")
trap 'rm -rf "$work"' EXIT
failed=0
passed=0
bin=$work/bin
mkdir -p "$bin"

fake() { # fake <name>: the script on stdin becomes $bin/<name>
    cat >"$bin/$1"
    chmod +x "$bin/$1"
}

# --- fakes -------------------------------------------------------------------------
# git: any call fails the case (expect_exit checks the mark after each command).
fake git <<EOF
#!/bin/sh
echo "git \$*" >>"$work/git-called"
echo "fake git: called with \$*" >&2
exit 99
EOF
fake uname <<'EOF'
#!/bin/sh
case "${1:-}" in
    -s) echo "${FAKE_UNAME_S:-Darwin}" ;;
    -m) echo "${FAKE_UNAME_M:-arm64}" ;;
    *) echo "${FAKE_UNAME_S:-Darwin}" ;;
esac
EOF
fake sw_vers <<'EOF'
#!/bin/sh
echo 26.2
EOF
fake xcode-select <<'EOF'
#!/bin/sh
echo "xcode-select $*" >>"$FAKE_STATE/calls"
echo /Applications/Xcode.app/Contents/Developer
EOF
fake xcodebuild <<'EOF'
#!/bin/sh
echo "xcodebuild $*" >>"$FAKE_STATE/calls"
case "$1" in
    -version) printf 'Xcode 27.0\nBuild version 27A100\n' ;;
    -create-xcframework)
        out=""
        while [ $# -gt 0 ]; do
            [ "$1" != -output ] || out=$2
            shift
        done
        # FAKE_XCF_SIM_ID: the identifier (directory) of the simulator library.
        sim_id=${FAKE_XCF_SIM_ID:-ios-arm64-simulator}
        for slice in ios-arm64 "$sim_id"; do
            mkdir -p "$out/$slice/Headers"
            echo "archive $slice" >"$out/$slice/librivqen_ffi.a"
            echo "module rivqen_ffiFFI {}" >"$out/$slice/Headers/module.modulemap"
        done
        python3 - "$out/Info.plist" "$sim_id" <<'PY'
import plistlib, sys
lib = lambda i, extra: dict({"BinaryPath": "librivqen_ffi.a", "HeadersPath": "Headers", "LibraryIdentifier": i,
                             "LibraryPath": "librivqen_ffi.a", "SupportedArchitectures": ["arm64"],
                             "SupportedPlatform": "ios"}, **extra)
plistlib.dump({"AvailableLibraries": [lib("ios-arm64", {}), lib(sys.argv[2], {"SupportedPlatformVariant": "simulator"})],
               "CFBundlePackageType": "XFWK", "XCFrameworkFormatVersion": "1.0"}, open(sys.argv[1], "wb"))
PY
        ;;
    *) exit 1 ;;
esac
EOF
fake xcrun <<'EOF'
#!/bin/sh
echo "xcrun $*" >>"$FAKE_STATE/calls"
if [ "$1" = --sdk ]; then
    sdk=$2
    shift 2
    case "$1" in
        --show-sdk-path) echo "/fake/$sdk.sdk"; exit 0 ;;
        --show-sdk-version) echo 27.0; exit 0 ;;
    esac
fi
case "$1" in
    swiftc)
        [ "${2:-}" != --version ] || { echo "Swift version 6.4 (fake)"; exit 0; }
        [ "${FAKE_SWIFTC:-pass}" = pass ] || { echo "error: fake swiftc failure" >&2; exit 1; }
        out=""
        lib=no
        while [ $# -gt 0 ]; do
            case "$1" in
                -o) out=$2 ;;
                *.a) lib=yes ;;
            esac
            shift
        done
        if [ "$lib" = yes ]; then head -c 5000 /dev/zero >"$out"; else head -c 1000 /dev/zero >"$out"; fi
        ;;
    nm)
        [ -z "${FAKE_NM_FAIL:-}" ] || { cat "$FAKE_NM"; echo "error: librivqen_ffi.a(x.rcgu.o): $FAKE_NM_FAIL" >&2; exit 1; }
        cat "$FAKE_NM"
        ;;
    strip) cp "$5" "$4" ;;
    size) printf '__TEXT\t__DATA\t__OBJC\tothers\tdec\thex\n4096\t512\t0\t0\t4608\t1200\n' ;;
    lipo) shift 2; cp "$1" "$4" ;;
    simctl)
        shift
        case "$1" in
            list)
                if [ "${3:-}" = --json ]; then
                    # FAKE_DEVICE_TYPES: the supportedDeviceTypes of every runtime, oldest first.
                    python3 - ${FAKE_RUNTIMES-27.0 18.5} <<'PY'
import json, os, sys
types = os.environ.get("FAKE_DEVICE_TYPES", "iPhone-15 iPhone-16-Pro iPad-Air-13").split()
dt = [{"identifier": "com.apple.CoreSimulator.SimDeviceType." + t, "name": t.replace("-", " "),
       "productFamily": "iPad" if t.startswith("iPad") else "iPhone"} for t in types]
rts = [{"identifier": "com.apple.CoreSimulator.SimRuntime.iOS-" + v.rstrip("!").replace(".", "-"),
        "version": v.rstrip("!"), "platform": "iOS", "isAvailable": not v.endswith("!"),
        "name": "iOS " + v.rstrip("!"), "supportedDeviceTypes": dt} for v in sys.argv[1:]]
rts.append({"identifier": "com.apple.CoreSimulator.SimRuntime.watchOS-40-0", "version": "40.0",
            "platform": "watchOS", "isAvailable": True, "supportedDeviceTypes": []})
print(json.dumps({"runtimes": rts}, indent=2))
PY
                    exit 0
                fi
                # FAKE_RUNTIMES: the iOS versions; a trailing ! marks one unavailable.
                echo "== Runtimes =="
                for v in ${FAKE_RUNTIMES-27.0 18.5}; do
                    id=com.apple.CoreSimulator.SimRuntime.iOS-$(echo "${v%!}" | tr . -)
                    case "$v" in
                        *!) echo "iOS ${v%!} (${v%!} - 24A434) - $id (unavailable, The path to the runtime bundle is missing)" ;;
                        *) echo "iOS $v ($v - 24A434) - $id" ;;
                    esac
                done
                echo "watchOS 40.0 (40.0 - 23R1) - com.apple.CoreSimulator.SimRuntime.watchOS-40-0"
                ;;
            install) ;;
            get_app_container) echo "$FAKE_STATE/container" ;;
            terminate) ;;
            launch)
                docs=$FAKE_STATE/container/Documents
                case "${FAKE_SMOKE:-pass}" in
                    pass)
                        printf '%s\n' '{"check":"abi_version","ok":true,"detail":"0x80000001"}' \
                            '{"check":"engine_release_during_read_gives_closed","ok":true,"detail":"closed"}' \
                            '{"check":"summary","ok":true,"passed":2,"failed":0}' >"$docs/smoke.jsonl"
                        echo ok >"$docs/status.txt"
                        ;;
                    fail)
                        printf '%s\n' '{"check":"abi_version","ok":false,"detail":"0x00000001"}' \
                            '{"check":"summary","ok":false,"passed":0,"failed":1}' >"$docs/smoke.jsonl"
                        echo "FAIL: 1 checks failed" >"$docs/status.txt"
                        ;;
                    hang)
                        echo $$ >"$FAKE_STATE/hang.pid"
                        exec sleep "${FAKE_HANG:-30}"
                        ;;
                esac
                ;;
            *) exit 1 ;;
        esac
        ;;
    *) exit 1 ;;
esac
EOF
# The tools of the later steps (tools/ffi-host): FAKE_JAVA is the version.
fake java <<'EOF'
#!/bin/sh
echo "Picked up JAVA_TOOL_OPTIONS: -Dx=y" >&2
echo "openjdk version \"${FAKE_JAVA:-21.0.5}\" 2025-10-21" >&2
EOF
fake kotlinc <<'EOF'
#!/bin/sh
echo "kotlinc $*" >>"$FAKE_STATE/calls"
EOF
fake swiftc <<'EOF'
#!/bin/sh
echo "swiftc $*" >>"$FAKE_STATE/calls"
EOF
fake node <<'EOF'
#!/bin/sh
echo v24.0.0
EOF
fake rustup <<'EOF'
#!/bin/sh
echo "rustup $*" >>"$FAKE_STATE/calls"
case "$1 $2" in
    "target list") printf '%s\n' ${FAKE_TARGETS-aarch64-apple-ios aarch64-apple-ios-sim aarch64-linux-android x86_64-linux-android} ;;
    "target add") ;;
    *) exit 1 ;;
esac
EOF
fake rustc <<'EOF'
#!/bin/sh
echo "rustc 1.99.1 (fake)"
EOF
fake cargo <<'EOF'
#!/bin/sh
echo "cargo $* IPHONEOS_DEPLOYMENT_TARGET=${IPHONEOS_DEPLOYMENT_TARGET:-}" >>"$FAKE_STATE/calls"
case "$1" in
    fetch) : >"$FAKE_STATE/cargo-fetched" ;;
    build) ;;
    rustc)
        # An empty cargo cache: an --offline build fails before a fetch.
        case " $* " in
            *" --offline "*)
                [ -e "$FAKE_STATE/cargo-fetched" ] ||
                    { echo "error: no matching package named \`proptest\` found (offline mode, via --offline)" >&2; exit 101; }
                ;;
        esac
        t=""
        while [ $# -gt 0 ]; do
            [ "$1" != --target ] || t=$2
            shift
        done
        mkdir -p "$CARGO_TARGET_DIR/$t/release"
        echo "archive $t" >"$CARGO_TARGET_DIR/$t/release/librivqen_ffi.a"
        echo "note: native-static-libs: -lSystem -lc -lm" >&2
        ;;
    *) exit 1 ;;
esac
EOF
fake codesign <<'EOF'
#!/bin/sh
echo "codesign $*" >>"$FAKE_STATE/calls"
EOF
# plutil: -lint, and -extract <keypath> raw -o - <file> (XML plist or JSON).
fake plutil <<'EOF'
#!/bin/sh
echo "plutil $*" >>"$FAKE_STATE/calls"
[ "$1" = -extract ] || exit 0
exec python3 - "$2" "$6" <<'PY'
import json, plistlib, sys
data = open(sys.argv[2], "rb").read()
v = json.loads(data) if data.lstrip().startswith(b"{") else plistlib.loads(data)
try:
    for k in sys.argv[1].split("."):
        v = v[int(k)] if isinstance(v, list) else v[k]
except (KeyError, IndexError, ValueError):
    sys.exit(1)
print(("true" if v else "false") if isinstance(v, bool) else v)
PY
EOF
command -v shasum >/dev/null 2>&1 || fake shasum <<'EOF'
#!/bin/sh
shift 2
sha256sum "$@"
EOF
fake fake-bindgen <<'EOF'
#!/bin/sh
echo "bindgen $*" >>"$FAKE_STATE/calls"
out=""
while [ $# -gt 0 ]; do
    [ "$1" != --out ] || out=$2
    shift
done
mkdir -p "$out/swift"
echo "// bindings" >"$out/swift/rivqen_ffi.swift"
echo "/* header */" >"$out/swift/rivqen_ffiFFI.h"
EOF
# sim.sh: devices in $FAKE_STATE/devices ("udid name state"); the name of a
# command is rivqen-p2-$LAB_SIM_TAG-<os>, as in the real script.
fake fake-sim <<'EOF'
#!/bin/sh
echo "sim LAB_SIM_TAG=${LAB_SIM_TAG:-} $*" >>"$FAKE_STATE/calls"
echo "${LAB_SIM_DEVICE_TYPE:-}" >"$FAKE_STATE/sim-device-type"
devices=$FAKE_STATE/devices
touch "$devices"
name=rivqen-p2-${LAB_SIM_TAG:-}-${2:-}
case "$1" in
    list) awk -v p="rivqen-p2-${LAB_SIM_TAG:-}-" 'index($2, p) == 1' "$devices" ;;
    create)
        [ "${FAKE_SIM_CREATE:-pass}" = pass ] || exit 1
        echo "UDID-$2 $name Shutdown" >>"$devices"
        ;;
    boot) sed -i.bak "s/ $name Shutdown\$/ $name Booted/" "$devices" ;;
    delete) awk -v n="$name" '$2 != n' "$devices" >"$devices.new" && mv "$devices.new" "$devices" ;;
    *) exit 1 ;;
esac
EOF
fake fake-bench <<'EOF'
#!/bin/sh
echo "bench LAB_SIM_TAG=${LAB_SIM_TAG:-} warmup=${RQ_FFI_WARMUP:-} docs=${RQ_FFI_DOCS:-} $*" >>"$FAKE_STATE/calls"
echo "${LAB_SIM_DEVICE_TYPE:-}" >"$FAKE_STATE/bench-device-type"
mkdir -p "$FAKE_STATE/bench"
echo '{"target": "ios-sim-27.0"}' >"$FAKE_STATE/bench/ios-sim-$2.json"
echo "== done: $FAKE_STATE/bench"
EOF
fake fake-host <<'EOF'
#!/bin/sh
echo "host FFI_HOST_ONLY=${FFI_HOST_ONLY:-}" >>"$FAKE_STATE/calls"
for c in marker_scan_finds_a_planted_marker marker_scan_records_and_enums marker_scan_engine_output redacted_text_is_exact dump_shows_the_fields; do
    [ "$c" = "${FAKE_HOST_MISSING:-}" ] || echo "PASS swift default $c"
done
echo "ffi-host: all cases passed."
EOF
fake fake-android-build <<'EOF'
#!/bin/sh
echo "android ANDROID_NDK_HOME=${ANDROID_NDK_HOME:-} RQ_ANDROID_CLANG_DIR=${RQ_ANDROID_CLANG_DIR:-}" >>"$FAKE_STATE/calls"
mkdir -p "$RQ_ANDROID_BUILD_DIR"
echo '{"schema": "rivqen-ffi-android-sizes/1", "builds": []}' >"$RQ_ANDROID_BUILD_DIR/sizes.json"
EOF
fake adb <<'EOF'
#!/bin/sh
echo "adb $*" >>"$FAKE_STATE/calls"
echo "List of devices attached"
for d in ${FAKE_ADB_DEVICES:-}; do printf '%s\tdevice\n' "$d"; done
EOF
fake fake-device <<'EOF'
#!/bin/sh
echo "device RQ_ADB=${RQ_ADB:-} RQ_BENCH_QUICK=${RQ_BENCH_QUICK:-} RQ_ANDROID_SERIAL=${RQ_ANDROID_SERIAL:-}" >>"$FAKE_STATE/calls"
echo "ffi-android device: ${FAKE_DEVICE:-PASS} tests 2/2 binaries"
echo "ffi-android device: report: $RQ_REPORT_ROOT/ffi-android-report-fake"
[ "${FAKE_DEVICE:-PASS}" = PASS ]
EOF
fake fake-ios <<'EOF'
#!/bin/sh
echo "ios RQ_BENCH_QUICK=${RQ_BENCH_QUICK:-} RQ_IOS_SIM_OS=${RQ_IOS_SIM_OS:-} LAB_HOME=${LAB_HOME:-}" >>"$FAKE_STATE/calls"
r=$RQ_REPORT_ROOT/ffi-ios-report-fake
mkdir -p "$r"
printf 'toolchain    pass     ok\nios-smoke    %s     smoke\nresult %s\n' "${FAKE_IOS:-pass}" "${FAKE_IOS:-pass}" >"$r/summary.txt"
echo "ffi-ios: report: $r"
[ "${FAKE_IOS:-pass}" = pass ]
EOF

# A symbol list of a good archive (nm -gU form) and the real header.
header=$repo/crates/rivqen-ffi/include/rivqen_stream.h
{
    echo "librivqen_ffi.a(rivqen_ffi.o):"
    sed -n 's/^[A-Za-z_].*[ *]\(rq_[A-Za-z0-9_]*\)(.*);$/0000000000001000 T _\1/p' "$header"
    echo "0000000000003000 T _ffi_rivqen_ffi_uniffi_contract_version"
    echo "0000000000003100 T _uniffi_rivqen_ffi_fn_func_ffi_abi_version"
    echo "0000000000004000 T _sqlite3_open"
    echo ""
} >"$work/nm-good.txt"

# --- runner ------------------------------------------------------------------------
# setup: a fresh state for one case (devices, container, calls, LAB_HOME, SDK).
setup() {
    st=$work/case
    rm -rf "$st"
    mkdir -p "$st/container/Documents" "$st/vol/lab" "$st/out" "$st/sdk/ndk/30.0.16138531"
    echo "Pkg.Revision = 30.0.16138531" >"$st/sdk/ndk/30.0.16138531/source.properties"
    : >"$st/calls"
    # A simulator of another lane and of the user: never touched.
    printf 'UDID-OTHER rivqen-p2-ffi-27.0 Booted\nUDID-USER iPhone-of-the-user Booted\n' >"$st/devices"
}
# ios [args...]: run.sh with every fake; output in $st/out.txt and $st/err.txt.
ios() {
    # NO_LAB_HOME=1: LAB_HOME is not set (the default of lab-env.sh applies).
    lab_home_arg=LAB_HOME=$st/vol/lab
    [ -z "${NO_LAB_HOME:-}" ] || lab_home_arg=RQ_TEST_NO_LAB_HOME=1
    env -u LAB_HOME PATH="$bin:$PATH" FAKE_STATE="$st" FAKE_NM="${FAKE_NM:-$work/nm-good.txt}" \
        "$lab_home_arg" ANDROID_HOME="$st/sdk" RQ_REPORT_ROOT="$st/out" RQ_IOS_BUILD_DIR="$st/build" \
        RQ_IOS_SIM="$bin/fake-sim" RQ_IOS_BENCH="$bin/fake-bench" RQ_IOS_HOST="$bin/fake-host" \
        RQ_IOS_BINDGEN="$bin/fake-bindgen" RQ_IOS_ANDROID_BUILD="$bin/fake-android-build" \
        sh "$repo/tools/ffi-ios/run.sh" "$@" >"$st/out.txt" 2>"$st/err.txt"
}
mac() {
    env PATH="$bin:$PATH" FAKE_STATE="$st" RQ_REPORT_ROOT="$st/out" \
        RQ_MOBILE_DEVICE="$bin/fake-device" RQ_MOBILE_IOS="$bin/fake-ios" \
        sh "$repo/tools/ffi-mobile/mac.sh" "$@" >"$st/out.txt" 2>"$st/err.txt"
}
ok() {
    echo "PASS $1"
    passed=$((passed + 1))
}
bad() {
    echo "FAIL $1: $2"
    sed 's/^/     /' "$st/err.txt" 2>/dev/null | tail -n 5
    failed=$((failed + 1))
}
# expect_exit <case> <want> <command...>
expect_exit() {
    name=$1 want=$2
    shift 2
    "$@"
    got=$?
    if [ -e "$work/git-called" ]; then
        bad "$name" "git was called: $(cat "$work/git-called")"
        rm -f "$work/git-called"
        return 1
    fi
    if [ "$got" = "$want" ]; then return 0; fi
    bad "$name" "exit $got, want $want"
    return 1
}
report_dir() {
    ls -d "$st"/out/ffi-ios-report-* 2>/dev/null | head -n 1
}
# step_status <step>: the status column of summary.txt.
step_status() {
    awk -v s="$1" '$1 == s { print $2 }' "$(report_dir)/summary.txt"
}
json_ok() {
    python3 -c 'import json, sys; json.load(open(sys.argv[1]))' "$1" 2>>"$st/err.txt"
}
has_call() {
    grep -q -- "$1" "$st/calls"
}

# --- check-archive -----------------------------------------------------------------
setup
archive() { sh "$here/check-archive.sh" "$1" "$header" >"$st/out.txt" 2>"$st/err.txt"; }
if expect_exit archive_good_list 0 archive "$work/nm-good.txt"; then
    if grep -q '^archive ok: 4 C ABI, 2 UniFFI functions, no Java_ symbol$' "$st/out.txt"; then ok archive_good_list
    else bad archive_good_list "$(cat "$st/out.txt")"; fi
fi
grep -v '_rq_stream_close$' "$work/nm-good.txt" >"$work/nm-no-close.txt"
expect_exit archive_missing_c_function 1 archive "$work/nm-no-close.txt" &&
    { grep -q 'missing C ABI function: rq_stream_close' "$st/err.txt" && ok archive_missing_c_function ||
        bad archive_missing_c_function "no message"; }
{ cat "$work/nm-good.txt"; echo "0000000000005000 T _Java_dev_rivqen_NativeStream_read"; } >"$work/nm-java.txt"
expect_exit archive_java_symbol_fails 1 archive "$work/nm-java.txt" &&
    { grep -q 'Java_ symbol in an iOS build' "$st/err.txt" && ok archive_java_symbol_fails || bad archive_java_symbol_fails "no message"; }
sed 's/ T _rq_stream_read$/ U _rq_stream_read/' "$work/nm-good.txt" >"$work/nm-undef.txt"
expect_exit archive_c_function_not_text_fails 1 archive "$work/nm-undef.txt" &&
    { grep -q 'wrong type U (want T): rq_stream_read' "$st/err.txt" && ok archive_c_function_not_text_fails ||
        bad archive_c_function_not_text_fails "no message"; }
grep -v 'uniffi_contract_version' "$work/nm-good.txt" >"$work/nm-no-contract.txt"
expect_exit archive_missing_contract_fails 1 archive "$work/nm-no-contract.txt" && ok archive_missing_contract_fails
expect_exit archive_usage_error 2 sh "$here/check-archive.sh" "$work/nm-good.txt" 2>/dev/null && ok archive_usage_error

# --- run.sh: arguments and OS ------------------------------------------------------
setup
linux_run() {
    env FAKE_UNAME_S=Linux PATH="$bin:$PATH" RQ_REPORT_ROOT="$st/out" RQ_IOS_BUILD_DIR="$st/build" \
        sh "$repo/tools/ffi-ios/run.sh" >"$st/out.txt" 2>"$st/err.txt"
}
if expect_exit run_refuses_linux 2 linux_run; then
    if grep -q 'runs only on macOS (this host is Linux)' "$st/err.txt" && [ -z "$(ls "$st/out")" ]; then
        ok run_refuses_linux
    else bad run_refuses_linux "no clear line, or a report was made"; fi
fi
for args in "--only foo" "--skip" "--bogus" "--sim-os 27" "--sim-os 27.0;x" "--sim-os"; do
    setup
    # shellcheck disable=SC2086
    expect_exit "run_usage_error ($args)" 2 ios $args && ok "run_usage_error ($args)"
done
setup
expect_exit run_unknown_step_names_it 2 ios --only foo && { grep -q "unknown step 'foo'" "$st/err.txt" &&
    grep -q 'steps: toolchain xcframework macos-host ios-smoke ios-bench android-r30' "$st/err.txt" &&
    ok run_unknown_step_names_it || bad run_unknown_step_names_it "no step list"; }

# --- run.sh: every step passes -----------------------------------------------------
setup
if expect_exit run_all_steps_pass 0 ios; then
    r=$(report_dir)
    want="toolchain:pass xcframework:pass macos-host:pass ios-smoke:pass ios-bench:pass android-r30:pass"
    got=""
    for s in toolchain xcframework macos-host ios-smoke ios-bench android-r30; do got="$got $s:$(step_status "$s")"; done
    if [ "${got# }" = "$want" ] && grep -q '^result pass$' "$r/summary.txt"; then ok run_all_steps_pass
    else bad run_all_steps_pass "$got"; fi
    if json_ok "$r/report.json" && python3 - "$r/report.json" <<'EOF'
import json, sys
r = json.load(open(sys.argv[1]))
assert r["schema"] == "rivqen-ffi-ios-report/1" and r["result"] == "pass", r
steps = {s["name"]: s for s in r["steps"]}
assert list(steps) == ["toolchain", "xcframework", "macos-host", "ios-smoke", "ios-bench", "android-r30"]
x = steps["xcframework"]["data"]
assert sorted(s["slice"] for s in x["slices"]) == ["ios-arm64", "ios-arm64-simulator"], x
s0 = [s for s in x["slices"] if s["slice"] == "ios-arm64-simulator"][0]
assert s0["target"] == "arm64-apple-ios18.0-simulator" and s0["linked_delta"] == 4000 and s0["app_text"] == 4096, s0
assert steps["ios-smoke"]["data"]["passed"] == 2 and steps["ios-smoke"]["data"]["failed"] == 0
assert steps["ios-smoke"]["data"]["device"]["name"] == "rivqen-p2-ffi3-27.0"
assert steps["ios-bench"]["data"]["target"] == "ios-sim-27.0"
assert steps["android-r30"]["data"]["sandbox"]["builds"][0]["stripped"] == 3721048
assert len(steps["macos-host"]["data"]["swift_text_form_cases_passed"]) == 5
assert r["bench_quick"] is False
EOF
    then ok run_report_form; else bad run_report_form "report.json content"; fi
    # The simulator: created, booted and deleted with the tag ffi3 only.
    if has_call 'sim LAB_SIM_TAG=ffi3 create 27.0' && has_call 'sim LAB_SIM_TAG=ffi3 delete 27.0' &&
        [ -z "$(grep '^sim ' "$st/calls" | grep -v '^sim LAB_SIM_TAG=ffi3 \(list\|create 27.0\|boot 27.0\|delete 27.0\)$')" ] &&
        [ "$(cat "$st/devices")" = "UDID-OTHER rivqen-p2-ffi-27.0 Booted
UDID-USER iPhone-of-the-user Booted" ]; then ok run_simulator_name_rule_and_cleanup
    else bad run_simulator_name_rule_and_cleanup "$(grep '^sim ' "$st/calls" | tr '\n' ';')"; fi
    has_call 'simctl launch --console-pty --terminate-running-process UDID-27.0 dev.rivqen.ffi.smoke' &&
        has_call 'codesign --force --sign - --timestamp=none' && ok run_smoke_app_ad_hoc_and_launch ||
        bad run_smoke_app_ad_hoc_and_launch "launch or codesign call"
    has_call 'cargo rustc --locked --offline --release -p rivqen-ffi --features legacy --crate-type staticlib --target aarch64-apple-ios-sim -- --print native-static-libs IPHONEOS_DEPLOYMENT_TARGET=18.0' &&
        has_call 'xcrun --sdk iphonesimulator swiftc .*-target arm64-apple-ios18.0-simulator .* -lSystem -lc -lm -Xlinker -dead_strip' &&
        ! has_call 'target x86_64-apple-ios' && ok run_xcframework_builds_and_links || bad run_xcframework_builds_and_links "cargo or swiftc call"
    has_call 'bench LAB_SIM_TAG=ffi warmup=200 docs=1000 ios-sim 27.0' && ok run_bench_full_counts ||
        bad run_bench_full_counts "$(grep '^bench' "$st/calls")"
    has_call "android ANDROID_NDK_HOME=$st/sdk/ndk/30.0.16138531 RQ_ANDROID_CLANG_DIR=\$" && ok run_android_r30_ndk ||
        bad run_android_r30_ndk "$(grep '^android' "$st/calls")"
    ! has_call 'rustup target add' && ok run_no_install_when_targets_present || bad run_no_install_when_targets_present "rustup add ran"
fi

# --- run.sh: options ---------------------------------------------------------------
setup
if expect_exit run_only_one_step 0 ios --only toolchain; then
    [ "$(step_status toolchain) $(step_status ios-smoke) $(step_status android-r30)" = "pass skipped skipped" ] &&
        ! has_call '^sim ' && ok run_only_one_step || bad run_only_one_step "$(cat "$(report_dir)/summary.txt")"
fi
setup
if expect_exit run_skip_steps 0 ios --skip ios-bench --skip android-r30; then
    [ "$(step_status ios-smoke) $(step_status ios-bench) $(step_status android-r30)" = "pass skipped skipped" ] &&
        ! has_call '^bench' && ok run_skip_steps || bad run_skip_steps "$(cat "$(report_dir)/summary.txt")"
fi
setup
export RQ_BENCH_QUICK=1
if expect_exit run_bench_quick 0 ios --only ios-bench; then
    has_call 'bench LAB_SIM_TAG=ffi warmup=5 docs=20 ios-sim 27.0' &&
        grep -q '"bench_quick": true' "$(report_dir)/report.json" && ok run_bench_quick || bad run_bench_quick "counts"
fi
unset RQ_BENCH_QUICK
setup
if expect_exit run_sim_os_option 0 ios --only ios-bench --sim-os 18.5; then
    has_call 'ios-sim 18.5' && ok run_sim_os_option || bad run_sim_os_option "os not passed"
fi

# --- run.sh: failures and cleanup --------------------------------------------------
setup
export FAKE_SMOKE=fail
if expect_exit run_smoke_failure_cleans_up 1 ios; then
    [ "$(step_status xcframework) $(step_status ios-smoke) $(step_status ios-bench)" = "pass fail pass" ] &&
        has_call 'sim LAB_SIM_TAG=ffi3 delete 27.0' && ! grep -q ffi3 "$st/devices" &&
        [ "$(grep -n 'sim LAB_SIM_TAG=ffi3 delete 27.0' "$st/calls" | head -n 1 | cut -d: -f1)" -lt \
            "$(grep -n '^bench' "$st/calls" | cut -d: -f1)" ] &&
        grep -q '^result fail$' "$(report_dir)/summary.txt" && json_ok "$(report_dir)/report.json" &&
        ok run_smoke_failure_cleans_up || bad run_smoke_failure_cleans_up "$(cat "$(report_dir)/summary.txt")"
fi
unset FAKE_SMOKE
setup
export FAKE_SMOKE=hang FAKE_HANG=5 RQ_IOS_SMOKE_TIMEOUT=1
if expect_exit run_smoke_timeout_cleans_up 1 ios --only xcframework --only ios-smoke; then
    has_call 'simctl terminate UDID-27.0 dev.rivqen.ffi.smoke' && ! grep -q ffi3 "$st/devices" &&
        [ "$(step_status xcframework)" = pass ] &&
        grep -q 'no status from the smoke app in 1 s' "$(report_dir)/summary.txt" &&
        ok run_smoke_timeout_cleans_up || bad run_smoke_timeout_cleans_up "$(cat "$(report_dir)/summary.txt")"
fi
[ ! -f "$st/hang.pid" ] || kill "$(cat "$st/hang.pid")" 2>/dev/null || true
unset FAKE_SMOKE FAKE_HANG RQ_IOS_SMOKE_TIMEOUT
setup
export FAKE_SIM_CREATE=fail
if expect_exit run_create_failure_cleans_up 1 ios --only xcframework --only ios-smoke --only ios-bench; then
    # The step stops early; the runner deletes the device before the next step.
    has_call 'sim LAB_SIM_TAG=ffi3 delete 27.0' && ! has_call 'simctl install' &&
        [ "$(grep -n 'sim LAB_SIM_TAG=ffi3 delete 27.0' "$st/calls" | head -n 1 | cut -d: -f1)" -lt \
            "$(grep -n '^bench' "$st/calls" | cut -d: -f1)" ] &&
        ok run_create_failure_cleans_up || bad run_create_failure_cleans_up "no delete"
fi
unset FAKE_SIM_CREATE
setup
echo "UDID-OLD rivqen-p2-ffi3-27.0 Booted" >>"$st/devices"
if expect_exit run_old_device_deleted_first 0 ios --only xcframework --only ios-smoke; then
    first_delete=$(grep -n 'sim LAB_SIM_TAG=ffi3 delete 27.0' "$st/calls" | head -n 1 | cut -d: -f1)
    create=$(grep -n 'sim LAB_SIM_TAG=ffi3 create 27.0' "$st/calls" | head -n 1 | cut -d: -f1)
    [ -n "$first_delete" ] && [ -n "$create" ] && [ "$first_delete" -lt "$create" ] && grep -q UDID-OTHER "$st/devices" &&
        ok run_old_device_deleted_first || bad run_old_device_deleted_first "delete $first_delete, create $create"
fi
setup
if expect_exit run_smoke_needs_xcframework 1 ios --only ios-smoke; then
    grep -q 'run the step xcframework first' "$(report_dir)/summary.txt" && ! has_call '^sim LAB_SIM_TAG=ffi3 create' &&
        ok run_smoke_needs_xcframework || bad run_smoke_needs_xcframework "$(cat "$(report_dir)/summary.txt")"
fi
setup
(
    export FAKE_SMOKE=hang FAKE_HANG=20 RQ_IOS_SMOKE_TIMEOUT=30
    # env runs sh in place, so $! is the process of run.sh.
    env PATH="$bin:$PATH" FAKE_STATE="$st" FAKE_NM="$work/nm-good.txt" LAB_HOME="$st/vol/lab" \
        RQ_REPORT_ROOT="$st/out" RQ_IOS_BUILD_DIR="$st/build" RQ_IOS_SIM="$bin/fake-sim" \
        RQ_IOS_BINDGEN="$bin/fake-bindgen" sh "$repo/tools/ffi-ios/run.sh" --only xcframework --only ios-smoke \
        >"$st/out.txt" 2>"$st/err.txt" &
    pid=$!
    i=0
    while ! grep -q 'simctl launch' "$st/calls" 2>/dev/null && [ $i -lt 100 ]; do sleep 0.1; i=$((i + 1)); done
    sleep 0.3
    # TERM: a background job of a script starts with SIGINT ignored, so the
    # test sends TERM; INT and HUP use the same trap path in run.sh.
    kill -TERM "$pid"
    wait "$pid"
    echo $? >"$st/interrupt-exit"
)
code=$(cat "$st/interrupt-exit")
r=$(report_dir)
if [ "$code" = 143 ] && ! grep -q ffi3 "$st/devices" && [ -f "$r/report.json" ] && json_ok "$r/report.json" &&
    grep -q '^ios-smoke *fail *terminated during the step$' "$r/summary.txt" &&
    grep -q '^xcframework *pass' "$r/summary.txt"; then ok run_signal_cleans_up
else bad run_signal_cleans_up "exit $code; $(cat "$r/summary.txt" 2>/dev/null | tr '\n' ';')"; fi
[ ! -f "$st/hang.pid" ] || kill "$(cat "$st/hang.pid")" 2>/dev/null || true
setup
export FAKE_TARGETS="aarch64-apple-ios aarch64-linux-android x86_64-linux-android"
if expect_exit run_missing_target_added 0 ios --only toolchain; then
    has_call 'rustup target add aarch64-apple-ios-sim$' && grep -q 'Adding it now with: rustup target add aarch64-apple-ios-sim' "$st/out.txt" &&
        ok run_missing_target_added || bad run_missing_target_added "$(grep rustup "$st/calls" | tr '\n' ';')"
fi
setup
export RQ_IOS_NO_INSTALL=1
expect_exit run_missing_target_no_install 1 ios --only toolchain &&
    { ! has_call 'rustup target add' && grep -q 'missing Rust targets: aarch64-apple-ios-sim' "$(report_dir)/summary.txt" &&
        ok run_missing_target_no_install || bad run_missing_target_no_install "install ran"; }
unset FAKE_TARGETS RQ_IOS_NO_INSTALL
setup
export FAKE_UNAME_M=x86_64 FAKE_TARGETS="aarch64-apple-ios aarch64-apple-ios-sim x86_64-apple-ios aarch64-linux-android x86_64-linux-android"
if expect_exit run_intel_mac_builds_x86_64 0 ios --only toolchain --only xcframework; then
    has_call 'target x86_64-apple-ios -- ' && has_call 'xcrun lipo -create' &&
        has_call 'swiftc .*-target x86_64-apple-ios18.0-simulator' && ok run_intel_mac_builds_x86_64 ||
        bad run_intel_mac_builds_x86_64 "no x86_64 build"
fi
unset FAKE_UNAME_M FAKE_TARGETS
setup
grep -v '_rq_stream_close$' "$work/nm-good.txt" >"$work/nm-bad.txt"
export FAKE_NM=$work/nm-bad.txt
expect_exit run_symbol_check_fails_xcframework 1 ios --only xcframework &&
    { grep -q 'symbol check failed for ios-arm64' "$(report_dir)/summary.txt" && ok run_symbol_check_fails_xcframework ||
        bad run_symbol_check_fails_xcframework "$(cat "$(report_dir)/summary.txt")"; }
unset FAKE_NM
setup
export FAKE_HOST_MISSING=dump_shows_the_fields
expect_exit run_host_needs_text_form_cases 1 ios --only macos-host &&
    { grep -q 'the Swift case dump_shows_the_fields did not pass on macOS' "$(report_dir)/summary.txt" &&
        ok run_host_needs_text_form_cases || bad run_host_needs_text_form_cases "$(cat "$(report_dir)/summary.txt")"; }
unset FAKE_HOST_MISSING
setup
rm -rf "$st/sdk/ndk"
expect_exit run_android_without_r30_fails 1 ios --only android-r30 &&
    { grep -q 'sdkmanager "ndk;30.0.16138531"' "$(report_dir)/summary.txt" && ! has_call '^android' &&
        ok run_android_without_r30_fails || bad run_android_without_r30_fails "$(cat "$(report_dir)/summary.txt")"; }
setup
rm -rf "$st/vol"
expect_exit run_bench_needs_lab_volume 1 ios --only ios-bench &&
    { grep -qF "the volume of LAB_HOME is not mounted (LAB_HOME=$st/vol/lab from the environment). Mount it, or run 'export LAB_HOME=/Volumes/<disk>/<dir>' in the same shell, then run again" "$(report_dir)/summary.txt" &&
        ! has_call '^bench' &&
        ok run_bench_needs_lab_volume || bad run_bench_needs_lab_volume "$(cat "$(report_dir)/summary.txt")"; }
default_lab=$(sh -c '. "$1" >/dev/null 2>&1; echo "$LAB_HOME"' sh "$repo/tools/platform-spikes/lab-env.sh" </dev/null)
if [ ! -d "$(dirname "$default_lab")" ]; then
    setup
    export NO_LAB_HOME=1
    expect_exit run_bench_names_the_default_lab_home 1 ios --only ios-bench &&
        { grep -qF "(LAB_HOME=$default_lab, the default of tools/platform-spikes/lab-env.sh: LAB_HOME is not set in this shell)" "$(report_dir)/summary.txt" &&
            ok run_bench_names_the_default_lab_home || bad run_bench_names_the_default_lab_home "$(cat "$(report_dir)/summary.txt")"; }
    unset NO_LAB_HOME
fi

# --- run.sh: symbols, XCFramework paths and the simulator device type (Mac run 4) ---------
setup
export FAKE_NM_FAIL="Unknown attribute kind (105) (Producer: 'LLVM23' Reader: 'LLVM 21')"
if expect_exit run_nm_failure_is_in_the_log 1 ios --only xcframework; then
    log=$(report_dir)/xcframework.log
    grep -q '^xcrun nm -gU --no-llvm-bc .*/ios-arm64/librivqen_ffi.a: exit 1$' "$log" &&
        grep -qF "    error: librivqen_ffi.a(x.rcgu.o): $FAKE_NM_FAIL" "$log" &&
        grep -qF "nm failed for ios-arm64 (exit 1): error: librivqen_ffi.a(x.rcgu.o): Unknown attribute kind" "$(report_dir)/summary.txt" &&
        ok run_nm_failure_is_in_the_log || bad run_nm_failure_is_in_the_log "$(cat "$log" | tail -n 5)"
fi
unset FAKE_NM_FAIL
setup
expect_exit run_nm_skips_llvm_bitcode 0 ios --only xcframework &&
    { [ "$(grep -c '^xcrun nm -gU --no-llvm-bc ' "$st/calls")" = 2 ] &&
        ok run_nm_skips_llvm_bitcode || bad run_nm_skips_llvm_bitcode "$(grep 'xcrun nm' "$st/calls")"; }
# budget_file <ios-arm64 budget or -> <ios-arm64-simulator budget or ->
# [<schema>]: $st/budget.json (- leaves out the entry).
budget_file() {
    python3 - "$st/budget.json" "$1" "$2" "${3:-rivqen-ffi-size-budget/1}" "${4:-ios-arm64-simulator}" <<'PY2'
import json, sys
b = {}
for name, v in (("ios-arm64", sys.argv[2]), (sys.argv[5], sys.argv[3])):
    if v != "-":
        b[name] = {"budget": int(v), "base": 1, "date": "2026-12-23", "source": "test"}
json.dump({"schema": sys.argv[4], "ios": {"builds": b}}, open(sys.argv[1], "w"))
PY2
}
setup
export FAKE_XCF_SIM_ID=ios-arm64_x86_64-simulator
budget_file 9000 9000 rivqen-ffi-size-budget/1 ios-arm64_x86_64-simulator
export RQ_SIZE_BUDGET=$st/budget.json
if expect_exit run_slices_come_from_info_plist 0 ios --only xcframework --only ios-smoke; then
    has_call "^xcrun nm -gU --no-llvm-bc $st/build/RivqenFFI.xcframework/ios-arm64_x86_64-simulator/librivqen_ffi.a\$" &&
        grep '^xcrun --sdk iphonesimulator swiftc .*-o .*/ios-smoke/RivqenSmoke.app/RivqenSmoke' "$st/calls" |
            grep -q "RivqenFFI.xcframework/ios-arm64_x86_64-simulator/librivqen_ffi.a" &&
        grep -q '"slice": "ios-arm64_x86_64-simulator", "target": "arm64-apple-ios18.0-simulator"' "$(report_dir)/report.json" &&
        ok run_slices_come_from_info_plist || bad run_slices_come_from_info_plist "paths"
fi
unset FAKE_XCF_SIM_ID RQ_SIZE_BUDGET

# --- run.sh: the size budget (H-190) ----------------------------------------------------
# The fake swiftc gives 5000 bytes with the library and 1000 without: the
# linked_delta of each slice is 4000.
budget_line() { # budget_line <case> <want status> <reason or ""> <budget_file args...>
    name=$1 want_status=$2 want_reason=$3
    shift 3
    setup
    budget_file "$@"
    want_exit=0
    [ "$want_status" = pass ] || want_exit=1
    RQ_SIZE_BUDGET=$st/budget.json
    export RQ_SIZE_BUDGET
    expect_exit "$name" "$want_exit" ios --only xcframework &&
        { [ "$(step_status xcframework)" = "$want_status" ] &&
            json_ok "$(report_dir)/data/xcframework.json" &&
            { [ -z "$want_reason" ] || { grep -qxF "xcframework  fail     $want_reason" "$(report_dir)/summary.txt" &&
                grep -qxF "ffi-ios: $want_reason" "$st/out.txt"; }; } &&
            ok "$name" || bad "$name" "$(cat "$(report_dir)/summary.txt")"; }
    unset RQ_SIZE_BUDGET
}
budget_line run_budget_under_passes pass "" 4001 4001
grep -q '^ios-arm64-simulator: linked_delta 4000 bytes is within the budget$' "$(report_dir)/xcframework.log" &&
    ok run_budget_under_is_in_the_log || bad run_budget_under_is_in_the_log "log"
budget_line run_budget_equal_passes pass "" 4000 4000
budget_line run_budget_above_fails fail \
    "ios-arm64 4000 bytes is above the budget 3999 bytes (tools/ffi-mobile/size-budget.json, H-190)" 3999 4000
budget_line run_budget_missing_entry_fails fail \
    "ios-arm64-simulator has no budget entry (ios.builds.ios-arm64-simulator.budget in tools/ffi-mobile/size-budget.json, H-190)" 4000 -
budget_line run_budget_wrong_schema_fails fail \
    "ios-arm64 has no budget: $st/budget.json is not a rivqen-ffi-size-budget/1 file (tools/ffi-mobile/size-budget.json, H-190)" 4000 4000 other/1
setup
RQ_SIZE_BUDGET=$st/no-such.json
export RQ_SIZE_BUDGET
expect_exit run_budget_missing_file_fails 1 ios --only xcframework &&
    { grep -qF "ios-arm64 has no budget: the file $st/no-such.json is missing" "$(report_dir)/summary.txt" &&
        ok run_budget_missing_file_fails || bad run_budget_missing_file_fails "$(cat "$(report_dir)/summary.txt")"; }
unset RQ_SIZE_BUDGET
setup
export FAKE_RUNTIMES="27.1" FAKE_DEVICE_TYPES="iPhone-15 iPad-Air-13 iPhone-Duo iPad-Pro-M9"
if expect_exit run_device_type_is_the_newest_iphone_of_the_runtime 0 ios --only xcframework --only ios-smoke --only ios-bench; then
    want=com.apple.CoreSimulator.SimDeviceType.iPhone-Duo
    [ "$(cat "$st/sim-device-type")" = "$want" ] && [ "$(cat "$st/bench-device-type")" = "$want" ] &&
        grep -qF "ffi-ios: simulator device type $want (the newest iPhone of the iOS 27.1 runtime" "$st/out.txt" &&
        has_call 'sim LAB_SIM_TAG=ffi3 create 27.1' &&
        ok run_device_type_is_the_newest_iphone_of_the_runtime || bad run_device_type_is_the_newest_iphone_of_the_runtime "$(cat "$st/sim-device-type" "$st/bench-device-type")"
fi
# Review (code review, sprint close): data/ios-smoke.json has the type that the
# simulator was made with, not the default of lab-env.sh (iPhone-16-Pro).
smoke_field() { # smoke_field <python expression on d>: from data/ios-smoke.json
    python3 -I -c 'import json, sys; d = json.load(open(sys.argv[1])); print(eval(sys.argv[2]))' \
        "$(report_dir)/data/ios-smoke.json" "$1" 2>>"$st/err.txt"
}
[ "$(smoke_field 'd["device"]["type"], d["xcframework_from_earlier_run"]')" = "('iPhone-Duo', False)" ] &&
    ok run_smoke_report_has_the_type_of_the_simulator ||
    bad run_smoke_report_has_the_type_of_the_simulator "$(smoke_field 'd["device"]')"
setup
export RQ_IOS_SIM_DEVICE_TYPE=com.apple.CoreSimulator.SimDeviceType.iPhone-15
expect_exit run_device_type_from_the_environment 0 ios --only ios-bench &&
    { [ "$(cat "$st/bench-device-type")" = "$RQ_IOS_SIM_DEVICE_TYPE" ] && ! has_call 'simctl list runtimes --json' &&
        ok run_device_type_from_the_environment || bad run_device_type_from_the_environment "$(cat "$st/bench-device-type")"; }
unset RQ_IOS_SIM_DEVICE_TYPE
setup
export FAKE_DEVICE_TYPES="iPad-Air-13"
expect_exit run_runtime_without_iphone_fails 1 ios --only xcframework --only ios-smoke --only ios-bench &&
    { grep -q '^ios-smoke .*fail .*the iOS 27.1 runtime supports no iPhone device type: set RQ_IOS_SIM_DEVICE_TYPE$' "$(report_dir)/summary.txt" &&
        ! has_call 'sim LAB_SIM_TAG=ffi3 create' && ! has_call '^bench' &&
        ok run_runtime_without_iphone_fails || bad run_runtime_without_iphone_fails "$(cat "$(report_dir)/summary.txt")"; }
unset FAKE_RUNTIMES FAKE_DEVICE_TYPES

# --- review (code review, sprint close): no XCFramework of an earlier run -----------
# next_run: a new report directory and call log for a second run in the same
# build directory.
next_run() {
    rm -rf "$st/out"
    mkdir -p "$st/out"
    : >"$st/calls"
}
setup
if expect_exit run_xcframework_for_the_stale_cases 0 ios --only xcframework; then
    next_run
    FAKE_NM_FAIL="bad" expect_exit run_failed_xcframework_stops_smoke 1 ios --only xcframework --only ios-smoke &&
        { grep -qx 'ios-smoke    fail     the step xcframework failed in this run: ios-smoke does not use an XCFramework of an earlier run' \
            "$(report_dir)/summary.txt" &&
            ! has_call 'sim LAB_SIM_TAG=ffi3 create' &&
            ok run_failed_xcframework_stops_smoke || bad run_failed_xcframework_stops_smoke "$(cat "$(report_dir)/summary.txt")"; }
fi
setup
if expect_exit run_xcframework_before_only_smoke 0 ios --only xcframework; then
    next_run
    if expect_exit run_only_smoke_warns_about_an_earlier_xcframework 0 ios --only ios-smoke; then
        grep -qF "ffi-ios: warning: the step xcframework did not run: the XCFramework and the bindings in $st/build come from an earlier run" "$st/out.txt" &&
            [ "$(smoke_field 'd["xcframework_from_earlier_run"]')" = True ] &&
            ok run_only_smoke_warns_about_an_earlier_xcframework ||
            bad run_only_smoke_warns_about_an_earlier_xcframework "warning or report field"
    fi
fi
setup
mkdir -p "$st/build/RivqenFFI.xcframework" "$st/build/bindings/swift"
: >"$st/build/RivqenFFI.xcframework/Info.plist"
: >"$st/build/bindings/swift/rivqen_ffi.swift"
# An early failure (a missing Rust target, no install) still removes them.
export FAKE_TARGETS="aarch64-apple-ios" RQ_IOS_NO_INSTALL=1
expect_exit run_xcframework_removes_old_output_first 1 ios --only xcframework &&
    { grep -q '^xcframework  fail .*missing Rust targets' "$(report_dir)/summary.txt" &&
        [ ! -e "$st/build/RivqenFFI.xcframework" ] && [ ! -e "$st/build/bindings" ] &&
        ok run_xcframework_removes_old_output_first || bad run_xcframework_removes_old_output_first "$(cat "$(report_dir)/summary.txt")"; }
unset FAKE_TARGETS RQ_IOS_NO_INSTALL

# --- run.sh: the simulator version -----------------------------------------------------
setup
export FAKE_RUNTIMES="27.1"
if expect_exit run_only_runtime_is_chosen 0 ios; then
    r=$(report_dir)
    grep -q '^ffi-ios: iOS simulator 27.1: the newest available runtime' "$st/out.txt" &&
        has_call 'sim LAB_SIM_TAG=ffi3 create 27.1' && has_call 'bench LAB_SIM_TAG=ffi warmup=200 docs=1000 ios-sim 27.1' &&
        grep -q '"device": {"name": "rivqen-p2-ffi3-27.1"' "$r/report.json" &&
        grep -q '"simulator": {"name": "rivqen-p2-ffi3-27.1", "os": "27.1"}' "$r/report.json" &&
        ok run_only_runtime_is_chosen || bad run_only_runtime_is_chosen "version, name or bench"
fi
setup
export FAKE_RUNTIMES="27.1 26.5 9.10 28.0!"
expect_exit run_newest_available_runtime_is_chosen 0 ios --only ios-bench &&
    { grep -q '^ffi-ios: iOS simulator 27.1: ' "$st/out.txt" && has_call 'ios-sim 27.1$' &&
        ok run_newest_available_runtime_is_chosen || bad run_newest_available_runtime_is_chosen "$(cat "$st/out.txt")"; }
setup
export FAKE_RUNTIMES="27.1 27.10 27.9"
expect_exit run_runtime_versions_compare_as_numbers 0 ios --only ios-bench &&
    { has_call 'ios-sim 27.10$' && ok run_runtime_versions_compare_as_numbers || bad run_runtime_versions_compare_as_numbers "not 27.10"; }
setup
export FAKE_RUNTIMES="28.0!"
if expect_exit run_no_runtime_fails_clearly 1 ios; then
    msg="no available iOS simulator runtime in 'xcrun simctl list runtimes'"
    grep -q "^ffi-ios: $msg" "$st/err.txt" &&
        grep -q "^toolchain .*fail .*$msg" "$(report_dir)/summary.txt" &&
        grep -q "^ios-smoke .*fail .*$msg" "$(report_dir)/summary.txt" &&
        grep -q "^ios-bench .*fail .*$msg" "$(report_dir)/summary.txt" &&
        [ "$(step_status xcframework)" = pass ] && [ "$(step_status android-r30)" = pass ] &&
        ! has_call '^sim LAB_SIM_TAG=ffi3 create' && ! has_call '^bench' &&
        ok run_no_runtime_fails_clearly || bad run_no_runtime_fails_clearly "$(cat "$(report_dir)/summary.txt")"
fi
setup
export FAKE_RUNTIMES="27.1"
expect_exit run_explicit_version_not_installed_fails 1 ios --only toolchain --sim-os 27.0 &&
    { grep -q '^toolchain .*fail .*no iOS 27.0 simulator runtime' "$(report_dir)/summary.txt" &&
        ! grep -q 'newest available' "$st/out.txt" &&
        ok run_explicit_version_not_installed_fails || bad run_explicit_version_not_installed_fails "message"; }
setup
export RQ_IOS_SIM_OS=27.0
expect_exit run_env_version_not_installed_fails 1 ios --only toolchain &&
    { grep -q '^toolchain .*fail .*no iOS 27.0 simulator runtime' "$(report_dir)/summary.txt" &&
        ok run_env_version_not_installed_fails || bad run_env_version_not_installed_fails "message"; }
unset RQ_IOS_SIM_OS
unset FAKE_RUNTIMES

# --- run.sh: missing tools --------------------------------------------------------------
# A PATH with the system commands but without java, kotlinc, swiftc and the
# Rust tools; cargo is in $HOME/.cargo/bin (rustup installs it there).
sysbin=$work/sysbin
mkdir -p "$sysbin"
for f in /usr/local/bin/* /usr/bin/* /bin/*; do
    n=$(basename "$f")
    case "$n" in java | javac | kotlin | kotlinc | swift | swiftc | cargo | rustup | rustc | node | git) continue ;; esac
    [ -e "$sysbin/$n" ] || ln -s "$f" "$sysbin/$n"
done
minbin=$work/minbin
mkdir -p "$minbin"
for f in "$bin"/*; do
    case "$(basename "$f")" in java | kotlinc | swiftc | cargo | rustup | rustc) ;; *) ln -s "$f" "$minbin/" ;; esac
done
nokotlin=$work/nokotlin
mkdir -p "$nokotlin"
for f in "$bin"/*; do
    [ "$(basename "$f")" = kotlinc ] || ln -s "$f" "$nokotlin/"
done
ios_min() { # ios_min [args]: run.sh without the tools (MINBIN, default all); HOME has .cargo/bin/cargo
    mkdir -p "$st/home/.cargo/bin"
    printf '#!/bin/sh\n' >"$st/home/.cargo/bin/cargo"
    chmod +x "$st/home/.cargo/bin/cargo"
    env PATH="${MINBIN:-$minbin}:$sysbin" HOME="$st/home" FAKE_STATE="$st" FAKE_NM="$work/nm-good.txt" \
        LAB_HOME="$st/vol/lab" ANDROID_HOME="$st/sdk" RQ_REPORT_ROOT="$st/out" RQ_IOS_BUILD_DIR="$st/build" \
        RQ_IOS_SIM="$bin/fake-sim" RQ_IOS_BENCH="$bin/fake-bench" RQ_IOS_HOST="$bin/fake-host" \
        RQ_IOS_BINDGEN="$bin/fake-bindgen" RQ_IOS_ANDROID_BUILD="$bin/fake-android-build" \
        sh "$repo/tools/ffi-ios/run.sh" "$@" >"$st/out.txt" 2>"$st/err.txt"
}
setup
if expect_exit run_missing_tools_one_line_each 1 ios_min; then
    tl=$(report_dir)/toolchain.log
    grep -qxF "ffi-ios: missing tool: cargo (it is in $st/home/.cargo/bin, which is not on PATH: run . \"\$HOME/.cargo/env\" in this shell, then run again)" "$st/out.txt" &&
        grep -qxF 'ffi-ios: missing tool: rustup (install Rust with rustup)' "$st/out.txt" &&
        grep -qxF 'ffi-ios: missing tool: kotlinc (install Kotlin 2.4)' "$st/out.txt" &&
        grep -qxF 'ffi-ios: missing tool: java (install a JDK 21)' "$st/out.txt" &&
        grep -qxF 'ffi-ios: missing tool: swiftc (install Xcode, or the Xcode command line tools)' "$st/out.txt" &&
        [ "$(grep -c '^ffi-ios: missing tool: cargo' "$tl")" = 1 ] && ! grep -q 'command not found' "$st/out.txt" "$st/err.txt" "$(report_dir)"/*.log &&
        grep -q '^toolchain .*fail .*missing tools: rustup, cargo, rustc, java, kotlinc, swiftc (one line each in toolchain.log)$' "$(report_dir)/summary.txt" &&
        grep -q '^macos-host .*fail .*missing tools: cargo, java, kotlinc, swiftc' "$(report_dir)/summary.txt" &&
        grep -qF 'missing tool: cargo (it is in' "$(report_dir)/summary.txt" &&
        grep -q '^xcframework .*fail .*missing tools: rustup, cargo, rustc' "$(report_dir)/summary.txt" &&
        ! has_call '^host' && ! has_call '^cargo' && ! has_call '^rustup' && has_call '^xcode-select' &&
        ok run_missing_tools_one_line_each || bad run_missing_tools_one_line_each "$(cat "$st/out.txt")"
fi
# Mac run 3: only kotlinc is missing and the cargo cache is empty. Each step
# prepares what it needs: xcframework checks the targets and fetches the
# crates itself, then builds offline; only macos-host and toolchain fail.
setup
export MINBIN=$nokotlin FAKE_TARGETS="aarch64-apple-ios aarch64-linux-android x86_64-linux-android"
if expect_exit run_missing_kotlinc_stops_only_its_steps 1 ios_min; then
    got=""
    for s in toolchain xcframework macos-host ios-smoke ios-bench android-r30; do got="$got $s:$(step_status "$s")"; done
    [ "${got# }" = "toolchain:fail xcframework:pass macos-host:fail ios-smoke:pass ios-bench:pass android-r30:pass" ] &&
        grep -q '^toolchain .*fail .*missing tool: kotlinc (install Kotlin 2.4)$' "$(report_dir)/summary.txt" &&
        [ "$(grep -c '^cargo fetch --locked' "$st/calls")" = 1 ] && has_call 'rustup target add aarch64-apple-ios-sim' &&
        ! grep -q 'no matching package' "$(report_dir)/xcframework.log" &&
        ok run_missing_kotlinc_stops_only_its_steps || bad run_missing_kotlinc_stops_only_its_steps "$got"
fi
setup
if expect_exit run_xcframework_alone_fetches_then_builds 0 ios_min --only xcframework; then
    t=$(grep -n '^rustup target list' "$st/calls" | head -n 1 | cut -d: -f1)
    a=$(grep -n '^rustup target add aarch64-apple-ios-sim' "$st/calls" | head -n 1 | cut -d: -f1)
    f=$(grep -n '^cargo fetch --locked' "$st/calls" | head -n 1 | cut -d: -f1)
    b=$(grep -n '^cargo rustc --locked --offline' "$st/calls" | head -n 1 | cut -d: -f1)
    [ -n "$t" ] && [ -n "$a" ] && [ -n "$f" ] && [ -n "$b" ] && [ "$t" -lt "$a" ] && [ "$a" -lt "$f" ] && [ "$f" -lt "$b" ] &&
        [ "$(grep -c '^cargo fetch' "$st/calls")" = 1 ] &&
        ok run_xcframework_alone_fetches_then_builds || bad run_xcframework_alone_fetches_then_builds "order: list $t add $a fetch $f build $b"
fi
unset MINBIN FAKE_TARGETS
setup
export FAKE_JAVA=17.0.2
expect_exit run_old_java_fails 1 ios --only toolchain &&
    { grep -qF 'missing tool: java 21 (found java 17.0.2: install a JDK 21)' "$st/out.txt" &&
        ok run_old_java_fails || bad run_old_java_fails "$(cat "$st/out.txt")"; }
setup
export FAKE_JAVA=1.8.0_402
expect_exit run_java_8_fails 1 ios --only toolchain &&
    { grep -qF 'found java 1.8.0_402' "$st/out.txt" && ok run_java_8_fails || bad run_java_8_fails "$(cat "$st/out.txt")"; }
setup
export FAKE_JAVA=25
expect_exit run_newer_java_passes 0 ios --only toolchain && ok run_newer_java_passes
unset FAKE_JAVA
setup
export RQ_IOS_HOST_ONLY=swift FAKE_JAVA=11
expect_exit run_swift_only_host_needs_no_java 0 ios --only toolchain && ok run_swift_only_host_needs_no_java
unset RQ_IOS_HOST_ONLY FAKE_JAVA

# --- mac.sh ------------------------------------------------------------------------
summary_file() {
    ls "$st"/out/ffi-mobile-summary-*.txt 2>/dev/null | head -n 1
}
setup
if expect_exit mac_no_device_skips_android 0 mac; then
    f=$(summary_file)
    grep -q '^android-device  skipped  no Android device: connect a phone on USB, or start the lab emulator' "$f" &&
        grep -q '^ios/toolchain   pass' "$f" && grep -q "^ios-report      -        $st/out/ffi-ios-report-fake\$" "$f" &&
        grep -q '^result pass$' "$f" && ! has_call '^device' && ok mac_no_device_skips_android ||
        bad mac_no_device_skips_android "$(tr '\n' ';' <"$f")"
fi
setup
export FAKE_ADB_DEVICES=emulator-5554
expect_exit mac_never_uses_emulator_5554 0 mac && { ! has_call '^device' && grep -q '^android-device  skipped' "$(summary_file)" &&
    ok mac_never_uses_emulator_5554 || bad mac_never_uses_emulator_5554 "device.sh ran"; }
setup
export FAKE_ADB_DEVICES="emulator-5554 R58N123" RQ_BENCH_QUICK=1
if expect_exit mac_device_runs_both 0 mac; then
    f=$(summary_file)
    grep -q "^android-device  pass     $st/out/ffi-android-report-fake\$" "$f" && has_call "^device RQ_ADB=adb RQ_BENCH_QUICK=1 RQ_ANDROID_SERIAL=R58N123\$" &&
        has_call '^ios RQ_BENCH_QUICK=1 ' && ok mac_device_runs_both || bad mac_device_runs_both "$(tr '\n' ';' <"$f")"
fi
unset RQ_BENCH_QUICK
setup
export FAKE_DEVICE=FAIL
expect_exit mac_device_failure_fails 1 mac && { grep -q '^android-device  fail' "$(summary_file)" && grep -q '^result fail$' "$(summary_file)" &&
    has_call '^ios ' && ok mac_device_failure_fails || bad mac_device_failure_fails "summary"; }
unset FAKE_DEVICE FAKE_ADB_DEVICES
setup
export FAKE_ADB_DEVICES="emulator-5554 emulator-5600"
expect_exit mac_emulator_5554_beside_5600_passes_the_serial 0 mac &&
    { has_call '^device RQ_ADB=adb RQ_BENCH_QUICK= RQ_ANDROID_SERIAL=emulator-5600$' &&
        grep -q '^android-device  pass' "$(summary_file)" && ok mac_emulator_5554_beside_5600_passes_the_serial ||
        bad mac_emulator_5554_beside_5600_passes_the_serial "$(grep '^device' "$st/calls")"; }
setup
export FAKE_ADB_DEVICES="emulator-5554 emulator-5600 R58N123"
expect_exit mac_two_devices_skip_with_serial_hint 0 mac &&
    { ! has_call '^device' &&
        grep -q '^android-device  skipped  several Android devices (emulator-5600 R58N123): set RQ_ANDROID_SERIAL' "$(summary_file)" &&
        ok mac_two_devices_skip_with_serial_hint || bad mac_two_devices_skip_with_serial_hint "$(grep android "$(summary_file)")"; }
setup
export RQ_ANDROID_SERIAL=R58N123
expect_exit mac_serial_from_environment_wins 0 mac &&
    { has_call 'RQ_ANDROID_SERIAL=R58N123$' && ok mac_serial_from_environment_wins || bad mac_serial_from_environment_wins "$(grep '^device' "$st/calls")"; }
unset RQ_ANDROID_SERIAL FAKE_ADB_DEVICES
setup
export FAKE_IOS=fail
expect_exit mac_ios_failure_fails 1 mac && { grep -q '^ios/ios-smoke   fail' "$(summary_file)" && ok mac_ios_failure_fails ||
    bad mac_ios_failure_fails "summary"; }
unset FAKE_IOS
setup
expect_exit mac_argument_is_usage_error 2 mac --all && ok mac_argument_is_usage_error

# --- no git (H-187): out/commit.txt and the directory rule ---------------------------
# A copy of the scripts in a small tree: its out/commit.txt and its directories
# are not those of this checkout. The fake git of $bin is first on PATH.
tree=$work/tree
mkdir -p "$tree/tools/ffi-ios" "$tree/tools/ffi-android/lib" "$tree/tools/platform-spikes" "$tree/tools/ffi-mobile/lib"
cp "$repo/tools/ffi-mobile/lib/budget.sh" "$tree/tools/ffi-mobile/lib/"
cp "$repo/tools/ffi-ios/run.sh" "$tree/tools/ffi-ios/"
cp "$repo/tools/ffi-mobile/mac.sh" "$tree/tools/ffi-mobile/"
cp "$repo/tools/ffi-android/lib/repo.sh" "$tree/tools/ffi-android/lib/"
cp "$repo/tools/platform-spikes/lab-env.sh" "$tree/tools/platform-spikes/"
tree_run() { # tree_run [NAME=value]... <script> [args]: LAB_HOME is not mounted
    env PATH="$bin:$PATH" FAKE_STATE="$st" FAKE_NM="$work/nm-good.txt" LAB_HOME="$st/none/lab" \
        ANDROID_HOME="$st/sdk" RQ_IOS_SIM="$bin/fake-sim" RQ_IOS_BENCH="$bin/fake-bench" \
        RQ_IOS_HOST="$bin/fake-host" RQ_IOS_BINDGEN="$bin/fake-bindgen" \
        RQ_IOS_ANDROID_BUILD="$bin/fake-android-build" \
        RQ_MOBILE_DEVICE="$bin/fake-device" RQ_MOBILE_IOS="$bin/fake-ios" "$@" >"$st/out.txt" 2>"$st/err.txt"
}
tree_summary() {
    ls "$tree"/out/ffi-mobile-summary-*.txt 2>/dev/null | head -n 1
}
# mac.sh: the commit id of the summary line.
for c in present missing malformed; do
    setup
    rm -rf "$tree/out"
    case "$c" in
        present) mkdir -p "$tree/out" && echo 0123abc >"$tree/out/commit.txt" ;;
        malformed) mkdir -p "$tree/out" && echo 'HEAD' >"$tree/out/commit.txt" ;;
    esac
    if expect_exit "mac_commit_file_$c" 0 tree_run sh "$tree/tools/ffi-mobile/mac.sh"; then
        line=$(head -n 1 "$(tree_summary)")
        if [ "$c" = present ]; then
            case "$line" in *", commit 0123abc") ! grep -q 'commit: unknown' "$st/err.txt" ;; *) false ;; esac
        else
            case "$line" in *", commit unknown") grep -q '^ffi-mobile: warning: .*commit\.txt .*; commit: unknown$' "$st/err.txt" ;; *) false ;; esac
        fi && ok "mac_commit_file_$c" || bad "mac_commit_file_$c" "$line"
    fi
done
# run.sh with its default directories in the tree: both are below out/.
setup
rm -rf "$tree/out"
expect_exit run_default_dirs_below_out_allowed 0 tree_run sh "$tree/tools/ffi-ios/run.sh" --only toolchain &&
    { [ -d "$tree/out/ffi-ios-build" ] && [ -n "$(ls -d "$tree"/out/ffi-ios-report-* 2>/dev/null)" ] &&
        ok run_default_dirs_below_out_allowed || bad run_default_dirs_below_out_allowed "no build or report directory below out/"; }
# The directory rule: in the repository only below out/.
setup
rm -rf "$tree/out" "$tree/target"
expect_exit run_build_dir_in_repo_outside_out_stops 2 \
    tree_run RQ_IOS_BUILD_DIR="$tree/target/ios" sh "$tree/tools/ffi-ios/run.sh" --only toolchain &&
    { grep -q "^ffi-ios: the build directory $tree/target/ios is in the repository but not below $tree/out: " "$st/err.txt" &&
        [ -z "$(ls -d "$tree"/out/ffi-ios-report-* 2>/dev/null)" ] &&
        ! has_call '^xcode' && ok run_build_dir_in_repo_outside_out_stops || bad run_build_dir_in_repo_outside_out_stops "message or a step ran"; }
setup
expect_exit run_report_dir_in_repo_outside_out_stops 2 \
    tree_run RQ_REPORT_ROOT="$tree/docs" sh "$tree/tools/ffi-ios/run.sh" --only toolchain &&
    { grep -q "^ffi-ios: the report directory $tree/docs/ffi-ios-report-.* is in the repository but not below $tree/out: " "$st/err.txt" &&
        [ -z "$(ls -d "$tree"/docs/ffi-ios-report-* 2>/dev/null)" ] && ! has_call '^xcode' &&
        ok run_report_dir_in_repo_outside_out_stops || bad run_report_dir_in_repo_outside_out_stops "message, directory left or a step ran"; }
setup
expect_exit run_build_dir_outside_repo_allowed 0 \
    tree_run RQ_IOS_BUILD_DIR="$st/build" RQ_REPORT_ROOT="$st/out" sh "$tree/tools/ffi-ios/run.sh" --only toolchain &&
    ok run_build_dir_outside_repo_allowed
setup
expect_exit mac_report_dir_in_repo_outside_out_stops 2 \
    tree_run RQ_REPORT_ROOT="$tree/docs" sh "$tree/tools/ffi-mobile/mac.sh" &&
    { grep -q "^ffi-mobile: the report directory $tree/docs is in the repository but not below $tree/out: " "$st/err.txt" &&
        ! has_call '^device' && ! has_call '^ios' && ! has_call '^adb' &&
        ok mac_report_dir_in_repo_outside_out_stops || bad mac_report_dir_in_repo_outside_out_stops "message or a step ran"; }
setup
export RQ_IOS_SIM_OS=26.5 LAB_HOME=/Volumes/Lab/rivqen-lab
expect_exit mac_passes_sim_os_and_lab_home 0 mac &&
    { has_call '^ios .* RQ_IOS_SIM_OS=26.5 LAB_HOME=/Volumes/Lab/rivqen-lab$' &&
        ok mac_passes_sim_os_and_lab_home || bad mac_passes_sim_os_and_lab_home "$(grep '^ios' "$st/calls")"; }
unset RQ_IOS_SIM_OS LAB_HOME
setup
expect_exit mac_skip_line_names_the_lab_emulator 0 mac &&
    { grep -q 'LAB_PORT=5600 sh tools/platform-spikes/lab/emulator.sh start 37' "$(summary_file)" &&
        ok mac_skip_line_names_the_lab_emulator || bad mac_skip_line_names_the_lab_emulator "$(grep android "$(summary_file)")"; }

# --- a repository path with a space (review I-3) ---------------------------------
# A copy of the scripts below "with space", with the fakes at the default paths
# of the other scripts: no RQ_IOS_* or RQ_MOBILE_* seam is set, so run.sh and
# mac.sh call sh "<repository>/<path>".
sp="$work/with space/tree"
rm -rf "$work/with space"
mkdir -p "$sp/tools/ffi-android/lib" "$sp/tools/platform-spikes/lab" "$sp/tools/platform-spikes/ffi-bench" \
    "$sp/tools/ffi-host" "$sp/tools/ffi-mobile/lib"
cp -R "$repo/tools/ffi-ios" "$sp/tools/"
cp "$repo/tools/ffi-mobile/mac.sh" "$repo/tools/ffi-mobile/size-budget.json" "$sp/tools/ffi-mobile/"
cp "$repo/tools/ffi-mobile/lib/budget.sh" "$sp/tools/ffi-mobile/lib/"
cp "$repo/tools/ffi-android/lib/repo.sh" "$sp/tools/ffi-android/lib/"
cp "$repo/tools/platform-spikes/lab-env.sh" "$sp/tools/platform-spikes/"
cp "$bin/fake-sim" "$sp/tools/platform-spikes/lab/sim.sh"
cp "$bin/fake-bench" "$sp/tools/platform-spikes/ffi-bench/run.sh"
cp "$bin/fake-host" "$sp/tools/ffi-host/run.sh"
cp "$bin/fake-android-build" "$sp/tools/ffi-android/build.sh"
cp "$bin/fake-device" "$sp/tools/ffi-android/device.sh"
space_run() { # space_run <script in the tree> [args]
    s_script=$1
    shift
    env -u RQ_IOS_SIM -u RQ_IOS_BENCH -u RQ_IOS_HOST -u RQ_IOS_ANDROID_BUILD -u RQ_MOBILE_DEVICE -u RQ_MOBILE_IOS \
        PATH="$bin:$PATH" FAKE_STATE="$st" FAKE_NM="$work/nm-good.txt" LAB_HOME="$st/vol/lab" \
        ANDROID_HOME="$st/sdk" RQ_REPORT_ROOT="$st/out" RQ_IOS_BUILD_DIR="$st/build" \
        RQ_IOS_BINDGEN="$bin/fake-bindgen" sh "$sp/$s_script" "$@" >"$st/out.txt" 2>"$st/err.txt"
}
setup
if expect_exit run_repository_path_with_a_space 0 space_run tools/ffi-ios/run.sh --only macos-host --only ios-bench --only android-r30; then
    has_call '^host FFI_HOST_ONLY=' && has_call '^bench LAB_SIM_TAG=ffi ' && has_call '^android ANDROID_NDK_HOME=' &&
        [ "$(step_status macos-host) $(step_status ios-bench) $(step_status android-r30)" = "pass pass pass" ] &&
        ok run_repository_path_with_a_space || bad run_repository_path_with_a_space "$(cat "$st/calls")"
fi
setup
# mac.sh: the fake device.sh and a fake run.sh at the default paths.
cp "$bin/fake-ios" "$sp/tools/ffi-ios/run.sh"
if FAKE_ADB_DEVICES=emulator-5600 expect_exit mac_repository_path_with_a_space 0 space_run tools/ffi-mobile/mac.sh; then
    has_call '^device RQ_ADB=adb ' && has_call '^ios ' && grep -q '^android-device  pass' "$(summary_file)" &&
        ok mac_repository_path_with_a_space || bad mac_repository_path_with_a_space "$(cat "$st/calls")"
fi

echo "ffi-ios tests: $passed passed, $failed failed"
[ "$failed" -eq 0 ]
