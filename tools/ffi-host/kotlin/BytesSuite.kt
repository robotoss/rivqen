// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

// The cases that move document bytes through the byte channel (Bytes.kt,
// the JNI functions of T-07). Kept apart from the control-plane cases.

import dev.rivqen.NativeStream
import java.nio.ByteBuffer
import java.util.concurrent.FutureTask
import java.util.concurrent.TimeUnit
import uniffi.rivqen_ffi.FfiAction
import uniffi.rivqen_ffi.FfiEvent
import uniffi.rivqen_ffi.FfiField
import uniffi.rivqen_ffi.FfiLegacyCodes
import uniffi.rivqen_ffi.FfiOutcome
import uniffi.rivqen_ffi.FfiPresentation
import uniffi.rivqen_ffi.FfiSession
import uniffi.rivqen_ffi.ffiDefaultEngineConfig

private val BODY = "<html><head><title>t</title></head><body>${Marker.PAGE}</body></html>".toByteArray()

private val legacyFields = listOf(
    FfiField("content-type", "text/html; charset=utf-8"),
    FfiField("etag", "3e3184cbd12e5294959effe6f2d9985f50f4ea5d"),
    FfiField("template-tag", "3c771bf015df2c410a41a6012804f645b3acc1bc"),
    FfiField("cache-offline", "true"),
    FfiField("template-change", "true"),
    FfiField("set-cookie", "sid=${Marker.COOKIE}"),
)

/** A legacy session up to its request: the session, the request, the body stream, the request fields. */
private data class Started(val session: FfiSession, val request: ULong, val body: ULong, val fields: List<FfiField>)

private fun StoreFixture.startLegacy(cookie: String?): Started {
    val out = engine.open(now(), request(fields = emptyList()), bytes(32, 7), bytes(32, 1), null)
    val token = (out.actions.single() as FfiAction.CacheLookup).token
    store.lookup(token, WALL)
    eq(engine.handle(now(), out.session, FfiEvent.CacheLookupDone(token)), listOf(FfiAction.ReadCookie), "read cookie")
    val sent = engine.handleCookie(now(), out.session, cookie).first() as FfiAction.SendHttpRequest
    return Started(out.session, sent.request, sent.bodyStream, sent.fields)
}

val bytesCases = listOf(
    Case("bytes_invalid_jni_arguments_preserve_input", Build.DEFAULT) {
        engine().use { e ->
            val h = requestOf(open(e).actions).second.toLong()
            NativeStream(e).use { native ->
                val direct = ByteBuffer.allocateDirect(4)
                val bytes = byteArrayOf(42)
                val invalid = Status.INVALID_ARGUMENT to 0L
                eq(unpack(native.writeArray(h, bytes, 0, 1)), Status.OK to 1L, "seed")
                eq(unpack(native.readDirect(h, direct.asReadOnlyBuffer(), 0, 1)), invalid, "read-only")
                eq(unpack(native.readDirect(h, ByteBuffer.allocate(4), 0, 1)), invalid, "heap")
                eq(unpack(native.readDirect(h, direct, 3, 2)), invalid, "range")
                eq(unpack(native.readArray(h, bytes, -1, 1)), invalid, "negative offset")
                eq(unpack(native.readArray(h, null, 0, 1)), invalid, "null array")
                eq(unpack(native.readDirect(h, null, 0, 1)), invalid, "null buffer")
                eq(unpack(native.readDirect(h, direct, 0, 1)), Status.OK to 1L, "preserved")
                eq(direct.get(0).toInt(), 42, "byte")
            }
        }
    },
    Case("bytes_close_waits_for_running_read", Build.DEFAULT) {
        engine().use { e ->
            val h = requestOf(open(e).actions).second.toLong()
            lateinit var native: NativeStream
            val close = FutureTask { native.close() }
            val closer = Thread(close)
            native = NativeStream(e) {
                closer.start()
                val start = System.nanoTime()
                while (!native.waiting(closer)) {
                    check(!close.isDone && System.nanoTime() - start < TimeUnit.SECONDS.toNanos(5))
                    Thread.yield()
                }
            }
            val bytes = byteArrayOf(1)
            eq(unpack(native.writeArray(h, bytes, 0, 1)), Status.OK to 1L, "seed")
            eq(unpack(native.readArray(h, bytes, 0, 1)), Status.OK to 1L, "running read")
            close.get(5, TimeUnit.SECONDS)
            native.close()
            val closed = Status.CLOSED to 0L
            eq(unpack(native.readArray(h, bytes, 0, 1)), closed, "read")
            eq(unpack(native.writeArray(h, bytes, 0, 1)), closed, "write")
            eq(unpack(native.readDirect(h, null, 0, 1)), closed, "direct read")
            eq(unpack(native.writeDirect(h, null, 0, 1)), closed, "direct write")
            eq(unpack(native.available(h)), closed, "available")
            eq(native.close(h), Status.CLOSED, "close handle")
        }
    },
    Case("bytes_body_through_the_input_stream", Build.DEFAULT) {
        engine().use { e ->
            val ch = Channel(e)
            val out = open(e)
            val (request, stream) = requestOf(out.actions)
            e.handle(now(1), out.session, head(request))
            eq(ch.writeDirect(stream, "<p>plain page</p>".toByteArray()), Status.OK to 17L, "write")
            eq(e.handle(now(2), out.session, FfiEvent.HttpBodyAvailable(request)), emptyList(), "body")
            plainFallback(e.handle(now(3), out.session, FfiEvent.HttpCompleted(request)))
            // The input stream went at the end.
            eq(ch.write(stream, byteArrayOf(1)), Status.CLOSED to 0L, "write after the end")
        }
    },
    Case("bytes_full_input_stream_drains_on_body_available", Build.DEFAULT) {
        engine().use { e ->
            val ch = Channel(e)
            val out = open(e)
            val (request, stream) = requestOf(out.actions)
            e.handle(now(1), out.session, head(request))
            val limits = ffiDefaultEngineConfig().limits
            val bound = (limits.prefixBufferBytes + limits.maxChunkBytes).toInt()
            val body = ByteArray(bound + 10) { 'a'.code.toByte() }
            eq(ch.writeDirect(stream, body), Status.OK to bound.toLong(), "first write")
            eq(ch.write(stream, body.copyOfRange(bound, body.size)), Status.PENDING to 0L, "full")
            val drained = e.handle(now(2), out.session, FfiEvent.HttpBodyAvailable(request))
            check(drained.all { it is FfiAction.ScheduleTimer }) { "$drained" }
            eq(ch.write(stream, body.copyOfRange(bound, body.size)), Status.OK to 10L, "after the drain")
            plainFallback(e.handle(now(3), out.session, FfiEvent.HttpCompleted(request)))
        }
    },
    Case("bytes_reload_closes_the_old_input_stream", Build.DEFAULT) {
        engine().use { e ->
            val ch = Channel(e)
            val out = open(e)
            val (_, oldStream) = requestOf(out.actions)
            val reloaded = e.reload(now(1), out.session, null, true)
            val (_, newStream) = requestOf(reloaded.actions)
            eq(ch.write(oldStream, byteArrayOf(1)), Status.CLOSED to 0L, "old stream")
            eq(ch.write(newStream, byteArrayOf(1)), Status.OK to 1L, "new stream")
        }
    },
    Case("bytes_engine_freed_during_read", Build.DEFAULT) {
        val e = engine()
        val native = NativeStream(e)
        val stream = requestOf(open(e).actions).second.toLong()
        val buf = byteArrayOf(1, 2)
        eq(unpack(native.writeArray(stream, buf, 0, 2)), Status.OK to 2L, "seed")
        eq(unpack(native.readArray(stream, buf, 0, 1)), Status.OK to 1L, "first byte")
        e.destroy()
        eq(unpack(native.readArray(stream, buf, 1, 1)), Status.CLOSED to 0L, "read after release")
        eq(unpack(native.available(stream)), Status.CLOSED to 0L, "available")
        eq(native.close(stream), Status.CLOSED, "close")
        native.close()
    },
    Case("bytes_shutdown_closes_every_stream", Build.DEFAULT) {
        val e = engine()
        val ch = Channel(e)
        val (_, stream) = requestOf(open(e).actions)
        e.shutdown()
        eq(ch.write(stream, byteArrayOf(1)), Status.CLOSED to 0L, "write after shutdown")
        e.destroy()
    },
    Case("legacy_quick_document_and_cookie_markers", Build.LEGACY) {
        StoreFixture(legacy = true).use { f ->
            val ch = Channel(f.engine)
            val start = f.startLegacy("sid=${Marker.COOKIE}")
            eq(start.fields, listOf(FfiField("accept-diff", "true"), FfiField("cookie", "sid=${Marker.COOKIE}")), "fields")
            val sent = FfiAction.SendHttpRequest(start.request, start.fields, false, start.body)
            scan("legacy SendHttpRequest", sent)
            val head = withoutTimers(
                f.engine.handle(now(), start.session, FfiEvent.HttpResponseHead(
                    uniffi.rivqen_ffi.FfiResponseHead(start.request, 200u.toUShort(), legacyFields, URL, false, true,
                        uniffi.rivqen_ffi.FfiCredentials.ABSENT))),
            )
            eq(head, listOf(FfiAction.StoreCookies(listOf("sid=${Marker.COOKIE}"))), "cookies")
            scan("legacy StoreCookies", head)
            eq(ch.write(start.body, BODY), Status.OK to BODY.size.toLong(), "write")
            eq(f.engine.handle(now(), start.session, FfiEvent.HttpBodyAvailable(start.request)), emptyList(), "body")
            val end = withoutTimers(f.engine.handle(now(), start.session, FfiEvent.HttpCompleted(start.request)))
            val result = end.single() as FfiAction.Result
            eq(result.outcome, FfiOutcome.FirstLoad, "outcome")
            check(result.legacy is FfiLegacyCodes) { "$result" }
            val ready = withoutTimers(f.engine.handle(now(), start.session, FfiEvent.WebViewReady))
            val doc = ready.single() as FfiAction.LoadDocument
            eq(doc.len, BODY.size.toULong(), "len")
            scan("legacy LoadDocument", doc)
            eq(ch.available(doc.stream), Status.OK to BODY.size.toLong(), "available")
            val (read, status, last) = ch.readAll(doc.stream, chunk = 7, direct = false)
            check(read.contentEquals(BODY)) { "document bytes differ" }
            eq(status to last, Status.END to 0L, "end")
            val message = withoutTimers(f.engine.handle(now(), start.session, FfiEvent.PageMessageRequest))
            val page = message.single() as FfiAction.PageMessage
            check("\"srcCode\"" in page.text) { "no srcCode" }
            scan("legacy PageMessage", page)
            eq(f.engine.cancel(now(), start.session).last(), FfiAction.SessionClosed, "cancel")
            eq(ch.close(doc.stream), Status.OK, "close")
            eq(ch.close(doc.stream), Status.CLOSED, "second close")
            eq(f.engine.takeLog(64u).records, emptyList(), "log")
        }
    },
    Case("legacy_cancel_fails_an_open_intercept_answer", Build.LEGACY) {
        val f = StoreFixture(legacy = true, presentation = FfiPresentation.STANDARD)
        f.use {
            val ch = Channel(f.engine)
            val start = f.startLegacy(null)
            f.engine.handle(now(), start.session, FfiEvent.HttpResponseHead(
                uniffi.rivqen_ffi.FfiResponseHead(start.request, 200u.toUShort(), legacyFields, URL, false, true,
                    uniffi.rivqen_ffi.FfiCredentials.ABSENT)))
            eq(ch.write(start.body, BODY.copyOfRange(0, 20)), Status.OK to 20L, "half")
            f.engine.handle(now(), start.session, FfiEvent.HttpBodyAvailable(start.request))
            eq(withoutTimers(f.engine.handle(now(), start.session, FfiEvent.WebViewReady)), listOf(FfiAction.LoadNormally(URL)), "ready")
            val answer = withoutTimers(f.engine.handle(now(), start.session, FfiEvent.Intercept(9uL)))
            val head = answer.first() as FfiAction.InterceptHead
            scan("legacy InterceptHead", head)
            val cancelled = f.engine.cancel(now(), start.session)
            check(FfiAction.InterceptEnd(9uL, false) in cancelled) { "$cancelled" }
            val (_, status, number) = ch.readAll(head.stream)
            // An error is never END (ADR-009 item 5): TRANSPORT_DISCONNECTED is 12.
            eq(status to number, Status.FAILED to 12L, "failed")
            eq(ch.close(head.stream), Status.OK, "close")
        }
    },
)
