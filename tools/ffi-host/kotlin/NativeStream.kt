// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

// The JNI functions of the byte channel (DL-271, feature `jni`) as the
// Android SDK declares them: `Java_dev_rivqen_NativeStream_*` in
// crates/rivqen-ffi/src/abi/jni.rs. Host test copy of the declarations.

package dev.rivqen

import java.lang.ref.Reference
import java.nio.ByteBuffer
import uniffi.rivqen_ffi.FfiStreamChannel

/** Own the channel independently of the engine for the entire native call. */
internal class NativeStream(private val channel: FfiStreamChannel) {
    private inline fun <T> call(block: (Long) -> T): T = try {
        block(channel.address().toLong())
    } finally {
        Reference.reachabilityFence(channel)
    }

    fun readDirect(handle: Long, buf: ByteBuffer?, offset: Int, len: Int): Long =
        call { readDirect(it, handle, buf, offset, len) }

    fun writeDirect(handle: Long, buf: ByteBuffer?, offset: Int, len: Int): Long =
        call { writeDirect(it, handle, buf, offset, len) }

    fun readArray(handle: Long, buf: ByteArray?, offset: Int, len: Int): Long =
        call { readArray(it, handle, buf, offset, len) }

    fun writeArray(handle: Long, buf: ByteArray?, offset: Int, len: Int): Long =
        call { writeArray(it, handle, buf, offset, len) }

    fun available(handle: Long): Long =
        call { available(it, handle) }

    fun close(handle: Long): Int =
        call { close(it, handle) }

    private companion object {
        @JvmStatic external fun readDirect(registry: Long, handle: Long, buf: ByteBuffer?, offset: Int, len: Int): Long
        @JvmStatic external fun writeDirect(registry: Long, handle: Long, buf: ByteBuffer?, offset: Int, len: Int): Long
        @JvmStatic external fun readArray(registry: Long, handle: Long, buf: ByteArray?, offset: Int, len: Int): Long
        @JvmStatic external fun writeArray(registry: Long, handle: Long, buf: ByteArray?, offset: Int, len: Int): Long
        @JvmStatic external fun available(registry: Long, handle: Long): Long
        @JvmStatic external fun close(registry: Long, handle: Long): Int
    }
}
