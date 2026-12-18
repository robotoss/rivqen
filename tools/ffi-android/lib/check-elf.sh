#!/bin/sh
# SPDX-License-Identifier: Apache-2.0
# SPDX-FileCopyrightText: The Rivqen Authors
#
# Checks the program headers and the dynamic section of an Android build of
# rivqen-ffi (WP-09 S3 T-01): every LOAD segment is aligned to 16 KiB
# (2**14) or more, and NEEDED names only libc.so, libm.so, libdl.so or
# liblog.so.
#
# Usage: check-elf.sh <objdump>
#   <objdump>  the output of `llvm-objdump -p <library>`
# Exit code: 0 when the file passes, 1 otherwise (one line per defect on
# stderr), 2 for wrong arguments.
set -eu

[ $# -eq 1 ] || { echo "check-elf: usage: check-elf.sh <objdump>" >&2; exit 2; }
[ -f "$1" ] || { echo "check-elf: no file: $1" >&2; exit 2; }

awk '
    function bad(msg) { print "check-elf: " msg > "/dev/stderr"; errors++ }
    $1 == "LOAD" {
        loads++
        align = ""
        for (i = 2; i < NF; i++) if ($i == "align") align = $(i + 1)
        if (align !~ /^2\*\*[0-9]+$/) { bad("LOAD segment " loads " has no align field: " $0); next }
        power = substr(align, 4) + 0
        if (power < 14) bad("LOAD segment " loads " is aligned to " align ", not 2**14 or more")
    }
    $1 == "NEEDED" {
        needed = needed " " $2
        if ($2 != "libc.so" && $2 != "libm.so" && $2 != "libdl.so" && $2 != "liblog.so")
            bad("NEEDED library not allowed: " $2)
    }
    END {
        if (loads == 0) bad("no LOAD segment (is this the output of llvm-objdump -p?)")
        if (errors > 0) exit 1
        printf "elf ok: %d LOAD segments aligned to 16 KiB or more; NEEDED%s\n", loads, needed
    }
' "$1"
