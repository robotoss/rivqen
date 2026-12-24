// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

// The store cases on the host JVM: FfiStore with a Kotlin FfiKeyProvider,
// the lookup and commit tokens between the engine and the store (H-172,
// H-179, H-180, DL-269), and a callback that throws a JVM Error.

import uniffi.rivqen_ffi.FfiAction
import uniffi.rivqen_ffi.FfiCommitOutcome
import uniffi.rivqen_ffi.FfiEvent
import uniffi.rivqen_ffi.FfiKeyException
import uniffi.rivqen_ffi.FfiSession
import uniffi.rivqen_ffi.FfiStore
import uniffi.rivqen_ffi.FfiStoreException
import java.nio.file.Files

private const val PARTITION_NAME = "p-0707070707070707070707070707070707070707070707070707070707070707"

/** The outcome of `FfiStore.open` with a key port that throws, as text. */
private fun openWith(keys: Keys): String {
    val dir = Files.createTempDirectory("rivqen-ffi-host-kt")
    try {
        val store = FfiStore.open(dir.toString(), keys, WALL)
        val engine = engine(store)
        try {
            val groups = engine.onPartitionChanged(now(1), bytes(32, 7))
            val token = (groups[0].actions.single() as FfiAction.CommitCache).token
            return "commit ${store.commit(token)}"
        } catch (e: FfiStoreException.Failed) {
            return "commit failed ${e.number} ${e.op} ${e.tokenKept}"
        } finally {
            engine.destroy()
            store.destroy()
        }
    } catch (e: FfiStoreException.Failed) {
        return "open failed ${e.number} ${e.op} ${e.tokenKept}"
    } finally {
        dir.toFile().deleteRecursively()
    }
}

val storeCases = listOf(
    Case("store_lookup_token_round_trip", Build.DEFAULT) {
        StoreFixture().use { f ->
            val out = open(f.engine)
            eq(sends(out.actions), 0, "the session waits for the store")
            val token = lookupToken(out.actions)
            f.store.lookup(token, WALL)
            val next = f.engine.handle(now(1), out.session, FfiEvent.CacheLookupDone(token))
            eq(sends(next), 1, "requests after the lookup")
            eq(sends(f.engine.handle(now(1), out.session, FfiEvent.CacheLookupDone(token))), 0, "second answer")
            try {
                f.store.lookup(token, WALL)
                throw CheckFailed("a used token was taken again")
            } catch (e: FfiStoreException.Failed) {
                eq(e.number, 19u, "number")
            }
            eq(f.engine.takeLog(64u).records, emptyList(), "log")
        }
    },
    Case("store_answer_before_the_read_fails_closed", Build.DEFAULT) {
        StoreFixture().use { f ->
            val out = open(f.engine)
            val token = lookupToken(out.actions)
            eq(sends(f.engine.handle(now(1), out.session, FfiEvent.CacheLookupDone(token))), 1, "CacheFailed")
            check(runCatching { f.store.lookup(token, WALL) }.isFailure) { "the token stayed" }
        }
    },
    Case("store_revoke_commit_uses_the_key_port", Build.DEFAULT) {
        val keys = Keys()
        StoreFixture(keys).use { f ->
            val groups = f.engine.onPartitionChanged(now(1), bytes(32, 7))
            eq(groups[0].session, FfiSession(0uL, 0u), "the revoke group")
            val token = (groups[0].actions.single() as FfiAction.CommitCache).token
            eq(f.store.commit(token), FfiCommitOutcome.APPLIED, "commit")
            check("delete:$PARTITION_NAME" in keys.names) { "key names ${keys.names}" }
            // The key port runs on the calling thread (probe: direct callbacks).
            eq(keys.threads, setOf(Thread.currentThread()), "callback threads")
        }
    },
    Case("store_reload_and_shutdown_free_the_waiting_tokens", Build.DEFAULT) {
        StoreFixture().use { f ->
            val out = open(f.engine)
            val old = lookupToken(out.actions)
            val reloaded = f.engine.reload(now(1), out.session, null, true)
            val new = lookupToken(reloaded.actions)
            check(old != new) { "same token" }
            check(runCatching { f.store.lookup(old, WALL) }.isFailure) { "the old token stayed" }
            f.engine.shutdown()
            check(runCatching { f.store.lookup(new, WALL) }.isFailure) { "a token stayed after shutdown" }
        }
    },
    Case("store_closed_sends_lookups_to_the_network", Build.DEFAULT) {
        StoreFixture().use { f ->
            f.store.shutdown()
            f.store.shutdown()
            val out = open(f.engine)
            eq(sends(out.actions), 1, "requests")
        }
    },
    Case("callback_unavailable_is_a_store_error", Build.DEFAULT) {
        eq(openWith(Keys { FfiKeyException.Unavailable() }), "commit failed 20 delete_key true", "outcome")
    },
    Case("callback_jvm_error_is_contained", Build.DEFAULT) {
        // A JVM Error (not an Exception) thrown by the key port.
        eq(openWith(Keys { AssertionError("planted callback error") }), "commit failed 20 delete_key true", "outcome")
    },
    Case("callback_runtime_exception_is_unavailable", Build.DEFAULT) {
        eq(openWith(Keys { IllegalStateException("planted") }), "commit failed 20 delete_key true", "outcome")
    },
)
