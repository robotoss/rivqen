#!/bin/sh
# SPDX-License-Identifier: Apache-2.0
# SPDX-FileCopyrightText: The Rivqen Authors
#
# Checks the global symbols of an iOS static library of rivqen-ffi (WP-09 S3
# T-07, DL-276). A static library also holds the global symbols of the Rust
# standard library and SQLite, so the check is not an exact list (the Android
# check is: tools/ffi-android/lib/check-exports.sh). It needs:
#   - every rq_ function that the C header declares, defined (type T),
#   - the UniFFI scaffolding ffi_rivqen_ffi_uniffi_contract_version (type T),
#   - no Java_ symbol (the iOS build has no feature jni).
#
# Usage: check-archive.sh <nm> <header>
#   <nm>  the output of `nm -gU <library.a>` (Mach-O names start with "_")
# Exit code: 0 when the list is correct, 1 otherwise (one line per defect on
# stderr), 2 for wrong arguments.
set -eu

usage() {
    echo "check-archive: $*" >&2
    exit 2
}

[ $# -eq 2 ] || usage "usage: check-archive.sh <nm> <header>"
syms=$1
header=$2
for f in "$syms" "$header"; do
    [ -f "$f" ] || usage "no file: $f"
done

work=$(mktemp -d "${TMPDIR:-/tmp}/rq-archive.XXXXXX")
trap 'rm -rf "$work"' EXIT

# The declaration form of tools/ffi-android/lib/check-exports.sh.
sed -n 's/^[A-Za-z_][A-Za-z0-9_ *]*[ *]\(rq_[A-Za-z0-9_]*\)(.*);[[:space:]]*$/\1/p' "$header" |
    sort -u >"$work/c"
[ -s "$work/c" ] || usage "no rq_ function declaration in $header"

awk '
    FILENAME == ARGV[1] { c[$1] = 1; nc_want++; next }
    function bad(msg) { print "check-archive: " msg > "/dev/stderr"; errors++ }
    # Member lines ("lib.a(x.o):") and empty lines have no type column.
    NF >= 2 {
        type = $(NF - 1)
        name = $NF
        sub(/^_/, "", name)
        if (name ~ /^Java_/) bad("Java_ symbol in an iOS build: " name)
        else if (name in c) {
            if (type != "T") bad("wrong type " type " (want T): " name)
            else if (!(name in seen)) { seen[name] = 1; nc++ }
        } else if (name ~ /^(uniffi_rivqen_ffi_|ffi_rivqen_ffi_)/) {
            if (type == "T" && !(name in seen)) { seen[name] = 1; nu++ }
        }
    }
    END {
        for (n in c) if (!(n in seen)) bad("missing C ABI function: " n)
        if (!("ffi_rivqen_ffi_uniffi_contract_version" in seen))
            bad("missing UniFFI scaffolding: ffi_rivqen_ffi_uniffi_contract_version")
        if (errors > 0) exit 1
        printf "archive ok: %d C ABI, %d UniFFI functions, no Java_ symbol\n", nc, nu
    }
' "$work/c" "$syms"
