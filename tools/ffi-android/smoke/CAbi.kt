// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

// The C ABI of the byte channel (rivqen_stream.h) through JNA, with the
// registry address of the UniFFI object FfiStreamChannel (H-183). This is the
// path of a caller without the JNI functions; the smoke test reads one document
// this way (WP-09 S3 T-02).

import com.sun.jna.Library
import com.sun.jna.Memory
import com.sun.jna.Native
import com.sun.jna.Pointer
import com.sun.jna.ptr.LongByReference
import java.io.ByteArrayOutputStream
import java.io.File
import java.lang.ref.Reference
import uniffi.rivqen_ffi.FfiEngine

object CAbi {
    /**
     * `size_t` is a Kotlin `Long`: the kit builds only 64-bit ABIs
     * (arm64-v8a, x86_64; DL-276), so `size_t` has 64 bits.
     */
    @Suppress("FunctionName")
    interface Lib : Library {
        fun rq_stream_read(registry: Pointer, handle: Long, buf: Pointer, cap: Long, outLen: LongByReference): Int

        fun rq_stream_close(registry: Pointer, handle: Long): Int
    }

    /** Reads `stream` to its end in chunks of `chunk` bytes, then closes it: the bytes and the last status. */
    fun readAll(engine: FfiEngine, lib: File, stream: ULong, chunk: Int = 64): Pair<ByteArray, Int> {
        // Invariant: a 64-bit process (see Lib); a 32-bit one would pass a wrong size_t.
        check(Native.POINTER_SIZE == 8) { "a 32-bit process" }
        val native = Native.load(lib.path, Lib::class.java)
        val channel = engine.streamChannel()
        try {
            val registry = Pointer(channel.address().toLong())
            val buf = Memory(chunk.toLong())
            val n = LongByReference()
            val out = ByteArrayOutputStream()
            while (true) {
                val status = native.rq_stream_read(registry, stream.toLong(), buf, chunk.toLong(), n)
                if (status != Status.OK) {
                    val closed = native.rq_stream_close(registry, stream.toLong())
                    check(closed == Status.OK) { "rq_stream_close gave $closed" }
                    return out.toByteArray() to status
                }
                out.write(buf.getByteArray(0, n.value.toInt()))
            }
        } finally {
            // The channel keeps the registry alive for every call above.
            Reference.reachabilityFence(channel)
            channel.close()
        }
    }
}
