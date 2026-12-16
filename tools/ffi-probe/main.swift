// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

import Foundation

private final class Listener: Observer {
    func onCaller() -> Bool { Thread.isMainThread }
    func signal() throws {}
    func bytes() -> Data { Data() }
    func flag() -> Bool { false }
}

if CommandLine.arguments.last == "crash" {
    infallible()
    exit(0)
}

let sample = Sample(label: "marker", count: 37)
var output = ""
dump(sample, to: &output)
for text in [String(describing: sample), output] {
    precondition(text.contains("marker") && text.contains("37"))
}
precondition(echo(choice: .first) == .first)
Session().shutdown()
let direct = try onCaller(observer: Listener(), spawn: false)
let spawned = try onCaller(observer: Listener(), spawn: true)
precondition(direct && !spawned)
do {
    try fallible()
    preconditionFailure("panic returned normally")
} catch {
    precondition(error.localizedDescription.contains("probe panic"))
}
