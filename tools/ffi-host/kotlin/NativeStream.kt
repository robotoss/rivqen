// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

// The JNI functions of the byte channel (DL-271, feature `jni`) as the
// Android SDK declares them: `Java_dev_rivqen_NativeStream_*` in
// crates/rivqen-ffi/src/abi/jni.rs. Host test copy of the declarations.

package dev.rivqen

import java.lang.ref.Reference
import java.nio.ByteBuffer
import java.util.concurrent.locks.ReentrantReadWriteLock
import kotlin.concurrent.read
import kotlin.concurrent.write
import uniffi.rivqen_ffi.FfiEngine

/** Own the channel independently of the engine for the entire native call. */
internal class NativeStream(engine: FfiEngine, private val beforeRead: () -> Unit = {}) : AutoCloseable {
    private val channel = engine.streamChannel()
    private val lock = ReentrantReadWriteLock(true)
    private var closed = false

    // Host test observation while beforeRead holds the shared lock.
    fun waiting(thread: Thread): Boolean = lock.hasQueuedThread(thread)

    private inline fun <T> call(afterClose: T, block: (Long) -> T): T = lock.read {
        if (closed) return@read afterClose
        try {
            block(channel.address().toLong())
        } finally {
            Reference.reachabilityFence(channel)
        }
    }

    override fun close() = lock.write {
        if (!closed) {
            closed = true
            channel.close()
        }
    }

    fun readDirect(handle: Long, buf: ByteBuffer?, offset: Int, len: Int): Long =
        call(CLOSED_WORD) { readDirect(it, handle, buf, offset, len) }

    fun writeDirect(handle: Long, buf: ByteBuffer?, offset: Int, len: Int): Long =
        call(CLOSED_WORD) { writeDirect(it, handle, buf, offset, len) }

    fun readArray(handle: Long, buf: ByteArray?, offset: Int, len: Int): Long =
        call(CLOSED_WORD) {
            beforeRead()
            readArray(it, handle, buf, offset, len)
        }

    fun writeArray(handle: Long, buf: ByteArray?, offset: Int, len: Int): Long =
        call(CLOSED_WORD) { writeArray(it, handle, buf, offset, len) }

    fun available(handle: Long): Long =
        call(CLOSED_WORD) { available(it, handle) }

    fun close(handle: Long): Int =
        call(CLOSED) { close(it, handle) }

    private companion object {
        const val CLOSED = -1
        const val CLOSED_WORD = -1L shl 32
        @JvmStatic external fun readDirect(registry: Long, handle: Long, buf: ByteBuffer?, offset: Int, len: Int): Long
        @JvmStatic external fun writeDirect(registry: Long, handle: Long, buf: ByteBuffer?, offset: Int, len: Int): Long
        @JvmStatic external fun readArray(registry: Long, handle: Long, buf: ByteArray?, offset: Int, len: Int): Long
        @JvmStatic external fun writeArray(registry: Long, handle: Long, buf: ByteArray?, offset: Int, len: Int): Long
        @JvmStatic external fun available(registry: Long, handle: Long): Long
        @JvmStatic external fun close(registry: Long, handle: Long): Int
    }
}
