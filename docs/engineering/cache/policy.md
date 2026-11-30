# Freshness and invalidation

This page defines when a cached page is fresh, when Rivqen may show a stale page, and what removes an entry.

**Status:** <Badge type="info" text="DESIGN" />

[[toc]]

## 1. Standards

| Standard | Use in Rivqen |
|---|---|
| [RFC 9111](https://www.rfc-editor.org/rfc/rfc9111) HTTP Caching <Badge type="tip" text="FACT" /> | Base rules: `Cache-Control`, `Expires`, `Age`, validators, `Vary`, `no-store`, `private` |
| [RFC 9110](https://www.rfc-editor.org/rfc/rfc9110) HTTP Semantics | Conditional requests: `If-None-Match`, `304 Not Modified` |
| [RFC 5861](https://www.rfc-editor.org/rfc/rfc5861) | `stale-while-revalidate`, `stale-if-error` |
| Legacy protocol `cache-offline` | Legacy control, **legacy mode only** |

### 1.1 Fields that the cache reads {#fields}

<Badge type="tip" text="FACT" /> The parsers are in `rivqen-cache` (`header` module, WP-07 S1 T-02; DL-182). The tests `header_*` of `crates/rivqen-cache/tests/` and the fuzz targets `cache_control` and `http_date` check them. A parser never fails: a value that is not valid gives the stricter result. Field names match ASCII case-insensitively, and every field line of the name counts (in order).

| Field | Function | What it reads |
|---|---|---|
| `Cache-Control` | `parse_cache_control` | The directives below |
| `Expires`, `Date` | `parse_http_date` | One HTTP-date |
| `Age` | `parse_age` | One delta-seconds |
| `Vary` | `parse_vary` | Field names or `*` |
| `cache-offline` (legacy) | `parse_cache_offline` | One of four values |

**`Cache-Control` directives.** The list splits at commas outside quoted strings. An argument is a token or a quoted-string (RFC 9111 §5.2).

| Directive | Result |
|---|---|
| `no-store` | Counts with or without an argument (DL-088 item 3). Also counts when a split at every `,`, `;`, space and tab finds it (quotes not parsed; the name before `=` without `"` at its ends; legacy wire §10 item 5, DL-197, DL-202). So `private="a, no-store"` and `no-cache no-store` are `no-store` |
| `no-cache` | Counts with or without field names (the qualified form counts as the plain form) |
| `private` | Counts with or without field names. It restricts, and the DL-088 split of a line with a syntax error also finds it. `valid_private` (the consent of H-150) is set only when the list grammar reads a `private` member and no member of any line has a syntax error |
| `must-revalidate` | Counts, also with an argument |
| `public` | Counts only without an argument |
| `max-age`, `stale-while-revalidate`, `stale-if-error` | delta-seconds, as a token or a quoted-string; a value over 2^31 is 2^31 (RFC 9111 §1.2.2) |
| `s-maxage` | Ignored: the cache is a private cache (RFC 9111 §4.2.1) |
| `must-understand` | Ignored, so `no-store` always wins |
| Any other directive | Ignored (RFC 9111 §5.2.3) |

**Values that are not valid** (each gives the stricter result):

| Input | Result |
|---|---|
| `max-age`, `stale-while-revalidate` or `stale-if-error` without a value, with a value that is not digits, with a quoted-pair, or twice with two different values | No number for that directive, and `invalid_freshness`: the response is stale (RFC 9111 §4.2.1). The same value twice counts once |
| A member that does not match the grammar (a name that is not a token, white space around `=`, an unclosed quoted-string, text after the closing quote) | `invalid_freshness`, `public` and `valid_private` do not count, and the DL-088 split of that line also counts `no-cache`, `private` and `must-revalidate` |
| An HTTP-date that does not match one of the three forms of RFC 9110 §5.6.7 exactly; a zone other than `GMT`; a day that the month does not have; a time out of range; a year before 1970 | No date |
| `Age` with no member that is delta-seconds | No age (RFC 9111 §5.1) |
| A `Vary` member that is not a token | `Vary: *`: the response is not stored |
| A `cache-offline` value other than `true`, `false`, `store` or `http` after ASCII lower case, or no field | `false` (CL-15) |

**Details.**

- HTTP-date: letters match ASCII case-insensitively (RFC 9111 §4.2), also `GMT`. The day name must be one of the seven names; it is not checked against the date. `23:59:60` is `23:59:59`, the nearest second that is not later (RFC 9111 §4.2). The RFC 850 form has a two-digit year: it is the latest year with those digits that is not more than 50 years after 2026-01-01T00:00:00Z (RFC 9110 §5.6.7; the function has no current time).
- `Age`: the first member of the field lines in order that is a valid delta-seconds value; a member that is not valid is skipped (DL-202). A value too large for 64 bits is the largest 64-bit value: a larger age is the stricter result.
- `Vary`: `*` in any member gives "any". Else the names in ASCII lower case, sorted, each name once. No field, or only empty members, gives "none". The legacy request fields of CL-12 (`accept-diff`, `if-none-match`, `template-tag`) are removed by the key code, not by the parser.
- `cache-offline`: the value is not trimmed; the field line value has no white space at its ends.
- `Pragma` is not read.
- Work: each parser reads each byte a fixed number of times and does not go back. Only `parse_vary` allocates, at most the size of the `Vary` values. The adapter limits the response head first (`maxHeaderBytes`). A test reads 64 KiB of commas, quotes and backslashes in each parser in less than 50 ms (release build).

## 2. Decision order

The core applies these rules in order. The first rule that matches decides.

| # | Condition | Decision |
|---|---|---|
| 1 | Response or request has `no-store` | Do not store. Do not serve from cache. |
| 2 | Entry is in another partition | Not visible. |
| 3 | Entry failed integrity | Delete; fetch. |
| 4 | Entry is fresh (RFC 9111 freshness lifetime) | Show; revalidation not needed. |
| 5 | Entry is stale, within `stale-while-revalidate` | Show; revalidate in background. |
| 6 | Network error, within `stale-if-error` | Show with "stale" state to the app. |
| 7 | legacy mode and `cache-offline` rule applies | Follow the [legacy rule](/engineering/protocol/legacy-wire#cache-offline). |
| 8 | Otherwise | Revalidate before showing (conditional request). |

The manifest policy of an RQP page ([manifest and patch §1.4](/engineering/protocol/manifest-patch#_1-4-policy)) never allows what these rules or the app policy deny (H-61). `ttl_seconds` only shortens the freshness lifetime of rule 4. `offline: true` has an effect only inside rule 6 (`stale-if-error`). `"mode": "public"` selects the `public` partition only under the conditions of [cache identity](/engineering/cache/identity) rule 3, also for the result of a delta on a `public` entry (H-65), and only when the app turned the `public` partition on (H-81; off by default). A result that comes through a redirect never goes to `public` (H-67). A `304` (rule 8) does not change the partition of an entry, and a `304` that does not meet the conditions of `public` (RQP-25) does not update the stored freshness of a `public` entry (DL-040).

<Badge type="info" text="DESIGN" /> **Rule 1 and an RQP delta ([DL-199](/engineering/plan/decision-log)).** A delta D always has `Cache-Control: no-store` (RQP-01). That directive applies to D as a message: the client never stores D and never uses it again. The patched snapshot is stored ([negotiation §6.3](/engineering/protocol/negotiation#_6-3-response-handling), item 2.6). Its store decision uses the request directives of this request, the response directives and the `Vary` that are stored with the base snapshot S, and the credentials and `Set-Cookie` of the delta exchange (a credentialed delta is stored only when the app allows authenticated caching); the partition follows RQP-25. Freshness of a patched snapshot (human decision H-157, [WP-08 S1](/engineering/plan/sprints/WP-08-S1); Q-26 closed): the patched snapshot keeps the response directives of S, and the time of the delta is its response time, as for a `304` (RFC 9111 §4.3.4). The code is below (WP-08 S3).

<Badge type="tip" text="FACT" /> **The policy of an RQP snapshot (WP-08 S3 T-02, T-04).** `rivqen_session::rqp::record::commit` writes the policy of the entry from its `Freshness`:

| Member of `EntryPolicy` | Full document (`Freshness::Response`) | Patched snapshot (`Freshness::Patched`, H-157, DL-231 (d)) |
|---|---|---|
| `cache_control`, `expires` | `from_response_fields` of the response fields | Kept: the stored values of the base entry S |
| `date`, `age` | `from_response_fields` of the response fields | `from_response_fields` of the delta response fields |
| `request_time`, `response_time` | The times of the full document | The times of the delta |
| `ttl_seconds`, `offline` | The manifest members of the snapshot; an absent member has its default of [manifest and patch §1.4](/engineering/protocol/manifest-patch#_1-4-policy): `ttl_seconds` 0, `offline` false | The same rule (the delta does not change the manifest members) |

The store time and the last use of the entry are the response time of the row above.

Reasons:

- The delta D has `no-store` (RQP-01), and that directive applies to D as a message (DL-199). So the directives and `Expires` come from S.
- H-157 says "as a `304` does". RFC 9111 §4.3.4 updates the stored header fields of a revalidated response with the fields of the `304`, so `Date` and `Age` come from D (the reading of the architect, DL-231 (d); listed in the merge request for the human). The age of the patched snapshot counts from the delta (`rqp_record_freshness_patched_age_counts_from_the_delta`). Two `Date` lines that differ give no `Date`, as for every response.
- An `Expires` of S is an absolute time, so it does not move: with the later `Date` of D the lifetime is shorter, and the patched snapshot is stale at the `Expires` of S (`rqp_record_freshness_patched_expires_of_s_does_not_move`).
- `ttl_seconds` and `offline` come from the snapshot values (`Validators::rqp`), not from the policy of S: the page revision binds them (the policy line, manifest and patch §1.3).

The patched snapshot P is fresher than S at the same absolute time: the delta confirms the page, as a `304` does. Two properties bound it:

| Property | Condition | Result |
|---|---|---|
| `rqp_record_freshness_prop_patched_is_no_fresher_than_s_at_the_same_age` | The clocks agree: the `Date` of S and of D each lies between the request time and the response time of its exchange, no `Age`, D sent after S arrived | The lifetime of P is at most the lifetime of S. At `x` seconds after the request of D, P is never fresher than S was at `x` seconds after the request of S (both ages are `x`) |
| `rqp_record_freshness_prop_patched_is_never_fresh_after_the_expires_of_s` | No `max-age`; any `Date` and `Age` of D | P is never fresh at or after the `Expires` of S, and never fresh when S has no `Expires` |

<Badge type="tip" text="FACT" /> **The store decision of a patched snapshot (DL-199, DL-231 (b)).** `rivqen_session::rqp::navigation::decide` gives it in `Decision::stored`. The response directives are the `Cache-Control` stored with S (`StoredRqp::stored_cache_control`, which `record::stored_snapshot` reads from the stored policy); the `Cache-Control` and the `Vary` of D are not inputs. The request has no directive of its own today (DL-231 (h)); WP-08 S4 did not add one. The `Vary` entries of the record: [cache identity §1](/engineering/cache/identity#one-entry-per-url-h-160).

<Badge type="tip" text="FACT" /> **The fail-closed commit of an RQP snapshot (DL-233).** `commit` and `remove` give `Option<CacheTransaction>`: `None` when the target is neither the request partition nor `public` (L-2). `commit` gives the removal of the entry of the key in place of the replace when `host` is not the host of U (L-3), when `Freshness::Response` comes with a patched snapshot or `Freshness::Patched` with a full document (`NewSnapshot::from_delta`, L-5), when the base S of a patched snapshot is not the RQP entry of the key of U in the target partition or in `public` (L-5), or when the `Vary` of D is `*` or names a field, other than the RQP names, that S has no entry for (L-1). Tests: `rqp_record_commit_gives_no_transaction_for_another_scoped_target`, `rqp_record_commit_removes_when_host_is_not_the_host_of_u`, `rqp_record_commit_host_of_u_without_scheme_and_port`, `rqp_record_commit_removes_when_the_kind_or_the_base_differs`, `rqp_record_vary_delta_vary_needs_an_entry_of_s`.

Tests: `crates/rivqen-session/tests/rqp_record_commit.rs` (`rqp_record_commit_policy_*`, `rqp_record_freshness_*`).

<Badge type="info" text="DESIGN" /> **Arithmetic of rules 4 to 6 ([DL-182](/engineering/plan/decision-log), [DL-198](/engineering/plan/decision-log)).** Where RFC 9111 and RFC 5861 leave a choice, the cache takes the result that asks the server:

| Case | Result |
|---|---|
| No `max-age` and no `Expires` | Lifetime 0: no heuristic freshness |
| `Expires` without `Date`, or not after `Date` | Lifetime 0 |
| Freshness information that is not valid | Lifetime 0 |
| Age | `max(apparent_age, corrected_age_value)` plus the time in the cache (RFC 9111 §4.2.3); an absent `Age` is 0; an absent `Date` gives the apparent age 0 |
| `now` before the response time | Not fresh; revalidate; no stale use |
| Fresh | While the age is less than the lifetime |
| `ttl_seconds` of the manifest | The lifetime is the smaller value; the stale windows start at the end of that lifetime |
| Stale windows (`stale-while-revalidate`, `stale-if-error`) | Only with valid explicit freshness (`max-age`, or `Expires` with `Date`); stale for exactly N seconds is inside the window |
| `no-cache` or `must-revalidate` | No stale use (RFC 9111 §4.2.4) |
| `ttl_seconds` 0, or a route that the app marked sensitive | No `stale-while-revalidate` use: revalidate before the show ([DL-202](/engineering/plan/decision-log)) |

<Badge type="tip" text="FACT" /> **Code (WP-07 S1 T-03).** The module `policy` of `rivqen-cache` has these rules. Each function is pure and takes the time as an input (DL-183).

| Function | Rules |
|---|---|
| `freshness_lifetime` | The lifetime of the table above, then the smaller of it and `ttl_seconds` |
| `current_age` | The age of the table above; `None` when `now` is before the response time; each sum stops at the largest 64-bit value |
| `lookup_use` | `no-store` or `no-cache`: revalidate. No age: revalidate. Age less than the lifetime: rule 4. Inside `stale-while-revalidate` with explicit freshness, no `must-revalidate`, a `ttl_seconds` that is not 0 and a route that is not sensitive: rule 5. Else rule 8 |
| `serve_on_failure` | Rule 6 and §3 rule 2 |
| `store_decision` | Rule 1 for a full document, in this order: `no-store` (request or response), `Vary: *`, credentials without consent (R-CACHE-03): `authenticated_cache`, and for an RQP response also `valid_private` or `public` (H-150, DL-207, DL-213); legacy mode needs `authenticated_cache` only (CL-25), a status other than `200`. `private` and `no-cache` store |
| `legacy::legacy_cache_outcome` | Rule 7 (feature `legacy`), see below |
| `from_response_fields` | The freshness inputs of a stored response (WP-08 S3 T-02), see below |

<Badge type="tip" text="FACT" /> `from_response_fields(fields, request_time, response_time)` gives the `EntryPolicy` of a response with the parsers of §1.1: `Cache-Control` and `Age` of every line. For `Expires` and `Date` with several lines, every line of the name must give the same valid date (DL-228 item 8). Else `Expires` is not valid (already expired, RFC 9111 §5.3) and there is no `Date` (RFC 9111 §4.2.1). The times are the inputs. It sets no manifest member: `ttl_seconds` is `None` and `offline` is `false`. The legacy record (`rivqen_session::legacy::record::commit`) and the RQP record use it, so the two protocols have one rule. Tests: `crates/rivqen-cache/tests/policy_response.rs` (`policy_response_*`, with two property tests).

<Badge type="tip" text="FACT" /> A `5xx`, `408` or `429` gives the skip reason `TransientStatus`: the entry of the key stays (legacy client CL-18 item 1). Another status gives `Status`: the entry is removed.

<Badge type="tip" text="FACT" /> `legacy_cache_outcome` takes the `cache-offline` value and the result of `store_decision`. Order: `TransientStatus` keeps the entry; `Status` removes it (CL-44, CL-18 item 2); `http` removes the entry and disables the key for `unavailable_time_ms` (CL-19), also with `no-store`, `Vary: *` or credentials; another skip removes the entry (CL-15, CL-39); `true` and `store` commit (CL-25, CL-30); `false`, another value or no field removes the entry (CL-14, CL-15).

<Badge type="tip" text="FACT" /> **Tests.** `crates/rivqen-cache/tests/policy_matrix.rs` runs every row of the policy matrix `fixtures/cache/policy/` (`lookup.json`, `failure.json`, `store.json`, `legacy.json`; the legacy rows only with the feature `legacy`). It builds the inputs with the parsers of §1.1. `policy_freshness.rs` and `policy_store.rs` check each boundary on both sides. `policy_prop.rs` checks that `no-store` never stores, that the use of an entry only gets stricter as time passes, that a larger `ttl_seconds` never gives a stricter result, and that no input panics.

<Badge type="tip" text="FACT" /> **Types of these functions** (`crates/rivqen-cache/src/`).

| Name in the code | Kind | What it does |
|---|---|---|
| `header::CacheControl` | Struct | The directives that the cache uses, as flags and numbers: `no_store`, `no_cache`, `private`, `valid_private` (H-150, DL-207), `public`, `must_revalidate`, `max_age`, `stale_while_revalidate`, `stale_if_error` and `invalid_freshness` (the stale reading of RFC 9111 §4.2.1). `parse_cache_control` gives it |
| `policy::StoreInput` | Struct | The inputs of `store_decision`: `status`, `request` and `response` (`&CacheControl`), `vary`, `credentials`, `set_cookie`, `authenticated_cache` and `protocol` |
| `policy::StoreDecision` | Enum | `Store`, or `Skip(SkipReason)`. An entry of the key is removed after a `Skip`, except for `SkipReason::TransientStatus` |
| `header::CacheOffline` (feature `legacy`) | Enum | The value of `cache-offline`: `True`, `False` (also an absent field or any other value, CL-15, D-30), `Store`, `Http`. `parse_cache_offline` gives it |
| `policy::legacy::LegacyCacheOutcome` (feature `legacy`) | Struct | The result of `legacy_cache_outcome`: `commit` (bool), `remove_entry` (bool), `disable_key_ms` (`Option<u64>`) |

## 3. Sensitive content

1. The app can mark routes as **sensitive**. Sensitive routes never show stale content without a visible stale state.
2. `TLS_ERROR` never falls back to stale sensitive content.
3. Authenticated pages follow `R-CACHE-03`: off by default.

<Badge type="tip" text="FACT" /> `serve_on_failure` gives `false` for `Failure::Tls` on a route that the caller marks sensitive (rule 2). A network error on a sensitive route can serve the entry; the caller shows the stale state (rule 1). `store_decision` skips a credentialed exchange (credentials present or unknown, or `Set-Cookie`) unless `authenticated_cache` is on (rule 3). Tests: `policy_failure_tls_on_a_sensitive_route_never_serves`, `policy_store_credentials_skip_without_the_app_setting` and the rows `POL-FAILURE-008` to `-010` and `POL-STORE-011` to `-016`.

## 4. Invalidation triggers

| Trigger | Scope |
|---|---|
| Logout, account switch, tenant change | Whole partition (keys revoked) |
| The user or the app clears cookies or site data of a site (H-60) | All snapshots of that site, in every partition; all snapshots when all cookies or all site data are cleared |
| Language or region change (if part of the variant) | Entries with the old variant |
| App update with a new cache schema | All entries with old `schema_version` |
| Server purge signal (RQP) | Listed keys or path prefixes, after authentication |
| Push invalidation (RQP) | Listed pages → revalidate, not replace |
| `template-change: true` / new template revision | That page |
| Integrity failure | That entry |
| Quota exceeded | LRU entries in the same partition first |

## 5. Stampede control

1. Identical requests in the same partition share one network request.
2. Revalidation of one key runs once at a time.
3. Prefetch never runs on metered networks when data saver is on.

<Badge type="tip" text="FACT" /> Rule 1 is `rivqen_cache::inflight::InFlight` (`crates/rivqen-cache/src/inflight.rs`). The table keeps the requests in flight by request partition and key.

| Name in the code | What it does |
|---|---|
| `InFlight::join(partition, key, request)` | Adds a request. Gives `Join::Leader` when no request of that partition and key is in flight (this request goes to the network). Gives `Join::Follower(leader)` otherwise (wait for the result of the leader) |
| `InFlight::finish(partition, key)` | The leader ended. Removes the key and gives its followers in the order of their joins |
| `InFlight::cancel_partition(partition)` | Removes every key of a request partition (R-CACHE-04) and gives all its requests, the leader of each key first. The caller cancels them |

## 6. Quota and eviction

<Badge type="tip" text="FACT" /> The trigger "Quota exceeded" of section 4 uses `rivqen_cache::quota::plan_eviction`. Its input is a list of `quota::EntryUsage`: `partition`, `key`, `size_bytes` and `last_used_at` of each stored entry. The order of eviction is in [Storage and memory](/engineering/cache/storage#_4-memory-management). Source: `crates/rivqen-cache/src/quota.rs`.

## Related

- [Cache layers](/engineering/cache/)
- [Legacy protocol wire contract](/engineering/protocol/legacy-wire)
