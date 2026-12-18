/* SPDX-License-Identifier: Apache-2.0 */
/* SPDX-FileCopyrightText: The Rivqen Authors */

/*
 * The C ABI byte channel of rivqen-ffi (WP-09 S1; ADR-002 option 3, ADR-009 option 1).
 * Planned API, not released: the names and values are a proposal for the ABI record (Q-A).
 * Written by hand (no generator). The Rust test ffi_header checks every constant, every
 * declaration and every "Safety:" line against crates/rivqen-ffi/src/abi/.
 *
 * Registry: an RqStreamRegistry pointer names a registry of streams that Rust code made.
 * The library reads it only during a call. A NULL registry gives RQ_STREAM_INVALID_ARGUMENT.
 *
 * Handle: a uint64_t that the registry gave for one stream. Any value is allowed: a closed,
 * unknown or forged handle gives RQ_STREAM_CLOSED (closing twice is safe).
 *
 * Status: 0 or more means that the stream can still give or take bytes later; a negative
 * status means that it never will, or that the call was wrong. A failure is never
 * RQ_STREAM_END. A capacity or a length of 0 is RQ_STREAM_INVALID_ARGUMENT, never
 * RQ_STREAM_PENDING.
 *
 * Out values: when the out pointer is not NULL, the function always writes it. It is the
 * byte count with RQ_STREAM_OK, the number of the catalog code (RQ_STREAM_ERROR_*) with
 * RQ_STREAM_FAILED, and 0 with every other status.
 *
 * No function panics across the boundary. After a caught panic every later call on the same
 * registry gives RQ_STREAM_PANIC (fail closed). Every function is thread-safe: one lock of
 * the registry serializes the calls. The library keeps no pointer after a call returns.
 *
 * Pointer contracts: the "Safety:" lines above each function. A call that breaks one is
 * undefined behavior, and the library cannot detect it.
 */

#ifndef RIVQEN_STREAM_H
#define RIVQEN_STREAM_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define RQ_ABI_VERSION_BASE (1u)
#define RQ_ABI_LEGACY_BIT (0x80000000u)

/* Status codes. */
#define RQ_STREAM_OK (0)
#define RQ_STREAM_END (1)
#define RQ_STREAM_PENDING (2)
#define RQ_STREAM_CLOSED (-1)
#define RQ_STREAM_FAILED (-2)
#define RQ_STREAM_INVALID_ARGUMENT (-3)
#define RQ_STREAM_PANIC (-4)

/* The numbers of the catalog codes (the out value of RQ_STREAM_FAILED). */
#define RQ_STREAM_ERROR_PROTOCOL_UNSUPPORTED (1)
#define RQ_STREAM_ERROR_MANIFEST_INVALID (2)
#define RQ_STREAM_ERROR_PATCH_INVALID (3)
#define RQ_STREAM_ERROR_INTEGRITY_ERROR (4)
#define RQ_STREAM_ERROR_PATCH_CONTENT_REJECTED (5)
#define RQ_STREAM_ERROR_RQP_MARKUP_LIMIT (6)
#define RQ_STREAM_ERROR_CACHE_CORRUPTED (7)
#define RQ_STREAM_ERROR_AUTH_PARTITION_CHANGED (8)
#define RQ_STREAM_ERROR_TLS_ERROR (9)
#define RQ_STREAM_ERROR_ORIGIN_NOT_ALLOWED (10)
#define RQ_STREAM_ERROR_WEBVIEW_CAPABILITY_MISSING (11)
#define RQ_STREAM_ERROR_TRANSPORT_DISCONNECTED (12)
#define RQ_STREAM_ERROR_MEMORY_BUDGET_EXCEEDED (13)
#define RQ_STREAM_ERROR_PATCH_TOO_LARGE (14)
#define RQ_STREAM_ERROR_DOCUMENT_TOO_LARGE (15)
#define RQ_STREAM_ERROR_TIMEOUT_FIRST_BYTE (16)
#define RQ_STREAM_ERROR_TIMEOUT_TOTAL (17)
#define RQ_STREAM_ERROR_INTERNAL_ERROR (18)
#define RQ_STREAM_ERROR_CONFIG_INVALID (19)
#define RQ_STREAM_ERROR_STORAGE_UNAVAILABLE (20)

typedef struct RqStreamRegistry RqStreamRegistry;

/* Copies at most min(cap, maxChunkBytes) bytes of the stream to the start of buf (one copy).
 * RQ_STREAM_OK (*out_len = the count, 1 or more), RQ_STREAM_PENDING (no byte now and no end),
 * RQ_STREAM_END (the document is complete and read; also on every later call),
 * RQ_STREAM_FAILED (*out_len = the catalog number; never END after it), RQ_STREAM_CLOSED.
 * RQ_STREAM_INVALID_ARGUMENT for a NULL buf or out_len, cap == 0 or cap > PTRDIFF_MAX; the
 * stream then does not change.
 * Safety: registry is NULL or points to a live registry that Rust code made, for the whole call.
 * Safety: buf is NULL or valid for writes of cap bytes.
 * Safety: buf does not point into the registry or into the buffer of a stream.
 * Safety: out_len is NULL or valid for one aligned size_t write.
 * Safety: buf and out_len do not overlap.
 * Safety: No other thread reads or writes buf or out_len during the call. */
int32_t rq_stream_read(const RqStreamRegistry *registry, uint64_t handle, uint8_t *buf, size_t cap, size_t *out_len);

/* Copies the first bytes of buf that fit into the stream (at most len; one copy).
 * RQ_STREAM_OK (*out_taken = the count, 1 or more; less than len when the stream is nearly
 * full), RQ_STREAM_PENDING (the stream is full: write again after the next read),
 * RQ_STREAM_END (the stream is complete and takes no byte), RQ_STREAM_FAILED
 * (*out_taken = the catalog number), RQ_STREAM_CLOSED.
 * RQ_STREAM_INVALID_ARGUMENT for a NULL buf or out_taken, len == 0 or len > PTRDIFF_MAX; the
 * stream then does not change.
 * Safety: registry is NULL or points to a live registry that Rust code made, for the whole call.
 * Safety: buf is NULL or valid for reads of len initialized bytes.
 * Safety: buf does not point into the registry or into the buffer of a stream.
 * Safety: out_taken is NULL or valid for one aligned size_t write.
 * Safety: buf and out_taken do not overlap.
 * Safety: No other thread writes buf, or reads or writes out_taken, during the call. */
int32_t rq_stream_write(const RqStreamRegistry *registry, uint64_t handle, const uint8_t *buf, size_t len, size_t *out_taken);

/* Closes the stream and drops its buffer; the handle is never valid again.
 * RQ_STREAM_OK, or RQ_STREAM_CLOSED for a closed or unknown handle.
 * Safety: registry is NULL or points to a live registry that Rust code made, for the whole call. */
int32_t rq_stream_close(const RqStreamRegistry *registry, uint64_t handle);

/* *out_len = the bytes that the next read can give now (at most maxChunkBytes).
 * RQ_STREAM_OK (also with 0 at the end: this function never gives RQ_STREAM_END),
 * RQ_STREAM_FAILED (*out_len = the catalog number), RQ_STREAM_CLOSED,
 * RQ_STREAM_INVALID_ARGUMENT for a NULL out_len.
 * Safety: registry is NULL or points to a live registry that Rust code made, for the whole call.
 * Safety: out_len is NULL or valid for one aligned size_t write.
 * Safety: No other thread reads or writes out_len during the call. */
int32_t rq_stream_available(const RqStreamRegistry *registry, uint64_t handle, size_t *out_len);

#ifdef __cplusplus
}
#endif

#endif /* RIVQEN_STREAM_H */
