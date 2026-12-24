// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

// Entry: `java ... MainKt default|legacy`. The build name selects the
// cases for the library that run.sh built (with or without `legacy`).

import kotlin.system.exitProcess

fun main(args: Array<String>) {
    val build = when (args.singleOrNull()) {
        "default" -> Build.DEFAULT
        "legacy" -> Build.LEGACY
        else -> {
            System.err.println("usage: MainKt default|legacy")
            exitProcess(2)
        }
    }
    // The JNI functions need the library in the class loader (JNA alone
    // does not register them).
    System.load(System.getProperty("rivqen.lib") ?: error("set -Drivqen.lib"))
    val failed = runCases(abiCases + controlCases + storeCases + markerCases + bytesCases, build)
    exitProcess(if (failed == 0) 0 else 1)
}
