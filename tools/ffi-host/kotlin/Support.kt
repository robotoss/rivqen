// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

// The test runner and the fixtures of the Kotlin host suite (WP-09 S2 T-08).
// The suite calls the generated bindings as the Android SDK will; it never
// edits them (H-178).

import uniffi.rivqen_ffi.FfiAction
import uniffi.rivqen_ffi.FfiCredentials
import uniffi.rivqen_ffi.FfiEngine
import uniffi.rivqen_ffi.FfiEngineConfig
import uniffi.rivqen_ffi.FfiEvent
import uniffi.rivqen_ffi.FfiField
import uniffi.rivqen_ffi.FfiKeyProvider
import uniffi.rivqen_ffi.FfiNow
import uniffi.rivqen_ffi.FfiOpenRequest
import uniffi.rivqen_ffi.FfiOutcome
import uniffi.rivqen_ffi.FfiPresentation
import uniffi.rivqen_ffi.FfiResponseHead
import uniffi.rivqen_ffi.FfiSessionActions
import uniffi.rivqen_ffi.FfiStore
import uniffi.rivqen_ffi.ffiAbiVersion
import uniffi.rivqen_ffi.ffiDefaultEngineConfig
import java.nio.file.Files
import java.nio.file.Path

/** The library builds that a case needs (run.sh runs the suite once per build). */
enum class Build { DEFAULT, LEGACY }

class Case(val name: String, val build: Build, val body: () -> Unit)

class CheckFailed(message: String) : AssertionError(message)

fun check(condition: Boolean, what: () -> String) {
    if (!condition) throw CheckFailed(what())
}

fun <T> eq(actual: T, expected: T, what: String = "value") {
    check(actual == expected) { "$what: expected <$expected>, got <$actual>" }
}

const val ORIGIN = "https://shop.example.com"
const val URL = "https://shop.example.com/catalog"
const val WALL: ULong = 1_800_000_000uL

fun now(monoMs: Long = 0): FfiNow = FfiNow(monoMs.toULong(), WALL)

fun bytes(n: Int, value: Int) = ByteArray(n) { value.toByte() }

fun config(legacy: Boolean = false, presentation: FfiPresentation = FfiPresentation.QUICK): FfiEngineConfig {
    val c = ffiDefaultEngineConfig()
    return if (legacy) {
        c.copy(legacyOrigins = listOf(ORIGIN), legacyPresentation = presentation)
    } else {
        c.copy(rqpAllowlist = listOf(ORIGIN))
    }
}

fun engine(store: FfiStore? = null, legacy: Boolean = false, presentation: FfiPresentation = FfiPresentation.QUICK): FfiEngine =
    FfiEngine(config(legacy, presentation), ffiAbiVersion(), store)

fun request(url: String = URL, fields: List<FfiField> = listOf(FfiField("x-platform", "1"))) =
    FfiOpenRequest(url, false, true, fields)

fun open(engine: FfiEngine, url: String = URL, nonce: ByteArray? = bytes(16, 9)): FfiSessionActions =
    engine.open(now(), request(url), bytes(32, 7), bytes(32, 1), nonce)

/** The one non-fallback request of `actions`: its id and its body stream. */
fun requestOf(actions: List<FfiAction>): Pair<ULong, ULong> {
    val sends = actions.filterIsInstance<FfiAction.SendHttpRequest>().filter { !it.fallback }
    eq(sends.size, 1, "requests in $actions")
    return sends[0].request to sends[0].bodyStream
}

fun head(request: ULong, fields: List<FfiField> = listOf(FfiField("content-type", "text/html"))) =
    FfiEvent.HttpResponseHead(FfiResponseHead(request, 200u, fields, URL, false, true, FfiCredentials.ABSENT))

fun lookupToken(actions: List<FfiAction>): ULong {
    val tokens = actions.filterIsInstance<FfiAction.CacheLookup>()
    eq(tokens.size, 1, "lookups in $actions")
    return tokens[0].token
}

fun sends(actions: List<FfiAction>) = actions.count { it is FfiAction.SendHttpRequest }

fun withoutTimers(actions: List<FfiAction>) = actions.filter { it !is FfiAction.ScheduleTimer }

/** The plain fallback of an RQP session that met a normal page. */
fun plainFallback(actions: List<FfiAction>, url: String = URL) {
    eq(
        actions,
        listOf(
            FfiAction.LoadNormally(url),
            FfiAction.Result(FfiOutcome.Fallback(null), null, null),
            FfiAction.SessionClosed,
        ),
        "plain fallback",
    )
}

/** A key port that records the key names; `fail` makes every call throw it. */
class Keys(private val fail: (() -> Throwable)? = null) : FfiKeyProvider {
    val names = java.util.Collections.synchronizedList(mutableListOf<String>())
    val threads = java.util.Collections.synchronizedSet(mutableSetOf<Thread>())

    private fun enter(name: String) {
        names.add(name)
        threads.add(Thread.currentThread())
        fail?.let { throw it() }
    }

    override fun dataKey(name: String): ByteArray { enter(name); return bytes(32, 5) }
    override fun deleteKey(name: String): Boolean { enter("delete:$name"); return true }
    override fun random(len: UInt): ByteArray {
        enter("random")
        return ByteArray(len.toInt()) { ((it % 251) xor 0x5a).toByte() }
    }
}

/** A store in a new temporary directory, removed by `close`. */
class StoreFixture(
    keys: FfiKeyProvider = Keys(),
    legacy: Boolean = false,
    presentation: FfiPresentation = FfiPresentation.QUICK,
) : AutoCloseable {
    val dir: Path = Files.createTempDirectory("rivqen-ffi-host-kt")
    val store: FfiStore = FfiStore.open(dir.toString(), keys, WALL)
    val engine: FfiEngine = engine(store, legacy, presentation)

    override fun close() {
        runCatching { engine.shutdown() }
        runCatching { store.shutdown() }
        engine.destroy()
        store.destroy()
        dir.toFile().deleteRecursively()
    }
}

/** Runs the cases of `build`. Prints one line per case and returns the failures. */
fun runCases(cases: List<Case>, build: Build): Int {
    var failed = 0
    for (case in cases.filter { it.build == build }) {
        try {
            case.body()
            println("PASS kotlin ${build.name.lowercase()} ${case.name}")
        } catch (t: Throwable) {
            failed++
            println("FAIL kotlin ${build.name.lowercase()} ${case.name}: $t")
        }
    }
    return failed
}
