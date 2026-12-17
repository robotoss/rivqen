// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

// The control-plane cases of the lifecycle suite in Swift: the same cases
// as crates/rivqen-ffi/tests/ffi_lifecycle_*.rs (DL-248) and the Kotlin
// suite, through the generated bindings.

import Dispatch
import Foundation

/// DL-272: the host cannot make the engine panic, so this exhaustive
/// `switch` (no `default`) is the host check of `EngineFailed`: a renamed
/// or removed case or field breaks the build of the suite.
func describe(_ e: FfiEngineError) -> String {
    switch e {
    case let .ConfigInvalid(number, op, _, libraryAbi, sdkAbi): "config \(number) \(op) \(libraryAbi) \(sdkAbi)"
    case let .InvalidArgument(number, op): "argument \(number) \(op)"
    case let .RevokeLost(number, op): "revoke lost \(number) \(op)"
    case let .EngineFailed(code, number, op): "failed \(code) \(number) \(op)"
    }
}

let rqAbiVersionBase: UInt32 = 1
let rqAbiLegacyBit: UInt32 = 0x8000_0000

private final class Ids: @unchecked Sendable {
    private let lock = NSLock()
    private var ids = Set<UInt64>()
    private var errors: [String] = []
    func add(_ id: UInt64) -> Bool { lock.withLock { ids.insert(id).inserted } }
    func fail(_ e: Error) { lock.withLock { errors.append("\(e)") } }
    var count: Int { lock.withLock { ids.count } }
    var firstError: String? { lock.withLock { errors.first } }
}

func controlCases() -> [Case] { [
    Case(name: "abi_version_of_the_build", build: .default) {
        try eq(ffiAbiVersion(), rqAbiVersionBase, "ABI")
        try eq(UInt32(RQ_ABI_VERSION_BASE), rqAbiVersionBase, "header base")
    },
    Case(name: "abi_version_of_the_build", build: .legacy) {
        try eq(ffiAbiVersion(), rqAbiVersionBase | rqAbiLegacyBit, "ABI")
        try eq(UInt32(RQ_ABI_LEGACY_BIT), rqAbiLegacyBit, "header legacy bit")
    },
    Case(name: "open_events_close_then_cancel", build: .default) {
        let e = try engine()
        let out = try open(e)
        try eq(out.session, FfiSession(id: 1, generation: 0), "session")
        let (request, _) = try requestOf(out.actions)
        let afterHead = try e.handle(now: now(1), session: out.session, event: head(request))
        try check(afterHead.allSatisfy { if case .scheduleTimer = $0 { true } else { false } }, "\(afterHead)")
        let failed = try e.handle(now: now(1), session: out.session, event: .httpFailed(request: request, kind: .connection))
        try eq(failed.last, .sessionClosed, "last action")
        try check(failed.contains(.loadNormally(url: url)), "\(failed)")
        for event: FfiEvent in [.webViewReady, .httpCompleted(request: request), .tick(deadlineMs: 1 << 40)] {
            try eq(try e.handle(now: now(2), session: out.session, event: event), [], "event after the close")
        }
        try eq(try e.cancel(now: now(3), session: out.session), [], "cancel")
        try eq(try e.cancel(now: now(3), session: out.session), [], "second cancel")
        try eq(try e.takeLog(max: 64).records, [], "log")
    },
    Case(name: "navigation_cancelled_is_cancel", build: .default) {
        let e = try engine()
        let out = try open(e)
        let cancelled = try e.handle(now: now(1), session: out.session, event: .navigationCancelled)
        try check(!cancelled.contains { if case .loadNormally = $0 { true } else { false } }, "FSM-04: \(cancelled)")
        try eq(cancelled.last, .sessionClosed, "last action")
        try eq(try e.cancel(now: now(2), session: out.session), [], "cancel after the cancel")
    },
    Case(name: "reload_gives_the_next_generation", build: .default) {
        let e = try engine()
        let out = try open(e)
        let old = try requestOf(out.actions)
        let reloaded = try e.reload(now: now(1), session: out.session, nonce: bytes(16, 5), networkValid: true)
        try eq(reloaded.session, FfiSession(id: out.session.id, generation: 1), "session")
        let new = try requestOf(reloaded.actions)
        try check(new.request != old.request && new.stream != old.stream, "\(out) / \(reloaded)")
    },
    Case(name: "old_generation_reaches_nothing", build: .default) {
        let e = try engine()
        let out = try open(e)
        let old = try requestOf(out.actions)
        let reloaded = try e.reload(now: now(1), session: out.session, nonce: nil, networkValid: true)
        try eq(try e.handle(now: now(2), session: out.session, event: .httpCompleted(request: old.request)), [], "old handle")
        try eq(try e.cancel(now: now(2), session: out.session), [], "old cancel")
        try eq(try e.reload(now: now(2), session: out.session, nonce: nil, networkValid: true),
               FfiSessionActions(session: out.session, actions: []), "old reload")
        let new = try requestOf(reloaded.actions)
        let failed = try e.handle(now: now(3), session: reloaded.session,
                                  event: .httpFailed(request: new.request, kind: .connection))
        try eq(failed.last, .sessionClosed, "the new generation still runs")
    },
    Case(name: "shutdown_then_use_after_it", build: .default) {
        let e = try engine()
        let out = try open(e)
        try e.shutdown()
        try e.shutdown()
        try eq(try open(e), FfiSessionActions(session: FfiSession(id: 0, generation: 0), actions: [.loadNormally(url: url)]),
               "open after shutdown")
        try eq(try e.handle(now: now(1), session: out.session, event: .webViewReady), [], "handle")
        try eq(try e.cancel(now: now(1), session: out.session), [], "cancel")
        try eq(try e.reload(now: now(1), session: out.session, nonce: nil, networkValid: true),
               FfiSessionActions(session: out.session, actions: []), "reload")
        try eq(try e.onMemoryPressure(now: now(1), level: .critical), [], "pressure")
        try eq(try e.takeLog(max: 64).records, [], "log")
    },
    Case(name: "partition_change_after_store_shutdown", build: .default) {
        try withStore { f in
            try f.store.shutdown()
            do {
                _ = try f.engine.onPartitionChanged(now: now(1), partition: bytes(32, 7))
                throw CheckFailed(description: "missing revoke was not reported")
            } catch let err as FfiEngineError {
                try eq(describe(err), "revoke lost 20 on_partition_changed", "RevokeLost")
            }
        }
        let e = try engine()
        let groups = try e.onPartitionChanged(now: now(1), partition: bytes(32, 7))
        try eq(groups, [FfiSessionActions(session: FfiSession(id: 0, generation: 0), actions: [])], "no store")
    },
    Case(name: "engine_errors_are_typed", build: .default) {
        let sdk = ffiAbiVersion() ^ 0x4000
        do {
            _ = try FfiEngine(config: config(), abiVersion: sdk, store: nil)
            throw CheckFailed(description: "another ABI version made an engine")
        } catch let err as FfiEngineError {
            try eq(describe(err), "config 19 engine_new \(ffiAbiVersion()) \(sdk)", "ConfigInvalid")
        }
        let e = try engine()
        do {
            _ = try e.onPartitionChanged(now: now(), partition: bytes(31, 7))
            throw CheckFailed(description: "a 31-byte partition was taken")
        } catch let err as FfiEngineError {
            try eq(describe(err), "argument 19 on_partition_changed", "InvalidArgument")
        }
        // DL-272: no host path makes the engine panic; the Rust layer covers it.
        try eq(describe(.EngineFailed(code: .internalError, number: 18, op: "open")), "failed internalError 18 open",
               "EngineFailed")
    },
    Case(name: "bad_key_is_a_normal_load_and_a_record", build: .default) {
        let e = try engine()
        let out = try e.open(now: now(), request: request(), partition: bytes(31, 7), varyKey: bytes(32, 1), nonce: nil)
        try eq(out, FfiSessionActions(session: FfiSession(id: 0, generation: 0), actions: [.loadNormally(url: url)]),
               "bad partition")
        let log = try e.takeLog(max: 64)
        try eq(log.records.map(\.kind), [.badKey], "log kinds")
        try eq(log.records[0].origin, origin, "origin only")
    },
    Case(name: "memory_pressure_stops_a_buffering_session", build: .default) {
        let e = try engine()
        let out = try open(e)
        try eq(try e.onMemoryPressure(now: now(1), level: .moderate), [], "moderate")
        let groups = try e.onMemoryPressure(now: now(1), level: .critical)
        try eq(groups.map(\.session), [out.session], "groups")
        try check(groups[0].actions.contains {
            if case .result(_, .memoryBudgetExceeded, _) = $0 { true } else { false }
        }, "\(groups[0])")
    },
    Case(name: "two_threads_share_one_engine", build: .default) {
        let e = try engine()
        let ids = Ids()
        let perThread = 200
        DispatchQueue.concurrentPerform(iterations: 2) { _ in
            do {
                for _ in 0..<perThread {
                    let out = try open(e)
                    try check(ids.add(out.session.id), "id \(out.session.id) given twice")
                    _ = try requestOf(out.actions)
                    try eq(try e.cancel(now: now(1), session: out.session).last, .sessionClosed, "cancel")
                }
            } catch {
                ids.fail(error)
            }
        }
        if let error = ids.firstError { throw CheckFailed(description: error) }
        try eq(ids.count, 2 * perThread, "distinct sessions")
        try eq(try e.takeLog(max: 64).records, [], "log")
    },
] }
