// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

// The control-plane cases of the lifecycle suite on the host JVM: the same
// cases as crates/rivqen-ffi/tests/ffi_lifecycle_*.rs and
// ffi_control_engine.rs (DL-248), through the generated bindings.

import uniffi.rivqen_ffi.FfiAction
import uniffi.rivqen_ffi.FfiEngine
import uniffi.rivqen_ffi.FfiEngineException
import uniffi.rivqen_ffi.FfiErrorCode
import uniffi.rivqen_ffi.FfiEvent
import uniffi.rivqen_ffi.FfiHttpFailureKind
import uniffi.rivqen_ffi.FfiLogKind
import uniffi.rivqen_ffi.FfiPressureLevel
import uniffi.rivqen_ffi.FfiSession
import uniffi.rivqen_ffi.FfiSessionActions
import uniffi.rivqen_ffi.ffiAbiVersion
import java.util.concurrent.CyclicBarrier

/**
 * DL-272: the host cannot make the engine panic, so this exhaustive `when`
 * (no `else`) is the host check of `EngineFailed`: a renamed or removed
 * variant or field breaks the build of the suite.
 */
fun describe(e: FfiEngineException): String = when (e) {
    is FfiEngineException.ConfigInvalid -> "config ${e.number} ${e.op} ${e.libraryAbi} ${e.sdkAbi}"
    is FfiEngineException.InvalidArgument -> "argument ${e.number} ${e.op}"
    is FfiEngineException.RevokeLost -> "revoke lost ${e.number} ${e.op}"
    is FfiEngineException.EngineFailed -> "failed ${e.code} ${e.number} ${e.op}"
}

private fun failedHttp(engine: FfiEngine, session: FfiSession, request: ULong) =
    engine.handle(now(1), session, FfiEvent.HttpFailed(request, FfiHttpFailureKind.CONNECTION))

val controlCases = listOf(
    Case("open_events_close_then_cancel", Build.DEFAULT) {
        engine().use { e ->
            val out = open(e)
            eq(out.session, FfiSession(1uL, 0u), "session")
            val (request, _) = requestOf(out.actions)
            val afterHead = e.handle(now(1), out.session, head(request))
            check(afterHead.all { it is FfiAction.ScheduleTimer }) { "$afterHead" }
            val failed = failedHttp(e, out.session, request)
            eq(failed.last(), FfiAction.SessionClosed, "last action")
            check(FfiAction.LoadNormally(URL) in failed) { "$failed" }
            for (event in listOf(FfiEvent.WebViewReady, FfiEvent.HttpCompleted(request), FfiEvent.Tick(1uL shl 40))) {
                eq(e.handle(now(2), out.session, event), emptyList(), "event after the close")
            }
            eq(e.cancel(now(3), out.session), emptyList(), "cancel")
            eq(e.cancel(now(3), out.session), emptyList(), "second cancel")
            eq(e.takeLog(64u).records, emptyList(), "log")
        }
    },
    Case("navigation_cancelled_is_cancel", Build.DEFAULT) {
        engine().use { e ->
            val out = open(e)
            val cancelled = e.handle(now(1), out.session, FfiEvent.NavigationCancelled)
            check(cancelled.none { it is FfiAction.LoadNormally }) { "FSM-04: $cancelled" }
            eq(cancelled.last(), FfiAction.SessionClosed, "last action")
            eq(e.cancel(now(2), out.session), emptyList(), "cancel after the cancel")
        }
    },
    Case("reload_gives_the_next_generation", Build.DEFAULT) {
        engine().use { e ->
            val out = open(e)
            val (oldRequest, oldStream) = requestOf(out.actions)
            val reloaded = e.reload(now(1), out.session, bytes(16, 5), true)
            eq(reloaded.session, FfiSession(out.session.id, 1u), "session")
            val (newRequest, newStream) = requestOf(reloaded.actions)
            check(newRequest != oldRequest && newStream != oldStream) { "$out / $reloaded" }
        }
    },
    Case("old_generation_reaches_nothing", Build.DEFAULT) {
        engine().use { e ->
            val out = open(e)
            val (oldRequest, _) = requestOf(out.actions)
            val reloaded = e.reload(now(1), out.session, null, true)
            eq(e.handle(now(2), out.session, FfiEvent.HttpCompleted(oldRequest)), emptyList(), "old handle")
            eq(e.cancel(now(2), out.session), emptyList(), "old cancel")
            eq(e.reload(now(2), out.session, null, true), FfiSessionActions(out.session, emptyList()), "old reload")
            val (newRequest, _) = requestOf(reloaded.actions)
            val failed = failedHttp(e, reloaded.session, newRequest)
            eq(failed.last(), FfiAction.SessionClosed, "the new generation still runs")
        }
    },
    Case("shutdown_then_use_after_it", Build.DEFAULT) {
        val e = engine()
        val out = open(e)
        e.shutdown()
        e.shutdown()
        val after = open(e)
        eq(after, FfiSessionActions(FfiSession(0uL, 0u), listOf(FfiAction.LoadNormally(URL))), "open after shutdown")
        eq(e.handle(now(1), out.session, FfiEvent.WebViewReady), emptyList(), "handle")
        eq(e.cancel(now(1), out.session), emptyList(), "cancel")
        eq(e.reload(now(1), out.session, null, true), FfiSessionActions(out.session, emptyList()), "reload")
        eq(e.onMemoryPressure(now(1), FfiPressureLevel.CRITICAL), emptyList(), "pressure")
        eq(e.takeLog(64u).records, emptyList(), "log")
        e.destroy()
    },
    Case("partition_change_after_store_shutdown", Build.DEFAULT) {
        StoreFixture().use { f ->
            f.store.shutdown()
            try {
                f.engine.onPartitionChanged(now(1), bytes(32, 7))
                error("missing revoke was not reported")
            } catch (e: FfiEngineException.RevokeLost) {
                eq(describe(e), "revoke lost 20 on_partition_changed", "RevokeLost")
            }
        }
        engine().use { e ->
            val groups = e.onPartitionChanged(now(1), bytes(32, 7))
            eq(groups, listOf(FfiSessionActions(FfiSession(0uL, 0u), emptyList())), "no store")
        }
    },
    Case("engine_errors_are_typed", Build.DEFAULT) {
        // ConfigInvalid with both ABI numbers.
        val sdk = ffiAbiVersion() xor 0x4000u
        try {
            FfiEngine(config(), sdk, null).destroy()
            throw CheckFailed("another ABI version made an engine")
        } catch (err: FfiEngineException.ConfigInvalid) {
            eq(describe(err), "config 19 engine_new ${ffiAbiVersion()} $sdk", "ConfigInvalid")
        }
        engine().use { e ->
            try {
                e.onPartitionChanged(now(), bytes(31, 7))
                throw CheckFailed("a 31-byte partition was taken")
            } catch (err: FfiEngineException.InvalidArgument) {
                eq(describe(err), "argument 19 on_partition_changed", "InvalidArgument")
            }
        }
        // DL-272: no host path makes the engine panic; the Rust layer
        // (ffi_lifecycle_panic_*) covers it. The text form of the variant:
        val failed = FfiEngineException.EngineFailed(FfiErrorCode.INTERNAL_ERROR, 18u, "open")
        eq(describe(failed), "failed INTERNAL_ERROR 18 open", "EngineFailed")
        eq(failed.message, "code=INTERNAL_ERROR, number=18, op=open", "EngineFailed message")
    },
    Case("bad_key_is_a_normal_load_and_a_record", Build.DEFAULT) {
        engine().use { e ->
            val out = e.open(now(), request(), bytes(31, 7), bytes(32, 1), null)
            eq(out, FfiSessionActions(FfiSession(0uL, 0u), listOf(FfiAction.LoadNormally(URL))), "bad partition")
            val log = e.takeLog(64u)
            eq(log.records.map { it.kind }, listOf(FfiLogKind.BAD_KEY), "log kinds")
            eq(log.records[0].origin, ORIGIN, "origin only")
        }
    },
    Case("memory_pressure_stops_a_buffering_session", Build.DEFAULT) {
        engine().use { e ->
            val out = open(e)
            eq(e.onMemoryPressure(now(1), FfiPressureLevel.MODERATE), emptyList(), "moderate")
            val groups = e.onMemoryPressure(now(1), FfiPressureLevel.CRITICAL)
            eq(groups.map { it.session }, listOf(out.session), "groups")
            check(groups[0].actions.any { it is FfiAction.Result && it.error == FfiErrorCode.MEMORY_BUDGET_EXCEEDED }) {
                "${groups[0]}"
            }
        }
    },
    Case("two_threads_share_one_engine", Build.DEFAULT) {
        engine().use { e ->
            val perThread = 200
            val barrier = CyclicBarrier(2)
            val ids = java.util.concurrent.ConcurrentHashMap.newKeySet<ULong>()
            val errors = java.util.concurrent.ConcurrentLinkedQueue<Throwable>()
            val threads = (0 until 2).map {
                Thread {
                    try {
                        barrier.await()
                        repeat(perThread) {
                            val out = open(e)
                            check(ids.add(out.session.id)) { "id ${out.session.id} given twice" }
                            requestOf(out.actions)
                            eq(e.cancel(now(1), out.session).last(), FfiAction.SessionClosed, "cancel")
                        }
                    } catch (t: Throwable) {
                        errors.add(t)
                    }
                }.apply { start() }
            }
            threads.forEach { it.join() }
            errors.peek()?.let { throw it }
            eq(ids.size, 2 * perThread, "distinct sessions")
            eq(e.takeLog(64u).records, emptyList(), "log")
        }
    },
)

/** The header constants RQ_ABI_VERSION_BASE and RQ_ABI_LEGACY_BIT (T-07). */
const val RQ_ABI_VERSION_BASE = 1u
const val RQ_ABI_LEGACY_BIT = 0x8000_0000u

val abiCases = listOf(
    Case("abi_version_of_the_build", Build.DEFAULT) { eq(ffiAbiVersion(), RQ_ABI_VERSION_BASE, "ABI") },
    Case("abi_version_of_the_build", Build.LEGACY) {
        eq(ffiAbiVersion(), RQ_ABI_VERSION_BASE or RQ_ABI_LEGACY_BIT, "ABI")
    },
)
