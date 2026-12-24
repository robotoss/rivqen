// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

package dev.rivqen.spikes.ffi

import java.io.File
import java.nio.ByteBuffer
import kotlin.system.exitProcess
import uniffi.ffi_bench.openSink
import uniffi.ffi_bench.openStream

/*
 * JVM harness CLI (run.sh starts one JVM per case, so the peak RSS of a case is its own):
 *   --lib <libffi_bench.dylib> --selfcheck
 *   --lib <libffi_bench.dylib> --versions <out.json>
 *   --lib <libffi_bench.dylib> --path <id> [--direction read|write] --size N --chunk N --warmup N
 *         --docs N --out <case.json>
 * Exit 0 on success; 1 when a check fails (also a SHA-256 mismatch); 2 for a usage error.
 */

private fun args(argv: Array<String>): Map<String, String> {
    val m = HashMap<String, String>()
    var i = 0
    while (i < argv.size) {
        val k = argv[i]
        if (!k.startsWith("--")) throw IllegalArgumentException("unexpected $k")
        if (k == "--selfcheck") {
            m["selfcheck"] = "1"
            i++
            continue
        }
        if (i + 1 >= argv.size) throw IllegalArgumentException("$k needs a value")
        m[k.removePrefix("--")] = argv[i + 1]
        i += 2
    }
    return m
}

private fun check(ok: Boolean, what: String) {
    if (!ok) throw BenchFailure("self-check: $what")
}

/** Error paths of the JNI and UniFFI paths, and the percentile helper. */
private fun selfCheck() {
    val array = ByteArray(16)
    val direct = ByteBuffer.allocateDirect(16)
    // Null (0), negative and unknown handles.
    for (h in longArrayOf(0L, -1L, 0x7fff_ffffL)) {
        check(NativeBench.readArray(h, array) == NativeBench.E_HANDLE, "readArray bad handle $h")
        check(NativeBench.readDirect(h, direct) == NativeBench.E_HANDLE, "readDirect bad handle $h")
        check(NativeBench.readDirectRaw(h, direct) == NativeBench.E_HANDLE, "readDirectRaw bad handle $h")
        check(NativeBench.close(h) == NativeBench.E_HANDLE, "close bad handle $h")
        check(NativeBench.copied(h) == NativeBench.E_HANDLE.toLong(), "copied bad handle $h")
    }
    // Bad open arguments.
    check(NativeBench.open(1, 0) == 0L, "open chunk 0")
    check(NativeBench.open(1, 65_537) == 0L, "open chunk 65537")
    check(NativeBench.open(-1, 16) == 0L, "open negative size")
    check(NativeBench.open(1, -1) == 0L, "open negative chunk")
    check(NativeBench.sha256(-1) == null, "sha256 negative size")
    // Close twice; read after close.
    val h = NativeBench.open(10, 4)
    check(h != 0L, "open")
    // A heap buffer has no address: a JNI error, and the stream does not move.
    check(NativeBench.readDirect(h, ByteBuffer.allocate(16)) == NativeBench.E_JNI, "heap buffer")
    // Review L-1: a read-only direct buffer is refused by the wrapper and by the JNI function,
    // nothing is written, and the stream does not move.
    val readOnly = ByteBuffer.allocateDirect(16).asReadOnlyBuffer()
    check(NativeBench.readDirect(h, readOnly) == NativeBench.E_ARG, "read-only buffer (wrapper)")
    check(NativeBench.readDirectRaw(h, readOnly) == NativeBench.E_ARG, "read-only buffer (JNI)")
    check(readOnly.get(0) == 0.toByte(), "read-only buffer not written")
    check(
        NativeBench.readDirectRaw(h, ByteBuffer.allocate(16).asReadOnlyBuffer()) == NativeBench.E_ARG,
        "read-only heap buffer (JNI)",
    )
    // A null buffer (Kotlin cannot pass one; reflection can, as any JNI caller can).
    val raw = NativeBench::class.java.getMethod(
        "readDirectRaw",
        Long::class.javaPrimitiveType,
        ByteBuffer::class.java,
    )
    check(raw.invoke(null, h, null) == NativeBench.E_NULL, "null buffer (JNI)")
    check(NativeBench.readArray(h, ByteArray(0)) == NativeBench.E_ARG, "empty array")
    check(NativeBench.readArray(h, array) == 4, "first read")
    check(array.copyOf(4).contentEquals(byteArrayOf(7, 38, 69, 100)), "first bytes")
    check(NativeBench.readDirect(h, direct) == 4, "direct read")
    check(direct.get(0) == 131.toByte(), "direct byte 4")
    check(NativeBench.readArray(h, array) == 2, "short last chunk")
    check(NativeBench.readArray(h, array) == 0, "end")
    check(NativeBench.readArray(h, array) == 0, "end again")
    check(NativeBench.copied(h) == 10L, "copied")
    check(NativeBench.close(h) == 0, "close")
    check(NativeBench.close(h) == NativeBench.E_HANDLE, "close twice")
    check(NativeBench.readArray(h, array) == NativeBench.E_HANDLE, "read after close")
    check(NativeBench.peakRssBytes() > 0, "peak RSS")
    // UniFFI: a bad open is an empty stream; close twice is a no-op; a call after close throws.
    val bad = openStream(10u, 0u)
    check(bad.nextChunk() == null, "uniffi bad open")
    bad.close()
    val s = openStream(5u, 4u)
    check(s.nextChunk()?.size == 4, "uniffi first chunk")
    s.close()
    s.close()
    val afterClose = runCatching { s.nextChunk() }
    check(afterClose.exceptionOrNull() is IllegalStateException, "uniffi call after close")
    // Percentiles (nearest rank).
    val v = LongArray(1000) { 1000L - it } // 1..1000
    check(percentile(v, 50) == 500L && percentile(v, 95) == 950L, "percentile 1000")
    check(percentile(longArrayOf(3, 1, 2), 50) == 2L, "percentile odd")
    check(percentile(longArrayOf(4, 1, 3, 2), 50) == 2L, "percentile even")
    check(percentile(longArrayOf(9), 95) == 9L, "percentile one")
    check(kotlinDocSha256(0).size == 32, "kotlin sha")
    selfCheckWrite()
}

/** The write direction (WP-09 S1): the JNI write functions and the UniFFI sink. */
private fun selfCheckWrite() {
    val array = ByteArray(16)
    val direct = ByteBuffer.allocateDirect(16)
    val digest = ByteArray(32)
    for (h in longArrayOf(0L, -1L, 0x7fff_ffffL)) {
        check(NativeBench.writeDirect(h, direct, 4) == NativeBench.E_HANDLE, "writeDirect bad handle $h")
        check(NativeBench.writeArray(h, array, 4) == NativeBench.E_HANDLE, "writeArray bad handle $h")
        check(NativeBench.sinkCheck(h) == NativeBench.E_HANDLE, "sinkCheck bad handle $h")
        check(NativeBench.sinkFinish(h, digest) == NativeBench.E_HANDLE, "sinkFinish bad handle $h")
    }
    check(NativeBench.openSink(1, 0) == 0L, "openSink chunk 0")
    check(NativeBench.openSink(1, 65_537) == 0L, "openSink chunk 65537")
    check(NativeBench.openSink(-1, 16) == 0L, "openSink negative size")
    check(NativeBench.openSink(1, -1) == 0L, "openSink negative chunk")
    // A stream handle in a sink call and a sink handle in a stream call: a table miss.
    val stream = NativeBench.open(4, 4)
    val w = NativeBench.openSink(10, 4)
    check(stream != 0L && w != 0L, "open stream and sink")
    check(NativeBench.writeArray(stream, docBytes(4), 4) == NativeBench.E_HANDLE, "write to a stream")
    check(NativeBench.readArray(w, array) == NativeBench.E_HANDLE, "read from a sink")
    check(NativeBench.close(stream) == 0, "close stream")
    // Arguments that the write refuses, as the read does; nothing is copied.
    check(NativeBench.writeArray(w, docBytes(8), 0) == NativeBench.E_ARG, "len 0")
    check(NativeBench.writeArray(w, docBytes(8), -1) == NativeBench.E_ARG, "negative len")
    check(NativeBench.writeArray(w, docBytes(3), 4) == NativeBench.E_ARG, "len over the array")
    check(NativeBench.writeArray(w, docBytes(8), 5) == NativeBench.E_ARG, "len over the chunk")
    check(NativeBench.writeDirect(w, ByteBuffer.allocateDirect(3), 4) == NativeBench.E_ARG, "len over the buffer")
    check(NativeBench.writeDirect(w, ByteBuffer.allocate(8), 4) == NativeBench.E_JNI, "heap buffer")
    val nullDirect = NativeBench::class.java.getMethod(
        "writeDirect",
        Long::class.javaPrimitiveType,
        ByteBuffer::class.java,
        Int::class.javaPrimitiveType,
    )
    check(nullDirect.invoke(null, w, null, 4) == NativeBench.E_NULL, "null buffer (JNI)")
    val nullArray = NativeBench::class.java.getMethod(
        "writeArray",
        Long::class.javaPrimitiveType,
        ByteArray::class.java,
        Int::class.javaPrimitiveType,
    )
    check(nullArray.invoke(null, w, null, 4) == NativeBench.E_NULL, "null array (JNI)")
    check(NativeBench.copied(w) == 0L, "refused writes copy nothing")
    // The write only reads, so a read-only direct buffer is accepted.
    val readOnly = ByteBuffer.allocateDirect(4).put(docBytes(4)).asReadOnlyBuffer()
    check(NativeBench.writeDirect(w, readOnly, 4) == 0, "read-only direct buffer")
    check(NativeBench.writeArray(w, docBytes(1, 4), 1) == NativeBench.E_ARG, "buffer of the sink full")
    check(NativeBench.sinkCheck(w) == 0, "check 1")
    check(NativeBench.writeArray(w, docBytes(4, 4), 4) == 0, "write 2")
    check(NativeBench.sinkFinish(w, digest) == NativeBench.E_ARG, "finish before the end")
    check(NativeBench.sinkCheck(w) == 0, "check 2")
    check(NativeBench.writeArray(w, docBytes(3, 8), 3) == NativeBench.E_ARG, "over the end")
    check(NativeBench.writeArray(w, docBytes(2, 8), 2) == 0, "short last write")
    check(NativeBench.sinkCheck(w) == 0, "check 3")
    check(NativeBench.sinkFinish(w, ByteArray(31)) == NativeBench.E_ARG, "digest array of 31 bytes")
    check(NativeBench.sinkFinish(w, digest) == 0, "finish")
    check(digest.contentEquals(NativeBench.sha256(10)), "sink digest")
    check(NativeBench.copied(w) == 10L, "copied 10")
    check(NativeBench.close(w) == 0, "close sink")
    check(NativeBench.close(w) == NativeBench.E_HANDLE, "close sink twice")
    check(NativeBench.writeArray(w, docBytes(4), 4) == NativeBench.E_HANDLE, "write after close")
    // A wrong byte: the check fails, and so does every later call (fail closed).
    val bad = NativeBench.openSink(8, 4)
    check(NativeBench.writeArray(bad, ByteArray(4), 4) == 0, "write wrong bytes")
    check(NativeBench.sinkCheck(bad) == NativeBench.E_DATA, "wrong byte")
    check(NativeBench.writeArray(bad, docBytes(4, 4), 4) == NativeBench.E_DATA, "write after a wrong byte")
    check(NativeBench.sinkFinish(bad, digest) == NativeBench.E_DATA, "finish after a wrong byte")
    check(NativeBench.close(bad) == 0, "close bad sink")
    // UniFFI sink: `&[u8]` is a direct ByteBuffer in the generated Kotlin.
    val us = openSink(10u, 4u)
    val heap = runCatching { us.writeChunk(ByteBuffer.allocate(4).put(docBytes(4)).flip()) }
    check(heap.exceptionOrNull() is IllegalArgumentException, "uniffi heap buffer")
    check(!us.writeChunk(ByteBuffer.allocateDirect(0)), "uniffi 0 bytes")
    check(!us.writeChunk(ByteBuffer.allocateDirect(5).put(docBytes(5)).flip()), "uniffi over the chunk")
    check(us.writeChunk(ByteBuffer.allocateDirect(4).put(docBytes(4)).flip()), "uniffi write")
    check(us.check() && us.finish() == null, "uniffi not complete")
    check(us.copiedBytes() == 4UL, "uniffi copied")
    us.close()
    check(runCatching { us.check() }.exceptionOrNull() is IllegalStateException, "uniffi call after close")
    check(!openSink(10u, 0u).writeChunk(ByteBuffer.allocateDirect(1)), "uniffi bad open")
    // UniFFI 0.32.2 sends `remaining()` bytes from the address of the buffer, not from its
    // position (Native.getDirectBufferPointer gives the start of the buffer memory).
    val shifted = ByteBuffer.allocateDirect(8)
    shifted.put(ByteArray(4)).put(docBytes(4))
    shifted.position(4)
    val ps = openSink(4u, 4u)
    check(ps.writeChunk(shifted), "uniffi write with position 4")
    val fromPosition = ps.check()
    ps.close()
    check(!fromPosition, "uniffi &[u8] takes the bytes from address 0, not from the position")
    println("note: uniffi-kotlin &[u8] with position 4 sent the bytes at address 0 (position ignored)")
}

private fun json(r: CaseResult): String =
    "{\"chunk\":${r.chunk},\"chunk_median_ns\":${r.chunkMedianNs},\"copied_bytes\":${r.copiedBytes}," +
        "\"direction\":\"${r.direction}\",\"docs\":${r.docs},\"glue_copied_bytes\":${r.glueCopiedBytes},\"median_ns\":${r.medianNs}," +
        "\"p95_ns\":${r.p95Ns},\"path\":\"${r.path}\",\"rss_delta_kib\":${r.rssDeltaKib}," +
        "\"rust_copied_bytes\":${r.rustCopiedBytes},\"sha256_ok\":${r.sha256Ok},\"size\":${r.size}}\n"

private fun versions(): String {
    val kotlin = KotlinVersion.CURRENT.toString()
    val jna = com.sun.jna.Native.VERSION
    val java = System.getProperty("java.runtime.version") ?: "unknown"
    return "{\"java\":\"$java\",\"jna\":\"$jna\",\"kotlin\":\"$kotlin\"}\n"
}

fun main(argv: Array<String>) {
    val a = try {
        args(argv)
    } catch (e: IllegalArgumentException) {
        System.err.println("usage: ${e.message}")
        exitProcess(2)
    }
    val lib = a["lib"] ?: run {
        System.err.println("usage: --lib is required")
        exitProcess(2)
    }
    try {
        System.load(File(lib).absolutePath)
        // The UniFFI bindings load the same file through JNA.
        System.setProperty("uniffi.component.ffi_bench.libraryOverride", File(lib).absolutePath)
        when {
            a["selfcheck"] != null -> {
                selfCheck()
                println("self-check ok")
            }
            a["versions"] != null -> File(a.getValue("versions")).writeText(versions())
            else -> {
                val path = JvmPath.of(a["path"] ?: throw IllegalArgumentException("--path"))
                val direction = Direction.of(a["direction"] ?: "read")
                val size = a["size"]?.toLongOrNull() ?: throw IllegalArgumentException("--size")
                val chunk = a["chunk"]?.toIntOrNull() ?: throw IllegalArgumentException("--chunk")
                val warmup = a["warmup"]?.toIntOrNull() ?: 200
                val docs = a["docs"]?.toIntOrNull() ?: 1000
                val out = a["out"] ?: throw IllegalArgumentException("--out")
                val r = JvmBench(path, direction, size, chunk) { NativeBench.peakRssBytes() }
                    .run(warmup, docs)
                File(out).writeText(json(r))
                println("${r.path} ${r.direction} chunk ${r.chunk}: median ${r.medianNs} ns, p95 ${r.p95Ns} ns")
            }
        }
    } catch (e: IllegalArgumentException) {
        System.err.println("usage: ${e.message}")
        exitProcess(2)
    } catch (e: BenchFailure) {
        System.err.println("FAIL: ${e.message}")
        exitProcess(1)
    }
}
