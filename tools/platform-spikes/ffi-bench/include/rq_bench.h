/* SPDX-License-Identifier: Apache-2.0 */
/* SPDX-FileCopyrightText: The Rivqen Authors */

/*
 * C ABI of the WP-04 FFI benchmark (tools/platform-spikes/CONTRACT.md section 10).
 * Written by hand (DL-137: no cbindgen). The Rust tests header_matches_the_rust_values and
 * header_has_the_pointer_contracts check the codes, the declarations and the pointer
 * contracts against src/abi/c.rs.
 *
 * Handles: an RqBenchStream pointer is an opaque handle, never a memory address. It names a
 * stream (rq_bench_open, read direction) or a sink (rq_bench_open_sink, write direction).
 * A NULL, closed or unknown handle, or a handle of the other kind, gives RQ_BENCH_E_HANDLE;
 * closing twice is safe.
 * No function panics across the boundary (RQ_BENCH_E_PANIC instead).
 * Every function is thread-safe: one process-wide lock protects the handle table.
 *
 * Pointer contracts. They are the "# Safety" sections of the Rust functions. A call that
 * breaks one is undefined behavior, and the library cannot detect it:
 *   - s: any value. The library never dereferences it.
 *   - Every other pointer argument is NULL (the function then gives RQ_BENCH_E_NULL) or
 *     points to memory that is valid for reads or writes of the stated size and aligned for
 *     its type, for the whole call.
 *   - No other thread reads or writes that memory during the call.
 *   - The library keeps no pointer after the call returns.
 */

#ifndef RQ_BENCH_H
#define RQ_BENCH_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define RQ_BENCH_OK (0)
#define RQ_BENCH_END (1)
#define RQ_BENCH_E_HANDLE (-1)
#define RQ_BENCH_E_NULL (-2)
#define RQ_BENCH_E_ARG (-3)
#define RQ_BENCH_E_PANIC (-4)
#define RQ_BENCH_E_JNI (-5)
#define RQ_BENCH_E_DATA (-6)

typedef struct RqBenchStream RqBenchStream;

/* Opens the document of size bytes in chunks of chunk bytes (1..65536).
 * NULL for a bad argument or when 1024 streams are open. */
RqBenchStream *rq_bench_open(uint64_t size, uint32_t chunk);

/* Copies the next chunk (at most min(chunk, cap) bytes) into buf; *out_len gets its length.
 * RQ_BENCH_OK, RQ_BENCH_END (*out_len == 0) or a negative error; cap == 0 gives
 * RQ_BENCH_E_ARG. After an error the stream is where it was.
 * Safety: buf is NULL or valid for writes of cap bytes.
 * Safety: out_len is NULL or valid for one aligned size_t write.
 * Safety: buf and out_len do not overlap. */
int32_t rq_bench_read(RqBenchStream *s, uint8_t *buf, size_t cap, size_t *out_len);

/* Closes the stream: RQ_BENCH_OK, or RQ_BENCH_E_HANDLE when it is not open. */
int32_t rq_bench_close(RqBenchStream *s);

/* *out = bytes that the Rust side copied out of the stream or into the sink.
 * Safety: out is NULL or valid for one aligned uint64_t write. */
int32_t rq_bench_copied(RqBenchStream *s, uint64_t *out);

/* Writes the 32-byte SHA-256 of the document of size bytes to out; cap < 32 or a size above
 * the limit gives RQ_BENCH_E_ARG.
 * Safety: out is NULL or valid for writes of cap bytes. */
int32_t rq_bench_sha256(uint64_t size, uint8_t *out, size_t cap);

/* Write direction (WP-09 S1). */

/* Opens a sink for the document of size bytes in writes of at most chunk bytes (1..65536).
 * NULL for a bad argument or when 1024 streams and sinks are open. */
RqBenchStream *rq_bench_open_sink(uint64_t size, uint32_t chunk);

/* Copies len bytes from buf into the buffer of the sink during the call (one copy).
 * RQ_BENCH_OK when the sink took all of them; else nothing is copied. len must be 1..free,
 * where free is the unchecked room of the sink buffer (chunk bytes) and at most the rest of
 * the document: len == 0 gives RQ_BENCH_E_ARG, and so does a len above free. A NULL buf gives
 * RQ_BENCH_E_NULL (also with len == 0). After a failed check: RQ_BENCH_E_DATA.
 * The library keeps no pointer to buf after the call.
 * Safety: buf is NULL or valid for reads of len bytes.
 * Safety: buf does not point into memory that the library owns. */
int32_t rq_bench_write(RqBenchStream *s, const uint8_t *buf, size_t len);

/* Checks the written bytes that are not checked yet against the document rule (byte i is
 * (i * 31 + 7) mod 251), adds them to the SHA-256 of the sink and empties its buffer.
 * RQ_BENCH_OK, or RQ_BENCH_E_DATA for a wrong byte (then on every later call too). */
int32_t rq_bench_sink_check(RqBenchStream *s);

/* Writes the 32-byte SHA-256 of the received document to out when all size bytes are written
 * and checked. RQ_BENCH_E_ARG when cap < 32 or the document is not complete;
 * RQ_BENCH_E_DATA after a failed check.
 * Safety: out is NULL or valid for writes of cap bytes. */
int32_t rq_bench_sink_finish(RqBenchStream *s, uint8_t *out, size_t cap);

#ifdef __cplusplus
}
#endif

#endif /* RQ_BENCH_H */
