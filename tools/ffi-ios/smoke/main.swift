// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

// Entry of the Swift smoke test (WP-09 S3 T-07; DL-248). One source for the
// iOS simulator app (tools/ffi-ios/run.sh) and the Linux host program
// (tools/ffi-ios/lib/host-smoke.sh).
//
//   RivqenSmoke [--page <file>] [--sha256 <hex>] [--work <dir>]
//               [--out <file>] [--status <file>]
//
// --page    the served page; default: page.html in the app bundle
// --sha256  the SHA-256 of the page; default: page.sha256 in the app bundle
// --work    an empty or missing directory for the keys and the store;
//           default: smoke-work (the folder is made, and it must be empty)
// --out     a file that gets the JSON lines too (stdout always gets them)
// --status  a file that gets "ok", "FAIL: <n> checks failed" or "usage: ..."
//
// A path without a leading "/" is in the Documents folder of the app (its
// data container on iOS; the home Documents folder elsewhere). `simctl launch`
// gives no exit code, so run.sh reads the status and out files.
// Exit 0 when every check passed, 1 when a check failed, 2 for a usage error.

import Foundation

func documents() -> URL {
    FileManager.default.urls(for: .documentDirectory, in: .userDomainMask).first
        ?? URL(fileURLWithPath: NSTemporaryDirectory())
}

func resolve(_ path: String) -> URL {
    path.hasPrefix("/") ? URL(fileURLWithPath: path) : documents().appendingPathComponent(path)
}

func writeText(_ text: String, to url: URL) {
    do {
        try Data(text.utf8).write(to: url)
    } catch {
        FileHandle.standardError.write(Data("smoke: cannot write \(url.path): \(error)\n".utf8))
    }
}

var options: [String: String] = [:]
var statusFile: URL?
@MainActor
func usage(_ message: String) -> Never {
    let text = "usage: RivqenSmoke [--page F] [--sha256 HEX] [--work DIR] [--out F] [--status F]: \(message)"
    FileHandle.standardError.write(Data((text + "\n").utf8))
    if let statusFile { writeText(text, to: statusFile) }
    exit(2)
}

let argv = Array(CommandLine.arguments.dropFirst())
var index = 0
while index < argv.count {
    let key = argv[index]
    guard key.hasPrefix("--"), index + 1 < argv.count else { usage("bad argument '\(key)'") }
    let name = String(key.dropFirst(2))
    guard ["page", "sha256", "work", "out", "status"].contains(name) else { usage("unknown option '\(key)'") }
    options[name] = argv[index + 1]
    if name == "status" { statusFile = resolve(argv[index + 1]) }
    index += 2
}

guard let pageUrl = options["page"].map(resolve) ?? Bundle.main.url(forResource: "page", withExtension: "html"),
      let pageData = try? Data(contentsOf: pageUrl)
else { usage("no page: give --page or put page.html into the app bundle") }
let expectedText = options["sha256"]
    ?? Bundle.main.url(forResource: "page", withExtension: "sha256").flatMap { try? String(contentsOf: $0, encoding: .utf8) }
guard let expected = expectedText?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased(),
      expected.count == 64, expected.allSatisfy({ $0.isHexDigit })
else { usage("no SHA-256: give --sha256 or put page.sha256 into the app bundle") }

let work = resolve(options["work"] ?? "smoke-work")
let fm = FileManager.default
do {
    try fm.createDirectory(at: work, withIntermediateDirectories: true)
} catch {
    usage("cannot make \(work.path): \(error)")
}
guard (try? fm.contentsOfDirectory(atPath: work.path))?.isEmpty == true else { usage("--work must be an empty directory") }

let outFile = options["out"].map(resolve)
/// The JSON lines of the run, for the out file.
final class Lines {
    var all: [String] = []
}
let lines = Lines()

#if os(iOS)
let linkage = "static library in the app"
#else
let linkage = "shared library"
#endif
let report = SmokeReport { line in
    lines.all.append(line)
    FileHandle.standardOutput.write(Data((line + "\n").utf8))
}
let ok = runSmoke(page: [UInt8](pageData), expected: expected, work: work, linkage: linkage, report: report)
if let outFile { writeText(lines.all.joined(separator: "\n") + "\n", to: outFile) }
// The status file comes last: run.sh waits for it, then reads the out file.
if let statusFile { writeText(ok ? "ok" : "FAIL: \(report.failed) checks failed", to: statusFile) }
exit(ok ? 0 : 1)
