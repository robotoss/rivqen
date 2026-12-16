// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

// The store cases in Swift: FfiStore with a Swift FfiKeyProvider, the
// lookup and commit tokens (H-172, H-179, H-180, DL-269), and a callback
// that throws an error that is not FfiKeyError.

import Foundation

private let partitionName = "p-" + String(repeating: "07", count: 32)

/// The outcome of a revoke commit with this key port, as text.
private func commitWith(_ keys: Keys) throws -> String {
    var outcome = ""
    try withStore(keys: keys) { f in
        let groups = try f.engine.onPartitionChanged(now: now(1), partition: bytes(32, 7))
        guard groups[0].actions.count == 1, case let .commitCache(token) = groups[0].actions[0] else {
            throw CheckFailed(description: "\(groups)")
        }
        do {
            outcome = "commit \(try f.store.commit(token: token))"
        } catch let FfiStoreError.Failed(number, op, tokenKept) {
            outcome = "commit failed \(number) \(op) \(tokenKept)"
        }
    }
    return outcome
}

func storeCases() -> [Case] { [
    Case(name: "store_lookup_token_round_trip", build: .default) {
        try withStore { f in
            let out = try open(f.engine)
            try eq(sends(out.actions), 0, "the session waits for the store")
            let token = try lookupToken(out.actions)
            try f.store.lookup(token: token, nowWallS: wall)
            let next = try f.engine.handle(now: now(1), session: out.session, event: .cacheLookupDone(token: token))
            try eq(sends(next), 1, "requests after the lookup")
            try eq(sends(try f.engine.handle(now: now(1), session: out.session, event: .cacheLookupDone(token: token))), 0,
                   "second answer")
            do {
                try f.store.lookup(token: token, nowWallS: wall)
                throw CheckFailed(description: "a used token was taken again")
            } catch let FfiStoreError.Failed(number, _, _) {
                try eq(number, 19, "number")
            }
            try eq(try f.engine.takeLog(max: 64).records, [], "log")
        }
    },
    Case(name: "store_answer_before_the_read_fails_closed", build: .default) {
        try withStore { f in
            let out = try open(f.engine)
            let token = try lookupToken(out.actions)
            try eq(sends(try f.engine.handle(now: now(1), session: out.session, event: .cacheLookupDone(token: token))), 1,
                   "CacheFailed")
            try check((try? f.store.lookup(token: token, nowWallS: wall)) == nil, "the token stayed")
        }
    },
    Case(name: "store_revoke_commit_uses_the_key_port", build: .default) {
        let keys = Keys()
        try eq(try commitWith(keys), "commit applied", "outcome")
        try check(keys.names.contains("delete:\(partitionName)"), "key names \(keys.names)")
    },
    Case(name: "store_reload_and_shutdown_free_the_waiting_tokens", build: .default) {
        try withStore { f in
            let out = try open(f.engine)
            let old = try lookupToken(out.actions)
            let reloaded = try f.engine.reload(now: now(1), session: out.session, nonce: nil, networkValid: true)
            let new = try lookupToken(reloaded.actions)
            try check(old != new, "same token")
            try check((try? f.store.lookup(token: old, nowWallS: wall)) == nil, "the old token stayed")
            try f.engine.shutdown()
            try check((try? f.store.lookup(token: new, nowWallS: wall)) == nil, "a token stayed after shutdown")
        }
    },
    Case(name: "store_closed_sends_lookups_to_the_network", build: .default) {
        try withStore { f in
            try f.store.shutdown()
            try f.store.shutdown()
            try eq(sends(try open(f.engine).actions), 1, "requests")
        }
    },
    Case(name: "callback_unavailable_is_a_store_error", build: .default) {
        try eq(try commitWith(Keys { FfiKeyError.Unavailable }), "commit failed 20 delete_key true", "outcome")
    },
    Case(name: "callback_foreign_error_is_unavailable", build: .default) {
        // A Swift error that is not FfiKeyError (UniFFI: an unexpected callback error).
        try eq(try commitWith(Keys { Planted() }), "commit failed 20 delete_key true", "outcome")
    },
] }
