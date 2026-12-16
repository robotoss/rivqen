// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

// The byte channel through the JNI functions (NativeStream.kt), as the
// Android SDK calls them. A result is a packed long: the signed C status
// in the high word, the out value in the low word (T-07).

import dev.rivqen.NativeStream
import uniffi.rivqen_ffi.FfiEngine
import java.nio.ByteBuffer

object Status {
    const val OK = 0
    const val END = 1
    const val PENDING = 2
    const val CLOSED = -1
    const val FAILED = -2
    const val INVALID_ARGUMENT = -3
}

/** The status and the out value of a packed result. */
fun unpack(word: Long): Pair<Int, Long> = (word shr 32).toInt() to (word and 0xffff_ffffL)

/** The byte channel of one engine. Keep the engine alive while it is in use. */
class Channel(engine: FfiEngine) {
    private val registry = engine.streamRegistry().toLong()

    fun write(stream: ULong, bytes: ByteArray): Pair<Int, Long> =
        unpack(NativeStream.writeArray(registry, stream.toLong(), bytes, 0, bytes.size))

    fun writeDirect(stream: ULong, bytes: ByteArray): Pair<Int, Long> {
        val buf = ByteBuffer.allocateDirect(bytes.size).put(bytes)
        return unpack(NativeStream.writeDirect(registry, stream.toLong(), buf, 0, bytes.size))
    }

    /**
     * Reads `stream` to its end, `chunk` bytes per call, into a direct
     * buffer (`direct`) or an array: the bytes, the last status and value.
     */
    fun readAll(stream: ULong, chunk: Int = 16, direct: Boolean = true): Triple<ByteArray, Int, Long> {
        val out = java.io.ByteArrayOutputStream()
        val buf = ByteBuffer.allocateDirect(chunk)
        val array = ByteArray(chunk)
        while (true) {
            val word = if (direct) {
                NativeStream.readDirect(registry, stream.toLong(), buf, 0, chunk)
            } else {
                NativeStream.readArray(registry, stream.toLong(), array, 0, chunk)
            }
            val (status, n) = unpack(word)
            if (status != Status.OK) return Triple(out.toByteArray(), status, n)
            if (direct) {
                val bytes = ByteArray(n.toInt())
                buf.get(0, bytes)
                out.write(bytes)
            } else {
                out.write(array, 0, n.toInt())
            }
        }
    }

    fun available(stream: ULong): Pair<Int, Long> = unpack(NativeStream.available(registry, stream.toLong()))

    fun close(stream: ULong): Int = NativeStream.close(registry, stream.toLong())
}
