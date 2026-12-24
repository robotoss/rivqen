// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

// The smoke test of DL-248 in Swift (WP-09 S3 T-07). The same checks as
// tools/ffi-android/smoke/Smoke.kt, through the generated UniFFI bindings and
// the C ABI wrapper RivqenStream.swift. It never edits the bindings (H-178).
//
// This file has no platform code: it compiles for the iOS simulator app
// (tools/ffi-ios/run.sh, step ios-smoke) and with Swift for Linux against the
// host library (tools/ffi-ios/lib/host-smoke.sh), so the checks are proven on
// the host before the Mac run. Platform code is in main.swift.
//
// Output: one JSON line per check, {"check":<name>,"ok":<bool>,"detail":<text>},
// then {"check":"summary","ok":<bool>,"passed":<n>,"failed":<n>}: the form of
// the Android smoke test, so one parser reads both.

import Foundation

let smokeOrigin = "https://shop.example.com"
let smokeUrl = "https://shop.example.com/catalog"
let smokeWall: UInt64 = 1_800_000_000

/// The ABI version of a build with the feature `legacy` (RQ_ABI_VERSION_BASE | RQ_ABI_LEGACY_BIT).
let legacyAbi: UInt32 = 0x8000_0001

/// Status values of the byte channel (rivqen_stream.h, FFI §8.3).
enum SmokeStatus {
    static let ok: Int32 = 0
    static let end: Int32 = 1
    static let pending: Int32 = 2
    static let closed: Int32 = -1
}

struct SmokeFailure: Error, CustomStringConvertible {
    let description: String
}

// MARK: - SHA-256 (FIPS 180-4)

/// SHA-256 in plain Swift: CryptoKit is not in Swift for Linux, and the app
/// links no other library. The check `sha256_known_answers` tests it.
func sha256Hex(_ message: [UInt8]) -> String {
    let k: [UInt32] = [
        0x428a_2f98, 0x7137_4491, 0xb5c0_fbcf, 0xe9b5_dba5, 0x3956_c25b, 0x59f1_11f1, 0x923f_82a4, 0xab1c_5ed5,
        0xd807_aa98, 0x1283_5b01, 0x2431_85be, 0x550c_7dc3, 0x72be_5d74, 0x80de_b1fe, 0x9bdc_06a7, 0xc19b_f174,
        0xe49b_69c1, 0xefbe_4786, 0x0fc1_9dc6, 0x240c_a1cc, 0x2de9_2c6f, 0x4a74_84aa, 0x5cb0_a9dc, 0x76f9_88da,
        0x983e_5152, 0xa831_c66d, 0xb003_27c8, 0xbf59_7fc7, 0xc6e0_0bf3, 0xd5a7_9147, 0x06ca_6351, 0x1429_2967,
        0x27b7_0a85, 0x2e1b_2138, 0x4d2c_6dfc, 0x5338_0d13, 0x650a_7354, 0x766a_0abb, 0x81c2_c92e, 0x9272_2c85,
        0xa2bf_e8a1, 0xa81a_664b, 0xc24b_8b70, 0xc76c_51a3, 0xd192_e819, 0xd699_0624, 0xf40e_3585, 0x106a_a070,
        0x19a4_c116, 0x1e37_6c08, 0x2748_774c, 0x34b0_bcb5, 0x391c_0cb3, 0x4ed8_aa4a, 0x5b9c_ca4f, 0x682e_6ff3,
        0x748f_82ee, 0x78a5_636f, 0x84c8_7814, 0x8cc7_0208, 0x90be_fffa, 0xa450_6ceb, 0xbef9_a3f7, 0xc671_78f2,
    ]
    var h: [UInt32] = [
        0x6a09_e667, 0xbb67_ae85, 0x3c6e_f372, 0xa54f_f53a, 0x510e_527f, 0x9b05_688c, 0x1f83_d9ab, 0x5be0_cd19,
    ]
    var data = message
    let bitLength = UInt64(message.count) &* 8
    data.append(0x80)
    while data.count % 64 != 56 { data.append(0) }
    for shift in stride(from: 56, through: 0, by: -8) { data.append(UInt8(truncatingIfNeeded: bitLength >> UInt64(shift))) }
    func rotr(_ x: UInt32, _ n: UInt32) -> UInt32 { (x >> n) | (x << (32 - n)) }
    var w = [UInt32](repeating: 0, count: 64)
    for block in stride(from: 0, to: data.count, by: 64) {
        for t in 0..<16 {
            let i = block + t * 4
            w[t] = UInt32(data[i]) << 24 | UInt32(data[i + 1]) << 16 | UInt32(data[i + 2]) << 8 | UInt32(data[i + 3])
        }
        for t in 16..<64 {
            let s0 = rotr(w[t - 15], 7) ^ rotr(w[t - 15], 18) ^ (w[t - 15] >> 3)
            let s1 = rotr(w[t - 2], 17) ^ rotr(w[t - 2], 19) ^ (w[t - 2] >> 10)
            w[t] = w[t - 16] &+ s0 &+ w[t - 7] &+ s1
        }
        var a = h[0], b = h[1], c = h[2], d = h[3], e = h[4], f = h[5], g = h[6], hh = h[7]
        for t in 0..<64 {
            let s1 = rotr(e, 6) ^ rotr(e, 11) ^ rotr(e, 25)
            let ch = (e & f) ^ (~e & g)
            let t1 = hh &+ s1 &+ ch &+ k[t] &+ w[t]
            let s0 = rotr(a, 2) ^ rotr(a, 13) ^ rotr(a, 22)
            let maj = (a & b) ^ (a & c) ^ (b & c)
            let t2 = s0 &+ maj
            hh = g; g = f; f = e; e = d &+ t1; d = c; c = b; b = a; a = t1 &+ t2
        }
        h[0] = h[0] &+ a; h[1] = h[1] &+ b; h[2] = h[2] &+ c; h[3] = h[3] &+ d
        h[4] = h[4] &+ e; h[5] = h[5] &+ f; h[6] = h[6] &+ g; h[7] = h[7] &+ hh
    }
    let hexDigits = Array("0123456789abcdef")
    var out = ""
    for word in h {
        for shift in stride(from: 28, through: 0, by: -4) { out.append(hexDigits[Int((word >> UInt32(shift)) & 0xf)]) }
    }
    return out
}

// MARK: - Report

/// A JSON string literal: quotes, backslashes and control characters escaped.
func jsonString(_ text: String) -> String {
    var out = "\""
    for scalar in text.unicodeScalars {
        switch scalar {
        case "\"": out += "\\\""
        case "\\": out += "\\\\"
        default:
            if scalar.value < 0x20 {
                let hex = String(scalar.value, radix: 16)
                out += "\\u" + String(repeating: "0", count: 4 - hex.count) + hex
            } else {
                out.unicodeScalars.append(scalar)
            }
        }
    }
    return out + "\""
}

/// The checks of one run: each prints one JSON line through `emit`.
final class SmokeReport {
    private(set) var passed = 0
    private(set) var failed = 0
    private let emit: (String) -> Void

    init(emit: @escaping (String) -> Void) { self.emit = emit }

    func line(_ name: String, _ ok: Bool, _ detail: String) {
        if ok { passed += 1 } else { failed += 1 }
        emit("{\"check\":\(jsonString(name)),\"ok\":\(ok),\"detail\":\(jsonString(detail))}")
    }

    /// Runs `body`; a thrown error is a failed check with its text.
    func check(_ name: String, _ body: () throws -> (Bool, String)) {
        do {
            let (ok, detail) = try body()
            line(name, ok, detail)
        } catch {
            line(name, false, "\(type(of: error)): \(error)")
        }
    }

    /// The summary line; true when every check passed.
    func finish() -> Bool {
        let ok = failed == 0 && passed > 0
        emit("{\"check\":\"summary\",\"ok\":\(ok),\"passed\":\(passed),\"failed\":\(failed)}")
        return ok
    }
}

// MARK: - Key port

/// The key port of the smoke test: one file of 32 random bytes per key name in
/// `dir` (the run directory of the app container), so nothing outside it is written.
final class DirKeys: FfiKeyProvider, @unchecked Sendable {
    // @unchecked Sendable: every member is immutable or used under `lock`.
    private let dir: URL
    private let lock = NSLock()

    init(dir: URL) { self.dir = dir }

    private func file(_ name: String) throws -> URL {
        // Invariant: the store gives names of the form p-<hex>; any other
        // character could leave the directory, so it is refused.
        let allowed = name.unicodeScalars.allSatisfy { $0 == "-" || ($0.isASCII && CharacterSet.alphanumerics.contains($0)) }
        guard !name.isEmpty, allowed else { throw FfiKeyError.Unavailable }
        return dir.appendingPathComponent(name)
    }

    func dataKey(name: String) throws -> Data {
        let f = try file(name)
        return try lock.withLock {
            if !FileManager.default.fileExists(atPath: f.path) {
                var generator = SystemRandomNumberGenerator()
                let key = Data((0..<32).map { _ in UInt8.random(in: 0...255, using: &generator) })
                do { try key.write(to: f) } catch { throw FfiKeyError.Unavailable }
            }
            guard let key = try? Data(contentsOf: f), key.count == 32 else { throw FfiKeyError.Unavailable }
            return key
        }
    }

    func deleteKey(name: String) throws -> Bool {
        let f = try file(name)
        return lock.withLock { (try? FileManager.default.removeItem(at: f)) != nil }
    }

    func random(len: UInt32) throws -> Data {
        var generator = SystemRandomNumberGenerator()
        return Data((0..<Int(len)).map { _ in UInt8.random(in: 0...255, using: &generator) })
    }
}

// MARK: - Driver

/// The legacy page head of the served fixture (the etag and template tag of the legacy fixtures).
func pageFields() -> [FfiField] { [
    FfiField(name: "content-type", value: "text/html; charset=utf-8"),
    FfiField(name: "etag", value: "3e3184cbd12e5294959effe6f2d9985f50f4ea5d"),
    FfiField(name: "template-tag", value: "3c771bf015df2c410a41a6012804f645b3acc1bc"),
    FfiField(name: "cache-offline", value: "true"),
    FfiField(name: "template-change", value: "true"),
] }

/// What one navigation gave.
struct Navigation {
    let session: FfiSession
    var actions: [FfiAction] = []
    var requestFields: [[FfiField]] = []
    var commits: [FfiCommitOutcome] = []
    /// The stream and length of LoadDocument.
    var document: (stream: UInt64, len: UInt64)?
}

func stream(_ engine: FfiEngine, _ handle: UInt64) throws -> RivqenStream {
    guard let s = try RivqenStream(engine: engine, handle: handle) else {
        throw SmokeFailure(description: "the registry address is not a pointer")
    }
    return s
}

/// Drives one navigation as the SDK does. The driver itself is the server:
/// each request gets the page through the byte channel (rq_stream_write) and
/// the events HttpResponseHead, HttpBodyAvailable and HttpCompleted. When
/// nothing is left to do, the web view is ready.
final class Driver {
    private let engine: FfiEngine
    private let store: FfiStore
    private let page: [UInt8]
    private var clock: UInt64 = 1

    init(engine: FfiEngine, store: FfiStore, page: [UInt8]) {
        self.engine = engine
        self.store = store
        self.page = page
    }

    func now() -> FfiNow {
        clock += 1
        return FfiNow(monoMs: clock, wallS: smokeWall)
    }

    func navigate(partition: UInt8) throws -> Navigation {
        let request = FfiOpenRequest(url: smokeUrl, anonymous: false, networkValid: true, platformFields: [])
        let out = try engine.open(now: now(), request: request, partition: Data(repeating: partition, count: 32),
                                  varyKey: Data(repeating: 1, count: 32), nonce: nil)
        var nav = Navigation(session: out.session)
        var queue = out.actions
        var ready = false
        var steps = 0
        while true {
            // Invariant: one navigation of the smoke test needs far fewer
            // steps; a loop that does not end is a failure, not a hang.
            steps += 1
            guard steps < 1000 else { throw SmokeFailure(description: "navigation does not end: \(nav.actions.count) actions") }
            if queue.isEmpty {
                if ready || nav.document != nil { break }
                ready = true
                queue += try engine.handle(now: now(), session: out.session, event: .webViewReady)
                continue
            }
            let action = queue.removeFirst()
            nav.actions.append(action)
            switch action {
            case let .cacheLookup(token):
                try store.lookup(token: token, nowWallS: smokeWall)
                queue += try engine.handle(now: now(), session: out.session, event: .cacheLookupDone(token: token))
            case .readCookie:
                queue += try engine.handleCookie(now: now(), session: out.session, cookie: nil)
            case let .sendHttpRequest(request, fields, _, bodyStream):
                nav.requestFields.append(fields)
                queue += try serve(out.session, request: request, bodyStream: bodyStream)
            case let .commitCache(token):
                nav.commits.append(try store.commit(token: token))
            case let .loadDocument(_, _, stream, len):
                nav.document = (stream, len)
            default:
                break
            }
        }
        return nav
    }

    private func serve(_ session: FfiSession, request: UInt64, bodyStream: UInt64) throws -> [FfiAction] {
        var out: [FfiAction] = []
        let head = FfiResponseHead(request: request, status: 200, fields: pageFields(), finalUrl: smokeUrl,
                                   redirected: false, fieldsVisible: true, credentials: .absent)
        out += try engine.handle(now: now(), session: session, event: .httpResponseHead(head: head))
        let input = try stream(engine, bodyStream)
        var offset = 0
        var pending = 0
        while offset < page.count {
            let reply = page[offset...].withUnsafeBytes { input.write($0) }
            switch reply.status {
            case SmokeStatus.ok: offset += reply.value
            // Full: the engine drains the stream on HttpBodyAvailable (FFI §10.2 rule 4).
            case SmokeStatus.pending:
                pending += 1
                guard pending < 1000 else { throw SmokeFailure(description: "the input stream stays full") }
            // The session no longer reads this request (for example a quick cached answer).
            default: return out
            }
            out += try engine.handle(now: now(), session: session, event: .httpBodyAvailable(request: request))
        }
        out += try engine.handle(now: now(), session: session, event: .httpCompleted(request: request))
        return out
    }
}

/// Reads `handle` to its end through the C ABI (rq_stream_read) into fresh
/// storage of `chunk` bytes: the bytes and the last status.
func readAll(_ s: RivqenStream, chunk: Int = 64) -> (bytes: [UInt8], last: Int32) {
    let buf = UnsafeMutableRawBufferPointer.allocate(byteCount: chunk, alignment: 1)
    defer { buf.deallocate() }
    var out: [UInt8] = []
    while true {
        let r = s.read(into: buf)
        if r.status != SmokeStatus.ok { return (out, r.status) }
        out.append(contentsOf: UnsafeRawBufferPointer(rebasing: buf[0..<r.value]))
    }
}

func makeEngine(_ store: FfiStore) throws -> FfiEngine {
    var config = ffiDefaultEngineConfig()
    config.legacyOrigins = [smokeOrigin]
    config.legacyPresentation = .quick
    return try FfiEngine(config: config, abiVersion: ffiAbiVersion(), store: store)
}

// MARK: - The checks

/// Runs every check of the smoke test. `work` must be an empty directory
/// (the keys and the store go there). Returns true when every check passed.
func runSmoke(page: [UInt8], expected: String, work: URL, linkage: String, report: SmokeReport) -> Bool {
    report.check("sha256_known_answers") {
        let empty = sha256Hex([])
        let abc = sha256Hex(Array("abc".utf8))
        let long = sha256Hex(Array("abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq".utf8))
        let ok = empty == "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
            && abc == "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
            && long == "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        return (ok, "FIPS 180-4 examples")
    }
    report.check("page_sha256") { (sha256Hex(page) == expected, "served page \(page.count) bytes") }

    // 1. The library: linked into the program (static on iOS, shared on the host).
    report.check("load_library") { (ffiAbiVersion() != 0, linkage) }
    // 2. The ABI version of the build (the legacy build).
    report.check("abi_version") {
        let v = ffiAbiVersion()
        let hex = String(v, radix: 16)
        return (v == legacyAbi, "0x" + String(repeating: "0", count: max(0, 8 - hex.count)) + hex)
    }

    // 3. A store with a key port in the run directory.
    let store: FfiStore
    do {
        let keys = work.appendingPathComponent("keys")
        let storeDir = work.appendingPathComponent("store")
        try FileManager.default.createDirectory(at: keys, withIntermediateDirectories: true)
        try FileManager.default.createDirectory(at: storeDir, withIntermediateDirectories: true)
        store = try FfiStore.open(root: storeDir.path, keyProvider: DirKeys(dir: keys), nowWallS: smokeWall)
    } catch {
        report.line("store_open", false, "\(type(of: error)): \(error)")
        return report.finish()
    }
    report.line("store_open", true, "run directory")

    // 4 to 6 use one engine; the function returns a stream that is being
    // read, and the engine is released when the function returns (H-183).
    let reading = navigateAndRead(store: store, page: page, expected: expected, report: report)

    // 7. H-183: the engine is released while a stream is read; the reader gets CLOSED.
    report.check("engine_release_during_read_gives_closed") {
        guard let reading else { return (false, "no stream was being read") }
        let (s, first) = reading
        let buf = UnsafeMutableRawBufferPointer.allocate(byteCount: 8, alignment: 1)
        defer { buf.deallocate() }
        let after = s.read(into: buf)
        let available = s.available()
        let close = s.close()
        let ok = first.status == SmokeStatus.ok && after.status == SmokeStatus.closed && after.value == 0
            && available.status == SmokeStatus.closed && available.value == 0 && close == SmokeStatus.closed
        return (ok, "first \(first), read after release \(after), available \(available), close \(close)")
    }

    report.check("store_shutdown") {
        try store.shutdown()
        return (true, "closed")
    }
    return report.finish()
}

/// Checks 4 to 6 on a new engine. Returns a document stream with one chunk
/// read and the reply of that read; the engine and its driver are released on
/// return, so only the stream (and its channel) is left.
private func navigateAndRead(store: FfiStore, page: [UInt8], expected: String, report: SmokeReport)
    -> (RivqenStream, RivqenStream.Reply)? {
    let engine: FfiEngine
    do {
        engine = try makeEngine(store)
    } catch {
        report.line("engine_new", false, "\(type(of: error)): \(error)")
        return nil
    }
    let driver = Driver(engine: engine, store: store, page: page)

    // 4. The first visit fills the store; the second visit is the stored navigation.
    report.check("first_navigation_stores_the_page") {
        let nav = try driver.navigate(partition: 7)
        _ = try engine.cancel(now: driver.now(), session: nav.session)
        var closed = "none"
        if let doc = nav.document { closed = "\(try stream(engine, doc.stream).close())" }
        return (nav.commits == [.applied], "commits \(nav.commits), document close \(closed)")
    }
    var stored: Navigation?
    report.check("stored_navigation") {
        let nav = try driver.navigate(partition: 7)
        stored = nav
        let names = nav.requestFields.joined().map { $0.name.lowercased() }
        // A navigation that found the stored page sends its etag and template tag.
        let usedStore = names.contains("if-none-match") || names.contains("template-tag")
        return (nav.document != nil && usedStore, "request fields \(names), document \(nav.document.map { "\($0.len)" } ?? "none")")
    }

    // 5. The document through the C ABI byte channel, compared with the page.
    report.check("document_sha256_c_abi") {
        guard let nav = stored, let doc = nav.document else { return (false, "no document") }
        let s = try stream(engine, doc.stream)
        let (bytes, last) = readAll(s)
        let close = s.close()
        _ = try engine.cancel(now: driver.now(), session: nav.session)
        let digest = sha256Hex(bytes)
        let ok = last == SmokeStatus.end && digest == expected && UInt64(bytes.count) == doc.len && close == SmokeStatus.ok
        return (ok, "status \(last), \(bytes.count) bytes, sha256 \(digest), close \(close)")
    }

    // 6. A third navigation: one chunk of its document is read, the rest is
    //    read after the engine is released (check 7).
    var reading: (RivqenStream, RivqenStream.Reply)?
    report.check("document_read_started") {
        let nav = try driver.navigate(partition: 7)
        guard let doc = nav.document else { return (false, "no document in \(nav.actions.count) actions") }
        let s = try stream(engine, doc.stream)
        let buf = UnsafeMutableRawBufferPointer.allocate(byteCount: 8, alignment: 1)
        defer { buf.deallocate() }
        let first = s.read(into: buf)
        reading = (s, first)
        return (first.status == SmokeStatus.ok && first.value > 0, "first read \(first)")
    }
    return reading
}
