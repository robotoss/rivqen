// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

// Entry: `swift-suite default|legacy`. The build name selects the cases
// for the library that run.sh built (with or without `legacy`).

import Foundation

guard CommandLine.arguments.count == 2, let build = Build(rawValue: CommandLine.arguments[1]) else {
    FileHandle.standardError.write(Data("usage: swift-suite default|legacy\n".utf8))
    exit(2)
}
let failed = runCases(controlCases() + storeCases() + markerCases() + bytesCases(), build)
exit(failed == 0 ? 0 : 1)
