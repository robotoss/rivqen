// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

package dev.rivqen.spikes.ffi

import java.nio.ByteBuffer

/**
 * JNI functions of the C ABI path (`src/abi/jni.rs` of the Rust crate).
 *
 * Read results: `n > 0` bytes read, `0` end of the document, a negative status code on error
 * (the codes of `include/rq_bench.h`). Write results (WP-09 S1): `0` when the sink took all
 * bytes, else a negative status code. The caller loads the library with [System.load] first.
 */
internal object NativeBench {
    const val E_HANDLE = -1
    const val E_NULL = -2
    const val E_ARG = -3
    const val E_JNI = -5
    const val E_DATA = -6

    /** A stream handle, or 0 for a bad argument. */
    @JvmStatic external fun open(size: Long, chunk: Int): Long

    /**
     * Writes the next chunk at address 0 of the direct [buffer], up to its capacity, and
     * ignores its position and limit. A read-only buffer gives [E_ARG] without a native call
     * (review L-1); the native side checks it again. No other thread may use [buffer] during
     * the call.
     */
    fun readDirect(handle: Long, buffer: ByteBuffer): Int =
        if (buffer.isReadOnly) E_ARG else readDirectRaw(handle, buffer)

    /** The JNI function behind [readDirect]: it also refuses a read-only buffer ([E_ARG]). */
    @JvmStatic external fun readDirectRaw(handle: Long, buffer: ByteBuffer): Int

    /** Copies the next chunk to [array] from index 0 (`SetByteArrayRegion`). */
    @JvmStatic external fun readArray(handle: Long, array: ByteArray): Int

    /** A sink handle (write direction), or 0 for a bad argument. */
    @JvmStatic external fun openSink(size: Long, chunk: Int): Long

    /**
     * Copies [len] bytes from address 0 of the direct [buffer] into the sink during the call and
     * ignores its position and limit. `len` must be `1..capacity` and at most the free part of
     * the sink, else [E_ARG]. A heap buffer gives [E_JNI]; a read-only direct buffer is read.
     * No other thread may write [buffer] during the call.
     */
    @JvmStatic external fun writeDirect(handle: Long, buffer: ByteBuffer, len: Int): Int

    /** Copies [len] bytes from index 0 of [array] into the sink (`GetByteArrayRegion`). */
    @JvmStatic external fun writeArray(handle: Long, array: ByteArray, len: Int): Int

    /** Checks the bytes written since the last check: 0, or [E_DATA] for a wrong byte. */
    @JvmStatic external fun sinkCheck(handle: Long): Int

    /** Writes the SHA-256 of the received document to `out[0..32]`: 0, or a negative code. */
    @JvmStatic external fun sinkFinish(handle: Long, out: ByteArray): Int

    /** 0, or [E_HANDLE] when the stream or sink is not open. */
    @JvmStatic external fun close(handle: Long): Int

    /** Bytes that the Rust side copied (out of a stream or into a sink), or a negative code. */
    @JvmStatic external fun copied(handle: Long): Long

    /** SHA-256 of the document of [size] bytes, or null. */
    @JvmStatic external fun sha256(size: Long): ByteArray?

    /** Peak resident memory of the process in bytes (`getrusage`), or -1. */
    @JvmStatic external fun peakRssBytes(): Long
}
