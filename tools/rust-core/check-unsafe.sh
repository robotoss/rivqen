#!/bin/sh
# SPDX-License-Identifier: Apache-2.0
# SPDX-FileCopyrightText: The Rivqen Authors
#
# Acceptance of WP-05 (DL-147): every crate of the core workspace forbids
# unsafe code, except rivqen-ffi (R-CORE-10).
# rivqen-ffi has its own rule (WP-09, DL-242): its lib.rs denies unsafe code
# and the word `unsafe` is only in lib.rs (the attribute and the crate text) and
# in the files under src/abi/. A crate passes when its lib.rs
# (or main.rs) has `#![forbid(unsafe_code)]` and its Cargo.toml uses the
# workspace lints (`[lints]` with `workspace = true`, where unsafe_code is
# forbid).
#
# Usage: sh tools/rust-core/check-unsafe.sh   (from any directory)

set -u
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
status=0
count=0
for dir in "$ROOT"/crates/*/; do
  name=$(basename "$dir")
  [ "$name" = "rivqen-ffi" ] && continue
  count=$((count + 1))
  root_file="$dir/src/lib.rs"
  [ -f "$root_file" ] || root_file="$dir/src/main.rs"
  if ! grep -q '^#!\[forbid(unsafe_code)\]' "$root_file" 2>/dev/null; then
    echo "check-unsafe: $name: no #![forbid(unsafe_code)] in src/lib.rs or src/main.rs" >&2
    status=1
  fi
  if ! awk '/^\[lints\]/{l=1; next} /^\[/{l=0} l && /^workspace *= *true/{f=1} END{exit !f}' "$dir/Cargo.toml"; then
    echo "check-unsafe: $name: Cargo.toml does not use the workspace lints" >&2
    status=1
  fi
done
ffi="$ROOT/crates/rivqen-ffi"
if [ -d "$ffi" ]; then
  if ! grep -q '^#!\[deny(unsafe_code)\]' "$ffi/src/lib.rs" 2>/dev/null; then
    echo "check-unsafe: rivqen-ffi: no #![deny(unsafe_code)] in src/lib.rs" >&2
    status=1
  fi
  if found=$(grep -rlw 'unsafe' "$ffi/src" | grep -v -e '/src/lib\.rs$' -e '/src/abi/'); then
    echo "check-unsafe: rivqen-ffi: the word unsafe outside src/lib.rs and src/abi/:" >&2
    echo "$found" | sed 's/^/  /' >&2
    status=1
  fi
  # DL-259: exactly one allow, on `pub mod abi;` in lib.rs; no other unsafe in
  # lib.rs; no #[path], no include!, no build.rs (each could move unsafe code
  # past the word check above).
  allows=$(grep -rn 'allow(unsafe_code)' "$ffi/src" | grep -v '^[^:]*:[0-9]*: *//' | wc -l | tr -d ' ')
  if [ "$allows" != 1 ] || ! awk '/allow\(unsafe_code\)/{getline n; if (n ~ /^pub mod abi;$/) ok=1} END{exit !ok}' "$ffi/src/lib.rs"; then
    echo "check-unsafe: rivqen-ffi: allow(unsafe_code) must appear once, on pub mod abi; in src/lib.rs" >&2
    status=1
  fi
  if found=$(grep -nw 'unsafe' "$ffi/src/lib.rs" | grep -v -e '^[0-9]*: *//' -e 'allow(unsafe_code)' -e 'deny(unsafe_code)'); then
    echo "check-unsafe: rivqen-ffi: unsafe code in src/lib.rs:" >&2
    echo "$found" | sed 's/^/  /' >&2
    status=1
  fi
  if found=$(grep -rnE '#\[path|include!' "$ffi/src"); then
    echo "check-unsafe: rivqen-ffi: #[path] or include! in src/:" >&2
    echo "$found" | sed 's/^/  /' >&2
    status=1
  fi
  if [ -e "$ffi/build.rs" ]; then
    echo "check-unsafe: rivqen-ffi: a build.rs is not allowed" >&2
    status=1
  fi
fi
if [ "$count" -eq 0 ]; then
  echo "check-unsafe: no crates found under crates/" >&2
  exit 1
fi
[ "$status" -eq 0 ] && echo "check-unsafe: $count crates forbid unsafe code; rivqen-ffi follows DL-242"
exit $status
