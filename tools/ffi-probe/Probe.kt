// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

import uniffi.ffi_probe.Choice
import uniffi.ffi_probe.InternalException
import uniffi.ffi_probe.Observer
import uniffi.ffi_probe.Sample
import uniffi.ffi_probe.Session
import uniffi.ffi_probe.echo
import uniffi.ffi_probe.emptyBytes
import uniffi.ffi_probe.fallible
import uniffi.ffi_probe.onCaller
import uniffi.ffi_probe.zeroScalar

private class Listener(private val returnEmpty: Boolean = false) : Observer {
    private val caller = Thread.currentThread()
    val calls = mutableListOf<String>()

    override fun onCaller(): Boolean = caller === Thread.currentThread()

    private fun fail(name: String): Nothing {
        calls.add(name)
        throw AssertionError("probe callback")
    }

    override fun signal(): Unit = fail("signal")

    override fun bytes(): ByteArray = if (returnEmpty) byteArrayOf() else fail("bytes")

    override fun flag(): Boolean = fail("flag")
}

internal fun main() {
    check(Sample("marker", 37u).toString() == "Sample(label=marker, count=37)")
    check(echo(Choice.FIRST) == Choice.FIRST)
    Session().use { it.shutdown() }
    try {
        fallible()
        error("panic returned normally")
    } catch (failure: InternalException) {
        check(failure.message?.contains("probe panic") == true)
    }

    val listener = Listener()
    check(onCaller(listener, false))
    check(!onCaller(listener, true))
    check(zeroScalar(listener))
    check(listener.calls == listOf("signal", "flag"))
    check(emptyBytes(Listener(returnEmpty = true)))
    try {
        emptyBytes(listener)
        error("callback Error returned a valid byte sequence")
    } catch (failure: InternalException) {
        check(failure.message?.contains("not enough bytes remaining in buffer (0 < 4)") == true)
    }
    check(listener.calls.last() == "bytes")
}
