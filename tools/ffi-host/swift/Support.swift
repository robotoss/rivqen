// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

// The test runner and the fixtures of the Swift host suite (WP-09 S2 T-08).
// The suite calls the generated bindings as the iOS SDK will; it never
// edits them (H-178).

import Foundation

enum Build: String { case `default`, legacy }

struct Case {
    let name: String
    let build: Build
    let body: () throws -> Void
}

struct CheckFailed: Error, CustomStringConvertible {
    let description: String
}

func check(_ condition: Bool, _ what: @autoclosure () -> String) throws {
    if !condition { throw CheckFailed(description: what()) }
}

func eq<T: Equatable>(_ actual: T, _ expected: T, _ what: String = "value") throws {
    try check(actual == expected, "\(what): expected <\(expected)>, got <\(actual)>")
}

let origin = "https://shop.example.com"
let url = "https://shop.example.com/catalog"
let wall: UInt64 = 1_800_000_000

func now(_ monoMs: UInt64 = 0) -> FfiNow { FfiNow(monoMs: monoMs, wallS: wall) }

func bytes(_ n: Int, _ value: UInt8) -> Data { Data(repeating: value, count: n) }

func config(legacy: Bool = false, presentation: FfiPresentation = .quick) -> FfiEngineConfig {
    var c = ffiDefaultEngineConfig()
    if legacy {
        c.legacyOrigins = [origin]
        c.legacyPresentation = presentation
    } else {
        c.rqpAllowlist = [origin]
    }
    return c
}

func engine(store: FfiStore? = nil, legacy: Bool = false, presentation: FfiPresentation = .quick) throws -> FfiEngine {
    try FfiEngine(config: config(legacy: legacy, presentation: presentation), abiVersion: ffiAbiVersion(), store: store)
}

func request(_ u: String = url, fields: [FfiField] = [FfiField(name: "x-platform", value: "1")]) -> FfiOpenRequest {
    FfiOpenRequest(url: u, anonymous: false, networkValid: true, platformFields: fields)
}

func open(_ e: FfiEngine, _ u: String = url, nonce: Data? = bytes(16, 9)) throws -> FfiSessionActions {
    try e.open(now: now(), request: request(u), partition: bytes(32, 7), varyKey: bytes(32, 1), nonce: nonce)
}

/// The one non-fallback request of `actions`: its id and its body stream.
func requestOf(_ actions: [FfiAction]) throws -> (request: UInt64, stream: UInt64) {
    var found: [(UInt64, UInt64)] = []
    for a in actions {
        if case let .sendHttpRequest(request, _, false, bodyStream) = a { found.append((request, bodyStream)) }
    }
    try eq(found.count, 1, "requests in \(actions)")
    return found[0]
}

func head(_ request: UInt64, fields: [FfiField] = [FfiField(name: "content-type", value: "text/html")]) -> FfiEvent {
    .httpResponseHead(head: FfiResponseHead(
        request: request, status: 200, fields: fields, finalUrl: url, redirected: false,
        fieldsVisible: true, credentials: .absent))
}

func lookupToken(_ actions: [FfiAction]) throws -> UInt64 {
    let tokens = actions.compactMap { a -> UInt64? in
        if case let .cacheLookup(token) = a { return token }
        return nil
    }
    try eq(tokens.count, 1, "lookups in \(actions)")
    return tokens[0]
}

func sends(_ actions: [FfiAction]) -> Int {
    actions.filter { if case .sendHttpRequest = $0 { return true } else { return false } }.count
}

func withoutTimers(_ actions: [FfiAction]) -> [FfiAction] {
    actions.filter { if case .scheduleTimer = $0 { return false } else { return true } }
}

/// The plain fallback of an RQP session that met a normal page.
func plainFallback(_ actions: [FfiAction]) throws {
    try eq(actions, [.loadNormally(url: url), .result(outcome: .fallback(code: nil), error: nil, legacy: nil), .sessionClosed],
           "plain fallback")
}

struct Planted: Error {}

/// A key port that records the key names; `fail` makes every call throw it.
final class Keys: FfiKeyProvider, @unchecked Sendable {
    private let lock = NSLock()
    private var recorded: [String] = []
    private let fail: (@Sendable () -> any Error)?

    init(fail: (@Sendable () -> any Error)? = nil) { self.fail = fail }

    var names: [String] { lock.withLock { recorded } }

    private func enter(_ name: String) throws {
        lock.withLock { recorded.append(name) }
        if let fail { throw fail() }
    }

    func dataKey(name: String) throws -> Data { try enter(name); return bytes(32, 5) }
    func deleteKey(name: String) throws -> Bool { try enter("delete:\(name)"); return true }
    func random(len: UInt32) throws -> Data {
        try enter("random")
        return Data((0..<Int(len)).map { UInt8($0 % 251) ^ 0x5a })
    }
}

/// A store in a new temporary directory; `close` removes it.
final class StoreFixture {
    let dir: URL
    let store: FfiStore
    let engine: FfiEngine

    init(keys: FfiKeyProvider = Keys(), legacy: Bool = false, presentation: FfiPresentation = .quick) throws {
        dir = FileManager.default.temporaryDirectory.appendingPathComponent("rivqen-ffi-host-swift-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        store = try FfiStore.open(root: dir.path, keyProvider: keys, nowWallS: wall)
        engine = try rivqenEngine(store: store, legacy: legacy, presentation: presentation)
    }

    func close() {
        _ = try? engine.shutdown()
        _ = try? store.shutdown()
        try? FileManager.default.removeItem(at: dir)
    }
}

/// `engine` under another name, for the initializer of StoreFixture.
func rivqenEngine(store: FfiStore?, legacy: Bool, presentation: FfiPresentation) throws -> FfiEngine {
    try engine(store: store, legacy: legacy, presentation: presentation)
}

func withStore(keys: FfiKeyProvider = Keys(), legacy: Bool = false, presentation: FfiPresentation = .quick,
               _ body: (StoreFixture) throws -> Void) throws {
    let f = try StoreFixture(keys: keys, legacy: legacy, presentation: presentation)
    defer { f.close() }
    try body(f)
}

/// Runs the cases of `build`. Prints one line per case and returns the failures.
func runCases(_ cases: [Case], _ build: Build) -> Int {
    var failed = 0
    for c in cases where c.build == build {
        do {
            try c.body()
            print("PASS swift \(build.rawValue) \(c.name)")
        } catch {
            failed += 1
            print("FAIL swift \(build.rawValue) \(c.name): \(error)")
        }
    }
    return failed
}
