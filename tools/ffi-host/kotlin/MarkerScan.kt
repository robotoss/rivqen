// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

// The H-181 marker scan on the host JVM: marker strings go into URLs,
// field values, cookies and page text; every text form of every exported
// record and enum that can hold them must not contain a marker.

import uniffi.rivqen_ffi.FfiAction
import uniffi.rivqen_ffi.FfiCredentials
import uniffi.rivqen_ffi.FfiEngine
import uniffi.rivqen_ffi.FfiEngineException
import uniffi.rivqen_ffi.FfiEvent
import uniffi.rivqen_ffi.FfiField
import uniffi.rivqen_ffi.FfiLogBatch
import uniffi.rivqen_ffi.FfiOpenRequest
import uniffi.rivqen_ffi.FfiResponseHead
import uniffi.rivqen_ffi.FfiSession
import uniffi.rivqen_ffi.FfiSessionActions
import uniffi.rivqen_ffi.ffiAbiVersion

/** One marker per place, so a finding names the place. */
object Marker {
    const val URL_PATH = "mkUrlPath7f3a"
    const val URL_QUERY = "mkUrlQuery7f3a"
    const val FIELD = "mkField7f3a"
    const val COOKIE = "mkCookie7f3a"
    const val PAGE = "mkPage7f3a"
    const val ORIGIN = "mkorigin7f3a"
    val all = listOf(URL_PATH, URL_QUERY, FIELD, COOKIE, PAGE, ORIGIN)
}

const val MARKED_URL = "$ORIGIN/${Marker.URL_PATH}?q=${Marker.URL_QUERY}"
val markedFields = listOf(FfiField("x-token", Marker.FIELD), FfiField("cookie", "sid=${Marker.COOKIE}"))

/** Every text form of `value` that the JVM gives without reflection. */
fun textForms(value: Any): List<String> =
    listOf(value.toString(), "$value", listOf(value).toString(), mapOf("k" to value).toString(), String.format("%s", value))

/** Fails when a marker is in a text form of `value`. */
fun scan(name: String, value: Any) {
    for (text in textForms(value)) {
        for (marker in Marker.all) {
            check(marker !in text) { "$name leaks $marker" }
        }
    }
}

fun markedActions(): List<FfiAction> = listOf(
    FfiAction.SendHttpRequest(1uL, markedFields, false, 2uL),
    FfiAction.LoadDocument(200u.toUShort(), markedFields, 3uL, 4uL),
    FfiAction.LoadNormally(MARKED_URL),
    FfiAction.StoreCookies(listOf("sid=${Marker.COOKIE}", "b=${Marker.COOKIE}")),
    FfiAction.InterceptHead(5uL, 200u.toUShort(), markedFields, 6uL),
    FfiAction.PageMessage("{\"text\":\"${Marker.PAGE}\"}"),
)

fun markedResponseHead() =
    FfiResponseHead(1uL, 200u.toUShort(), markedFields, MARKED_URL, true, true, FfiCredentials.PRESENT)

val markerCases = listOf(
    Case("marker_scan_finds_a_planted_marker", Build.DEFAULT) {
        // The scan is not empty: a data class without a redacted text leaks.
        data class Plain(val value: String)
        check(runCatching { scan("Plain", Plain(Marker.FIELD)) }.isFailure) { "the scan missed a marker" }
    },
    Case("marker_scan_records_and_enums", Build.DEFAULT) {
        val config = config().copy(
            rqpAllowlist = listOf("https://${Marker.ORIGIN}.example"),
            publicOrigins = listOf("https://${Marker.ORIGIN}.example"),
            legacyOrigins = listOf("https://${Marker.ORIGIN}.example"),
        )
        val request = FfiOpenRequest(MARKED_URL, false, true, markedFields)
        val head = markedResponseHead()
        val actions = markedActions()
        scan("FfiField", markedFields[0])
        scan("FfiEngineConfig", config)
        scan("FfiOpenRequest", request)
        scan("FfiResponseHead", head)
        scan("FfiEvent.HttpResponseHead", FfiEvent.HttpResponseHead(head))
        for (action in actions) scan("FfiAction.${action.javaClass.simpleName}", action)
        scan("FfiSessionActions", FfiSessionActions(FfiSession(1uL, 0u), actions))
        scan("List<FfiAction>", actions)
    },
    Case("marker_scan_engine_output", Build.DEFAULT) {
        engine().use { e ->
            // A bad key gives a log record of a marked URL: the origin only.
            e.open(now(), FfiOpenRequest(MARKED_URL, false, true, markedFields), bytes(31, 7), bytes(32, 1), null)
            val out = e.open(now(), FfiOpenRequest(MARKED_URL, false, true, markedFields), bytes(32, 7), bytes(32, 1), null)
            scan("open actions", out)
            val log: FfiLogBatch = e.takeLog(64u)
            eq(log.records.size, 1, "records")
            scan("FfiLogBatch", log)
            scan("FfiLogRecord", log.records[0])
            check(ORIGIN in log.toString()) { "the origin is in the record: $log" }
            val (request, _) = requestOf(out.actions)
            val head = e.handle(now(1), out.session, FfiEvent.HttpResponseHead(markedResponseHead().copy(request = request)))
            scan("head actions", head)
        }
        // A refused origin: the error text holds no configuration value.
        val bad = config().copy(rqpAllowlist = listOf("http://${Marker.ORIGIN}.example/${Marker.URL_PATH}"))
        try {
            FfiEngine(bad, ffiAbiVersion(), null).destroy()
            throw CheckFailed("a refused origin made an engine")
        } catch (err: FfiEngineException.ConfigInvalid) {
            scan("FfiEngineException.ConfigInvalid", err)
            scan("ConfigInvalid.message", err.message ?: "")
        }
    },
    Case("redacted_text_is_exact", Build.DEFAULT) {
        eq(markedFields[0].toString(), "FfiField { name_len: 7, value_len: 11 }", "FfiField")
        eq(
            FfiOpenRequest(MARKED_URL, false, true, markedFields).toString(),
            "FfiOpenRequest { url_len: 55, anonymous: false, network_valid: true, platform_fields: 2 }",
            "FfiOpenRequest",
        )
        eq(markedActions()[3].toString(), "StoreCookies { count: 2 }", "StoreCookies")
        eq(markedActions()[5].toString(), "PageMessage { len: 21 }", "PageMessage")
        eq(FfiAction.LoadNormally(MARKED_URL).toString(), "LoadNormally { url_len: 55 }", "LoadNormally")
        eq(FfiAction.SessionClosed.toString(), "SessionClosed", "SessionClosed")
        eq(
            markedResponseHead().toString(),
            "FfiResponseHead { request: 1, status: 200, fields: 2, final_url_len: 55, redirected: true, " +
                "fields_visible: true, credentials: Present }",
            "FfiResponseHead",
        )
    },
)
