// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

// The cases that move document bytes through the byte channel with the
// Swift wrapper of T-07 (crates/rivqen-ffi/bindings/swift/RivqenStream.swift).
// A read goes into fresh storage (H-174). Kept apart from the control plane.

import Foundation

let statusOk: Int32 = 0
let statusEnd: Int32 = 1
let statusPending: Int32 = 2
let statusClosed: Int32 = -1
let statusFailed: Int32 = -2

private let body = Array("<html><head><title>t</title></head><body>\(Marker.page)</body></html>".utf8)

private let legacyFields = [
    FfiField(name: "content-type", value: "text/html; charset=utf-8"),
    FfiField(name: "etag", value: "3e3184cbd12e5294959effe6f2d9985f50f4ea5d"),
    FfiField(name: "template-tag", value: "3c771bf015df2c410a41a6012804f645b3acc1bc"),
    FfiField(name: "cache-offline", value: "true"),
    FfiField(name: "template-change", value: "true"),
    FfiField(name: "set-cookie", value: "sid=\(Marker.cookie)"),
]

func stream(_ e: FfiEngine, _ handle: UInt64) throws -> RivqenStream {
    guard let s = try RivqenStream(engine: e, channel: e.streamChannel(), handle: handle) else {
        throw CheckFailed(description: "no stream for \(handle)")
    }
    return s
}

func write(_ e: FfiEngine, _ handle: UInt64, _ bytes: [UInt8]) throws -> RivqenStream.Reply {
    let s = try stream(e, handle)
    return bytes.withUnsafeBytes { s.write($0) }
}

func pair(_ r: RivqenStream.Reply) -> [Int] { [Int(r.status), r.value] }

/// Reads to the end into fresh (uninitialized) storage of `chunk` bytes.
func readAll(_ e: FfiEngine, _ handle: UInt64, chunk: Int = 16) throws -> (bytes: [UInt8], last: RivqenStream.Reply) {
    let s = try stream(e, handle)
    let buf = UnsafeMutableRawBufferPointer.allocate(byteCount: chunk, alignment: 1)
    defer { buf.deallocate() }
    var out: [UInt8] = []
    while true {
        let r = s.read(into: buf)
        if r.status != statusOk { return (out, r) }
        out.append(contentsOf: UnsafeRawBufferPointer(rebasing: buf[0..<r.value]))
    }
}

private func startLegacy(_ f: StoreFixture, cookie: String?) throws
    -> (session: FfiSession, request: UInt64, body: UInt64, fields: [FfiField]) {
    let out = try f.engine.open(now: now(), request: request(fields: []), partition: bytes(32, 7),
                                varyKey: bytes(32, 1), nonce: nil)
    let token = try lookupToken(out.actions)
    try f.store.lookup(token: token, nowWallS: wall)
    try eq(try f.engine.handle(now: now(), session: out.session, event: .cacheLookupDone(token: token)), [.readCookie],
           "read cookie")
    let sent = try f.engine.handleCookie(now: now(), session: out.session, cookie: cookie)
    guard case let .sendHttpRequest(request, fields, _, bodyStream) = sent.first else {
        throw CheckFailed(description: "\(sent)")
    }
    return (out.session, request, bodyStream, fields)
}

private func legacyHead(_ request: UInt64) -> FfiEvent {
    .httpResponseHead(head: FfiResponseHead(request: request, status: 200, fields: legacyFields, finalUrl: url,
                                            redirected: false, fieldsVisible: true, credentials: .absent))
}

func bytesCases() -> [Case] { [
    Case(name: "bytes_body_through_the_input_stream", build: .default) {
        let e = try engine()
        let out = try open(e)
        let (request, input) = try requestOf(out.actions)
        _ = try e.handle(now: now(1), session: out.session, event: head(request))
        try eq(pair(try write(e, input, Array("<p>plain page</p>".utf8))), [0, 17], "write")
        try eq(try e.handle(now: now(2), session: out.session, event: .httpBodyAvailable(request: request)), [], "body")
        try plainFallback(try e.handle(now: now(3), session: out.session, event: .httpCompleted(request: request)))
        try eq(pair(try write(e, input, [1])), [-1, 0], "write after the end")
    },
    Case(name: "bytes_full_input_stream_drains_on_body_available", build: .default) {
        let e = try engine()
        let out = try open(e)
        let (request, input) = try requestOf(out.actions)
        _ = try e.handle(now: now(1), session: out.session, event: head(request))
        let limits = ffiDefaultEngineConfig().limits
        let bound = Int(limits.prefixBufferBytes + limits.maxChunkBytes)
        let all = [UInt8](repeating: 0x61, count: bound + 10)
        try eq(pair(try write(e, input, all)), [0, bound], "first write")
        try eq(pair(try write(e, input, Array(all[bound...]))), [2, 0], "full")
        let drained = try e.handle(now: now(2), session: out.session, event: .httpBodyAvailable(request: request))
        try check(drained.allSatisfy { if case .scheduleTimer = $0 { true } else { false } }, "\(drained)")
        try eq(pair(try write(e, input, Array(all[bound...]))), [0, 10], "after the drain")
        try plainFallback(try e.handle(now: now(3), session: out.session, event: .httpCompleted(request: request)))
    },
    Case(name: "bytes_reload_closes_the_old_input_stream", build: .default) {
        let e = try engine()
        let out = try open(e)
        let old = try requestOf(out.actions)
        let reloaded = try e.reload(now: now(1), session: out.session, nonce: nil, networkValid: true)
        let new = try requestOf(reloaded.actions)
        try eq(pair(try write(e, old.stream, [1])), [-1, 0], "old stream")
        try eq(pair(try write(e, new.stream, [1])), [0, 1], "new stream")
    },
    Case(name: "bytes_engine_freed_during_read", build: .default) {
        let buf = UnsafeMutableRawBufferPointer.allocate(byteCount: 1, alignment: 1)
        defer { buf.deallocate() }
        func startRead() throws -> RivqenStream {
            let e = try engine()
            let input = try requestOf(try open(e).actions).stream
            let wrong = try engine()
            try check(try RivqenStream(engine: e, channel: wrong.streamChannel(), handle: input) == nil,
                      "foreign channel accepted")
            let s = try stream(e, input)
            try eq(pair(try write(e, input, [1, 2])), [0, 2], "seed")
            try eq(pair(s.read(into: buf)), [0, 1], "first byte")
            return s
        }
        let s = try startRead()
        try eq(pair(s.read(into: buf)), [-1, 0], "read after release")
        try eq(s.close(), statusClosed, "close")
    },
    Case(name: "bytes_shutdown_closes_every_stream", build: .default) {
        let e = try engine()
        let input = try requestOf(try open(e).actions).stream
        try e.shutdown()
        try eq(pair(try write(e, input, [1])), [-1, 0], "write after shutdown")
    },
    Case(name: "legacy_quick_document_and_cookie_markers", build: .legacy) {
        try withStore(legacy: true) { f in
            let e = f.engine
            let start = try startLegacy(f, cookie: "sid=\(Marker.cookie)")
            try eq(start.fields, [FfiField(name: "accept-diff", value: "true"),
                                  FfiField(name: "cookie", value: "sid=\(Marker.cookie)")], "fields")
            try scan("legacy SendHttpRequest",
                     FfiAction.sendHttpRequest(request: start.request, fields: start.fields, fallback: false,
                                               bodyStream: start.body))
            let cookies = withoutTimers(try e.handle(now: now(), session: start.session, event: legacyHead(start.request)))
            try eq(cookies, [.storeCookies(cookies: ["sid=\(Marker.cookie)"])], "cookies")
            try scan("legacy StoreCookies", cookies)
            try eq(pair(try write(e, start.body, body)), [0, body.count], "write")
            try eq(try e.handle(now: now(), session: start.session, event: .httpBodyAvailable(request: start.request)), [],
                   "body")
            let end = withoutTimers(try e.handle(now: now(), session: start.session,
                                                 event: .httpCompleted(request: start.request)))
            guard end.count == 1, case .result(.firstLoad, nil, .some) = end[0] else {
                throw CheckFailed(description: "\(end)")
            }
            let ready = withoutTimers(try e.handle(now: now(), session: start.session, event: .webViewReady))
            guard ready.count == 1, case let .loadDocument(200, _, doc, len) = ready[0] else {
                throw CheckFailed(description: "\(ready)")
            }
            try eq(len, UInt64(body.count), "len")
            try scan("legacy LoadDocument", ready[0])
            try eq(pair(try stream(e, doc).available()), [0, body.count], "available")
            let (read, last) = try readAll(e, doc, chunk: 7)
            try eq(read, body, "document bytes")
            try eq(pair(last), [1, 0], "end")
            let message = withoutTimers(try e.handle(now: now(), session: start.session, event: .pageMessageRequest))
            guard message.count == 1, case let .pageMessage(text) = message[0], text.contains("\"srcCode\"") else {
                throw CheckFailed(description: "\(message)")
            }
            try scan("legacy PageMessage", message[0])
            try eq(try e.cancel(now: now(), session: start.session).last, .sessionClosed, "cancel")
            try eq(try stream(e, doc).close(), statusOk, "close")
            try eq(try stream(e, doc).close(), statusClosed, "second close")
            try eq(try e.takeLog(max: 64).records, [], "log")
        }
    },
    Case(name: "legacy_cancel_fails_an_open_intercept_answer", build: .legacy) {
        try withStore(legacy: true, presentation: .standard) { f in
            let e = f.engine
            let start = try startLegacy(f, cookie: nil)
            _ = try e.handle(now: now(), session: start.session, event: legacyHead(start.request))
            try eq(pair(try write(e, start.body, Array(body[0..<20]))), [0, 20], "half")
            _ = try e.handle(now: now(), session: start.session, event: .httpBodyAvailable(request: start.request))
            try eq(withoutTimers(try e.handle(now: now(), session: start.session, event: .webViewReady)),
                   [.loadNormally(url: url)], "ready")
            let answer = withoutTimers(try e.handle(now: now(), session: start.session, event: .intercept(intercept: 9)))
            guard case let .interceptHead(_, _, _, handle) = answer.first else {
                throw CheckFailed(description: "\(answer)")
            }
            try scan("legacy InterceptHead", answer[0])
            let cancelled = try e.cancel(now: now(), session: start.session)
            try check(cancelled.contains(.interceptEnd(intercept: 9, complete: false)), "\(cancelled)")
            // An error is never END (ADR-009 item 5): TRANSPORT_DISCONNECTED is 12.
            try eq(pair(try readAll(e, handle).last), [Int(statusFailed), 12], "failed")
            try eq(try stream(e, handle).close(), statusOk, "close")
        }
    },
] }
