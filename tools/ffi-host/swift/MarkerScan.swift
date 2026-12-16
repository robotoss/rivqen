// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

// The H-181 marker scan in Swift: marker strings go into URLs, field
// values, cookies and page text; every text form of every exported record
// and enum that can hold them must not contain a marker. `dump()` is the
// exception that the SDK rule "no dump() of an FFI type" covers: the case
// `dump_shows_the_fields` records that it prints them.

import Foundation

enum Marker {
    static let urlPath = "mkUrlPath7f3a"
    static let urlQuery = "mkUrlQuery7f3a"
    static let field = "mkField7f3a"
    static let cookie = "mkCookie7f3a"
    static let page = "mkPage7f3a"
    static let origin = "mkorigin7f3a"
    static let all = [urlPath, urlQuery, field, cookie, page, origin]
}

let markedUrl = "\(origin)/\(Marker.urlPath)?q=\(Marker.urlQuery)"
let markedFields = [FfiField(name: "x-token", value: Marker.field), FfiField(name: "cookie", value: "sid=\(Marker.cookie)")]

/// Every text form of `value` without `dump()`.
func textForms<T>(_ value: T) -> [String] {
    var forms = [String(describing: value), "\(value)", String(reflecting: value), String(describing: [value]),
                 String(reflecting: [value]), String(describing: Optional(value)), String(reflecting: ["k": value])]
    if let v = value as? CustomDebugStringConvertible { forms.append(v.debugDescription) }
    if let v = value as? CustomStringConvertible { forms.append(v.description) }
    if let v = value as? Error { forms.append(v.localizedDescription) }
    return forms
}

func scan<T>(_ name: String, _ value: T) throws {
    for text in textForms(value) {
        for marker in Marker.all {
            try check(!text.contains(marker), "\(name) leaks \(marker)")
        }
    }
}

func dumped<T>(_ value: T) -> String {
    var out = ""
    dump(value, to: &out)
    return out
}

func markedActions() -> [FfiAction] { [
    .sendHttpRequest(request: 1, fields: markedFields, fallback: false, bodyStream: 2),
    .loadDocument(status: 200, fields: markedFields, stream: 3, len: 4),
    .loadNormally(url: markedUrl),
    .storeCookies(cookies: ["sid=\(Marker.cookie)", "b=\(Marker.cookie)"]),
    .interceptHead(intercept: 5, status: 200, fields: markedFields, stream: 6),
    .pageMessage(text: "{\"text\":\"\(Marker.page)\"}"),
] }

func markedResponseHead() -> FfiResponseHead {
    FfiResponseHead(request: 1, status: 200, fields: markedFields, finalUrl: markedUrl, redirected: true,
                    fieldsVisible: true, credentials: .present)
}

func markedConfig() -> FfiEngineConfig {
    var c = config()
    c.rqpAllowlist = ["https://\(Marker.origin).example"]
    c.publicOrigins = ["https://\(Marker.origin).example"]
    c.legacyOrigins = ["https://\(Marker.origin).example"]
    return c
}

private struct Plain { let value: String }

func markerCases() -> [Case] { [
    Case(name: "marker_scan_finds_a_planted_marker", build: .default) {
        // The scan is not empty: a struct without a redacted text leaks.
        try check((try? scan("Plain", Plain(value: Marker.field))) == nil, "the scan missed a marker")
    },
    Case(name: "marker_scan_records_and_enums", build: .default) {
        let request = FfiOpenRequest(url: markedUrl, anonymous: false, networkValid: true, platformFields: markedFields)
        try scan("FfiField", markedFields[0])
        try scan("FfiEngineConfig", markedConfig())
        try scan("FfiOpenRequest", request)
        try scan("FfiResponseHead", markedResponseHead())
        try scan("FfiEvent.httpResponseHead", FfiEvent.httpResponseHead(head: markedResponseHead()))
        for action in markedActions() { try scan("FfiAction", action) }
        try scan("FfiSessionActions", FfiSessionActions(session: FfiSession(id: 1, generation: 0), actions: markedActions()))
        try scan("[FfiAction]", markedActions())
    },
    Case(name: "marker_scan_engine_output", build: .default) {
        let e = try engine()
        let marked = FfiOpenRequest(url: markedUrl, anonymous: false, networkValid: true, platformFields: markedFields)
        _ = try e.open(now: now(), request: marked, partition: bytes(31, 7), varyKey: bytes(32, 1), nonce: nil)
        let out = try e.open(now: now(), request: marked, partition: bytes(32, 7), varyKey: bytes(32, 1), nonce: nil)
        try scan("open actions", out)
        let log = try e.takeLog(max: 64)
        try eq(log.records.count, 1, "records")
        try scan("FfiLogBatch", log)
        try scan("FfiLogRecord", log.records[0])
        try check(String(describing: log).contains(origin), "the origin is in the record: \(log)")
        let request = try requestOf(out.actions).request
        var head = markedResponseHead()
        head.request = request
        try scan("head actions", try e.handle(now: now(1), session: out.session, event: .httpResponseHead(head: head)))
        var bad = config()
        bad.rqpAllowlist = ["http://\(Marker.origin).example/\(Marker.urlPath)"]
        do {
            _ = try FfiEngine(config: bad, abiVersion: ffiAbiVersion(), store: nil)
            throw CheckFailed(description: "a refused origin made an engine")
        } catch let err as FfiEngineError {
            try scan("FfiEngineError.ConfigInvalid", err)
        }
    },
    Case(name: "redacted_text_is_exact", build: .default) {
        let request = FfiOpenRequest(url: markedUrl, anonymous: false, networkValid: true, platformFields: markedFields)
        let actions = markedActions()
        try eq(markedFields[0].description, "FfiField { name_len: 7, value_len: 11 }", "FfiField")
        try eq(markedFields[0].debugDescription, "FfiField { name_len: 7, value_len: 11 }", "FfiField debug")
        try eq("\(request)", "FfiOpenRequest { url_len: 55, anonymous: false, network_valid: true, platform_fields: 2 }",
               "FfiOpenRequest")
        try eq(actions[3].description, "StoreCookies { count: 2 }", "StoreCookies")
        try eq(actions[5].description, "PageMessage { len: 21 }", "PageMessage")
        try eq(actions[2].description, "LoadNormally { url_len: 55 }", "LoadNormally")
        try eq(FfiAction.sessionClosed.description, "SessionClosed", "SessionClosed")
        try eq(markedResponseHead().description,
               "FfiResponseHead { request: 1, status: 200, fields: 2, final_url_len: 55, redirected: true, "
                   + "fields_visible: true, credentials: Present }", "FfiResponseHead")
    },
    Case(name: "dump_shows_the_fields", build: .default) {
        // H-181: the SDK never dumps an FFI value. dump() walks the stored
        // fields (Mirror), not description: these markers are in its text.
        try check(dumped(markedFields[0]).contains(Marker.field), "dump of FfiField")
        try check(dumped(FfiAction.storeCookies(cookies: [Marker.cookie])).contains(Marker.cookie), "dump of StoreCookies")
        try check(String(describing: Mirror(reflecting: markedFields[0]).children.map(\.value)).contains(Marker.field),
                  "Mirror children of FfiField")
    },
] }
