// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

// The smoke test of DL-248 (WP-09 S3 T-02). One source for ART (app_process on
// an Android device, tools/ffi-android/device.sh) and for the host JVM
// (tools/ffi-android/lib/host-smoke.sh). It calls the generated bindings as the
// Android SDK will, and never edits them (H-178).
//
//   RivqenSmokeKt --lib <librivqen_ffi.so> --work <empty run directory>
//                 --page <page.html> --sha256 <hex of the page>
//
// Output: one JSON line per check, then one line {"check":"summary",...}.
// Exit 0 when every check passed, 1 when a check failed, 2 for a usage error.

import dev.rivqen.NativeStream
import java.io.File
import java.nio.ByteBuffer
import java.security.MessageDigest
import java.security.SecureRandom
import kotlin.system.exitProcess
import uniffi.rivqen_ffi.FfiAction
import uniffi.rivqen_ffi.FfiCommitOutcome
import uniffi.rivqen_ffi.FfiCredentials
import uniffi.rivqen_ffi.FfiEngine
import uniffi.rivqen_ffi.FfiEvent
import uniffi.rivqen_ffi.FfiField
import uniffi.rivqen_ffi.FfiKeyException
import uniffi.rivqen_ffi.FfiKeyProvider
import uniffi.rivqen_ffi.FfiNow
import uniffi.rivqen_ffi.FfiOpenRequest
import uniffi.rivqen_ffi.FfiPresentation
import uniffi.rivqen_ffi.FfiResponseHead
import uniffi.rivqen_ffi.FfiSession
import uniffi.rivqen_ffi.FfiStore
import uniffi.rivqen_ffi.ffiAbiVersion
import uniffi.rivqen_ffi.ffiDefaultEngineConfig

const val ORIGIN = "https://shop.example.com"
const val URL = "https://shop.example.com/catalog"
const val WALL: ULong = 1_800_000_000uL

/** The ABI version of a build with the feature `legacy` (RQ_ABI_VERSION_BASE | RQ_ABI_LEGACY_BIT). */
const val LEGACY_ABI: UInt = 0x8000_0001u

/** Status values of the byte channel (rivqen_stream.h, FFI §8.3). */
object Status {
    const val OK = 0
    const val END = 1
    const val PENDING = 2
    const val CLOSED = -1
}

/** The signed C status (high word) and the out value (low word) of a JNI result. */
fun unpack(word: Long): Pair<Int, Long> = (word shr 32).toInt() to (word and 0xffff_ffffL)

fun hex(bytes: ByteArray): String = bytes.joinToString("") { "%02x".format(it.toInt() and 0xff) }

fun sha256(bytes: ByteArray): String = hex(MessageDigest.getInstance("SHA-256").digest(bytes))

/** A JSON string literal: quotes, backslashes and control characters escaped. */
fun jsonString(text: String): String {
    val out = StringBuilder("\"")
    for (c in text) {
        when {
            c == '"' -> out.append("\\\"")
            c == '\\' -> out.append("\\\\")
            c < ' ' -> out.append("\\u%04x".format(c.code))
            else -> out.append(c)
        }
    }
    return out.append('"').toString()
}

/** One check: prints its JSON line and keeps the count. */
class Report {
    var passed = 0
        private set
    var failed = 0
        private set

    fun line(name: String, ok: Boolean, detail: String) {
        if (ok) passed++ else failed++
        println("{\"check\":${jsonString(name)},\"ok\":$ok,\"detail\":${jsonString(detail)}}")
    }

    /** Runs `body`; a throwable is a failed check with its class name and message. */
    fun check(name: String, body: () -> Pair<Boolean, String>) {
        val (ok, detail) = try {
            body()
        } catch (t: Throwable) {
            false to "${t.javaClass.name}: ${t.message}"
        }
        line(name, ok, detail)
    }
}

/**
 * The key port of the smoke test: one file of 32 random bytes per key name in
 * `dir` (the run directory), so nothing outside the run directory is written.
 */
class DirKeys(private val dir: File) : FfiKeyProvider {
    private val random = SecureRandom()

    private fun file(name: String): File {
        // Invariant: the store gives names of the form p-<hex>; any other
        // character could leave the directory, so it is refused.
        if (name.isEmpty() || !name.all { it.isLetterOrDigit() || it == '-' }) throw FfiKeyException.Unavailable()
        return File(dir, name)
    }

    @Synchronized
    override fun dataKey(name: String): ByteArray {
        val f = file(name)
        if (!f.exists()) {
            val key = ByteArray(32).also { random.nextBytes(it) }
            f.writeBytes(key)
        }
        val key = f.readBytes()
        if (key.size != 32) throw FfiKeyException.Unavailable()
        return key
    }

    @Synchronized
    override fun deleteKey(name: String): Boolean = file(name).delete()

    override fun random(len: UInt): ByteArray = ByteArray(len.toInt()).also { random.nextBytes(it) }
}

/** What one navigation gave. */
class Navigation(val session: FfiSession) {
    val actions = mutableListOf<FfiAction>()
    val requestFields = mutableListOf<List<FfiField>>()
    val commits = mutableListOf<FfiCommitOutcome>()
    var document: FfiAction.LoadDocument? = null
}

/** The legacy page head of the served fixture (the etag and template tag of the legacy fixtures). */
fun pageFields(): List<FfiField> = listOf(
    FfiField("content-type", "text/html; charset=utf-8"),
    FfiField("etag", "3e3184cbd12e5294959effe6f2d9985f50f4ea5d"),
    FfiField("template-tag", "3c771bf015df2c410a41a6012804f645b3acc1bc"),
    FfiField("cache-offline", "true"),
    FfiField("template-change", "true"),
)

/**
 * Drives one navigation: answers each action as the SDK does. The main itself
 * is the server: each request gets the fixture page through the byte channel
 * (JNI `writeDirect`) and the events `HttpResponseHead`, `HttpBodyAvailable`
 * and `HttpCompleted`. When the network part is done, the web view is ready.
 */
internal class Driver(private val engine: FfiEngine, private val store: FfiStore, private val page: ByteArray) {
    private val native = NativeStream(engine)
    private var clock = 1L

    private fun now(): FfiNow = FfiNow((clock++).toULong(), WALL)

    fun navigate(partition: Byte): Navigation {
        val request = FfiOpenRequest(URL, false, true, emptyList())
        val out = engine.open(now(), request, ByteArray(32) { partition }, ByteArray(32) { 1 }, null)
        val nav = Navigation(out.session)
        val queue = ArrayDeque(out.actions)
        var ready = false
        var steps = 0
        while (true) {
            // Invariant: one navigation of the smoke test needs far fewer
            // steps; a loop that does not end is a failure, not a hang.
            check(++steps < 1000) { "navigation does not end: ${nav.actions.size} actions" }
            val action = queue.removeFirstOrNull()
            if (action == null) {
                if (ready || nav.document != null) break
                ready = true
                queue.addAll(engine.handle(now(), out.session, FfiEvent.WebViewReady))
                continue
            }
            nav.actions.add(action)
            when (action) {
                is FfiAction.CacheLookup -> {
                    store.lookup(action.token, WALL)
                    queue.addAll(engine.handle(now(), out.session, FfiEvent.CacheLookupDone(action.token)))
                }
                is FfiAction.ReadCookie -> queue.addAll(engine.handleCookie(now(), out.session, null))
                is FfiAction.SendHttpRequest -> {
                    nav.requestFields.add(action.fields)
                    queue.addAll(serve(out.session, action))
                }
                is FfiAction.CommitCache -> nav.commits.add(store.commit(action.token))
                is FfiAction.LoadDocument -> nav.document = action
                else -> Unit
            }
        }
        return nav
    }

    private fun serve(session: FfiSession, send: FfiAction.SendHttpRequest): List<FfiAction> {
        val out = mutableListOf<FfiAction>()
        val head = FfiResponseHead(send.request, 200u, pageFields(), URL, false, true, FfiCredentials.ABSENT)
        out += engine.handle(now(), session, FfiEvent.HttpResponseHead(head))
        val buf = ByteBuffer.allocateDirect(page.size).put(page)
        var offset = 0
        var pending = 0
        while (offset < page.size) {
            val (status, n) = unpack(native.writeDirect(send.bodyStream.toLong(), buf, offset, page.size - offset))
            when (status) {
                Status.OK -> offset += n.toInt()
                // Full: the engine drains the stream on HttpBodyAvailable (FFI §10.2 rule 4).
                Status.PENDING -> check(++pending < 1000) { "the input stream stays full" }
                // The session no longer reads this request (for example a quick cached answer).
                else -> return out
            }
            out += engine.handle(now(), session, FfiEvent.HttpBodyAvailable(send.request))
        }
        out += engine.handle(now(), session, FfiEvent.HttpCompleted(send.request))
        return out
    }

    fun close() = native.close()
}

/** Reads `stream` to its end through the JNI direct buffer path: the bytes and the last status. */
internal fun readDirect(native: NativeStream, stream: ULong, chunk: Int = 64): Pair<ByteArray, Int> {
    val out = java.io.ByteArrayOutputStream()
    val buf = ByteBuffer.allocateDirect(chunk)
    while (true) {
        val (status, n) = unpack(native.readDirect(stream.toLong(), buf, 0, chunk))
        if (status != Status.OK) return out.toByteArray() to status
        val bytes = ByteArray(n.toInt())
        // A relative get on a duplicate: the absolute bulk get (Java 13) is not in every ART version.
        buf.duplicate().apply { clear() }.get(bytes)
        out.write(bytes)
    }
}

fun usage(message: String): Nothing {
    System.err.println("usage: RivqenSmokeKt --lib <so> --work <dir> --page <file> --sha256 <hex>: $message")
    exitProcess(2)
}

fun main(argv: Array<String>) {
    val args = HashMap<String, String>()
    var i = 0
    while (i < argv.size) {
        val key = argv[i]
        if (!key.startsWith("--") || i + 1 >= argv.size) usage("bad argument '$key'")
        args[key.removePrefix("--")] = argv[i + 1]
        i += 2
    }
    val lib = File(args["lib"] ?: usage("--lib is required")).absoluteFile
    val work = File(args["work"] ?: usage("--work is required")).absoluteFile
    val pageFile = File(args["page"] ?: usage("--page is required"))
    val expected = (args["sha256"] ?: usage("--sha256 is required")).lowercase()
    if (!work.isDirectory || (work.list()?.isNotEmpty() != false)) usage("--work must be an empty directory")

    val report = Report()
    val page = pageFile.readBytes()
    report.check("page_sha256") { (sha256(page) == expected) to "served page ${page.size} bytes" }

    // 1. Load the library: the JNI functions need it in this class loader;
    //    the UniFFI bindings load the same file through JNA.
    report.check("load_library") {
        System.load(lib.path)
        System.setProperty("uniffi.component.rivqen_ffi.libraryOverride", lib.path)
        true to lib.name
    }
    // 2. The ABI version of the build (the kit carries the legacy build).
    report.check("abi_version") {
        val v = ffiAbiVersion()
        (v == LEGACY_ABI) to "0x%08x".format(v.toInt())
    }

    // 3. A store with a key port in the run directory.
    val keys = File(work, "keys").apply { mkdirs() }
    val storeDir = File(work, "store").apply { mkdirs() }
    val store = try {
        FfiStore.open(storeDir.path, DirKeys(keys), WALL)
    } catch (t: Throwable) {
        report.line("store_open", false, "${t.javaClass.name}: ${t.message}")
        finish(report)
    }
    report.line("store_open", true, "run directory")
    val config = ffiDefaultEngineConfig().copy(
        legacyOrigins = listOf(ORIGIN),
        legacyPresentation = FfiPresentation.QUICK,
    )
    val engine = FfiEngine(config, ffiAbiVersion(), store)
    val driver = Driver(engine, store, page)

    // 4. The first visit fills the store; the second visit is the stored navigation.
    report.check("first_navigation_stores_the_page") {
        val nav = driver.navigate(7)
        engine.cancel(FfiNow(100u, WALL), nav.session)
        val doc = nav.document
        if (doc != null) NativeStream(engine).use { it.close(doc.stream.toLong()) }
        (nav.commits == listOf(FfiCommitOutcome.APPLIED)) to "commits ${nav.commits}, document ${doc != null}"
    }
    lateinit var stored: Navigation
    report.check("stored_navigation") {
        stored = driver.navigate(7)
        val names = stored.requestFields.flatten().map { it.name.lowercase() }
        val doc = stored.document
        // A navigation that found the stored page sends its etag and template tag.
        val usedStore = "if-none-match" in names || "template-tag" in names
        (doc != null && usedStore) to "request fields $names, document ${doc?.len}"
    }

    // 5. The document through the byte channel, by JNI direct buffer, compared with the page.
    report.check("document_sha256_jni_direct") {
        val doc = stored.document ?: return@check false to "no document"
        NativeStream(engine).use { native ->
            val (bytes, status) = readDirect(native, doc.stream)
            val closed = native.close(doc.stream.toLong())
            val ok = status == Status.END && sha256(bytes) == expected && bytes.size.toULong() == doc.len && closed == Status.OK
            ok to "status $status, ${bytes.size} bytes, sha256 ${sha256(bytes)}, close $closed"
        }
    }
    engine.cancel(FfiNow(200u, WALL), stored.session)

    // 6. The same document through the C ABI (rq_stream_read) with the
    //    registry address of the UniFFI channel object, called through JNA.
    report.check("document_sha256_uniffi_channel_c_abi") {
        val nav = driver.navigate(7)
        val doc = nav.document ?: return@check false to "no document in ${nav.actions.size} actions"
        val (bytes, status) = CAbi.readAll(engine, lib, doc.stream)
        engine.cancel(FfiNow(300u, WALL), nav.session)
        val ok = status == Status.END && sha256(bytes) == expected
        ok to "status $status, ${bytes.size} bytes, sha256 ${sha256(bytes)}"
    }

    // 7. H-183: release the engine while a stream is read; the reader gets CLOSED.
    report.check("engine_release_during_read_gives_closed") {
        val nav = driver.navigate(7)
        val doc = nav.document ?: return@check false to "no document"
        val native = NativeStream(engine)
        val buf = ByteBuffer.allocateDirect(8)
        val first = unpack(native.readDirect(doc.stream.toLong(), buf, 0, 8))
        driver.close()
        engine.destroy()
        val after = unpack(native.readDirect(doc.stream.toLong(), buf, 0, 8))
        val available = unpack(native.available(doc.stream.toLong()))
        val close = native.close(doc.stream.toLong())
        native.close()
        val ok = first.first == Status.OK && after == (Status.CLOSED to 0L) &&
            available == (Status.CLOSED to 0L) && close == Status.CLOSED
        ok to "first $first, read after release $after, available $available, close $close"
    }

    report.check("store_shutdown") {
        store.shutdown()
        store.destroy()
        true to "closed"
    }
    finish(report)
}

fun finish(report: Report): Nothing {
    val ok = report.failed == 0
    println("{\"check\":\"summary\",\"ok\":$ok,\"passed\":${report.passed},\"failed\":${report.failed}}")
    System.out.flush()
    exitProcess(if (ok) 0 else 1)
}
