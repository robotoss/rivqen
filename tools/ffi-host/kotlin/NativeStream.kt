// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

// The JNI functions of the byte channel (DL-271, feature `jni`) as the
// Android SDK declares them: `Java_dev_rivqen_NativeStream_*` in
// crates/rivqen-ffi/src/abi/jni.rs. Host test copy of the declarations.

package dev.rivqen

import java.nio.ByteBuffer

object NativeStream {
    @JvmStatic external fun readDirect(registry: Long, handle: Long, buf: ByteBuffer?, offset: Int, len: Int): Long
    @JvmStatic external fun writeDirect(registry: Long, handle: Long, buf: ByteBuffer?, offset: Int, len: Int): Long
    @JvmStatic external fun readArray(registry: Long, handle: Long, buf: ByteArray?, offset: Int, len: Int): Long
    @JvmStatic external fun writeArray(registry: Long, handle: Long, buf: ByteArray?, offset: Int, len: Int): Long
    @JvmStatic external fun available(registry: Long, handle: Long): Long
    @JvmStatic external fun close(registry: Long, handle: Long): Int
}
