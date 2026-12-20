#!/bin/sh
# SPDX-License-Identifier: Apache-2.0
# SPDX-FileCopyrightText: The Rivqen Authors
#
# The host run of the Swift smoke test (WP-09 S3 T-07; DL-248): compiles
# tools/ffi-ios/smoke/*.swift with the host Swift toolchain against the host
# build of rivqen-ffi (feature legacy, as the iOS app) and runs it, so a logic
# error shows before the simulator run. Linux or macOS.
#
# Usage: sh tools/ffi-ios/lib/host-smoke.sh
# Environment: RQ_IOS_HOST_BUILD_DIR (default <repository>/target/ffi-ios-host;
#   git ignores it).
# Exit code: 0 when every check passed, 1 otherwise.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../../.." && pwd)
build=${RQ_IOS_HOST_BUILD_DIR:-$repo/target/ffi-ios-host}

fail() {
    echo "ffi-ios host-smoke: $*" >&2
    exit 1
}
for tool in cargo swiftc; do
    command -v "$tool" >/dev/null 2>&1 || fail "missing tool: $tool"
done
if command -v sha256sum >/dev/null 2>&1; then
    sha256() { sha256sum "$1" | cut -d ' ' -f 1; }
else
    sha256() { shasum -a 256 "$1" | cut -d ' ' -f 1; }
fi
case "$(uname -s)" in
    Linux | Darwin) ;;
    *) fail "run on Linux or macOS" ;;
esac

# ffi-bindgen builds the host library in the target dir of this checkout (R-11).
unset CARGO_TARGET_DIR
(cd "$repo/tools/ffi-bindgen" && cargo build --locked -q) || fail "cannot build tools/ffi-bindgen"
out=$build/legacy
rm -rf "$out"
"$repo/tools/ffi-bindgen/target/debug/ffi-bindgen" --repo "$repo" --out "$out" --features legacy ||
    fail "ffi-bindgen failed"
cp "$out/swift/rivqen_ffiFFI.modulemap" "$out/swift/module.modulemap"

echo "ffi-ios host-smoke: compile the smoke sources"
swiftc -swift-version 6 -I "$out/swift" \
    -import-objc-header "$repo/crates/rivqen-ffi/include/rivqen_stream.h" \
    "$out/swift/rivqen_ffi.swift" "$repo/crates/rivqen-ffi/bindings/swift/RivqenStream.swift" \
    "$repo"/tools/ffi-ios/smoke/*.swift \
    -L "$out/lib" -lrivqen_ffi -Xlinker -rpath -Xlinker "$out/lib" \
    -o "$out/smoke" >"$out/swiftc.log" 2>&1 || { cat "$out/swiftc.log" >&2; fail "swiftc failed"; }

page=$repo/fixtures/legacy/pages/a.html
work=$out/work
status=0
"$out/smoke" --page "$page" --sha256 "$(sha256 "$page")" --work "$work" \
    --out "$out/smoke.jsonl" --status "$out/status.txt" >"$out/smoke.log" 2>&1 || status=1
cat "$out/smoke.log"
[ "$status" = 0 ] || fail "the smoke test failed (log $out/smoke.log)"
[ "$(cat "$out/status.txt")" = ok ] || fail "status file: $(cat "$out/status.txt")"
echo "ffi-ios host-smoke: every check passed on the host"
