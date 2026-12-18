# Streaming

Streaming lets the WebView start to parse and render HTML before the full document arrives. This page defines how the core and the adapters move document bytes with bounded memory.

**Status:** <Badge type="tip" text="FACT" /> for the crate `rivqen-stream` (§3, §6; WP-09 S1). <Badge type="info" text="DESIGN" /> for the bridge stream and the platform parts (§2, §4; the SDKs, WP-10 and WP-11). Since WP-09 S2 the engine object of the FFI carries every document and request body in a `DocumentStream` ([FFI boundary](/engineering/core/ffi) §8, §10); the RQP full document stays buffered until `decide` (ADR-018, H-170). <Badge type="warning" text="RESEARCH" /> The copy cost of the direction into the core is measured in WP-09 S1 (T-04); the device check is H-165.

[[toc]]

## 1. The upstream idea

<Badge type="tip" text="FACT" /> Upstream VasSonic on Android starts the network read before the WebView is ready. When the WebView asks for the main document, the SDK returns a stream that first replays the bytes already read into memory, then continues with the rest of the live network stream. See [legacy client behavior](/engineering/protocol/legacy-client).

Rivqen keeps this behavior and adds limits, cancellation and metrics.

## 2. The bridge stream

The diagram shows how the document bytes flow when the network is faster than the WebView start.

```mermaid
flowchart TD
  Net[Network body] --> Buf[Bounded prefix buffer]
  Buf --> Tee{WebView ready?}
  Tee -- No --> Buf
  Tee -- Yes --> Out[Bridge stream to WebView]
  Net -->|after prefix| Out
  Out --> Parse[Template split in core]
```

| Phase | Behavior |
|---|---|
| Before WebView ready | Read network chunks into the prefix buffer, up to `limits.prefixBufferBytes`. When the buffer is full, stop reading (backpressure). |
| WebView asks for the document | Return a stream: prefix bytes first, then live network chunks. |
| During streaming | Each chunk also goes to the core (by reference when possible) for template split and integrity. |
| Completion | The core validates the full document, then commits the cache. |
| Cancel | The adapter closes the network stream and the WebView stream. The core drops the buffer. |

## 3. Pull into a buffer of the caller

[ADR-009](/engineering/architecture/adr/ADR-009-streaming-abi) recommends option 1: the reader pulls bytes into a buffer that it owns. One [`DocumentStream`](#_6-the-crate-rivqen-stream) holds the bytes of one document between the producer (the network body, or a document that the core holds) and the reader (the WebView, through the byte channel of the [FFI boundary](/engineering/core/ffi)).

| Rule | Detail |
|---|---|
| Ownership | <Badge type="tip" text="FACT" /> The caller owns every buffer that it passes to `write` and `read`. The stream owns its pending bytes. No call keeps a reference to a buffer of the caller (ADR-009 item 1). |
| Pull | <Badge type="tip" text="FACT" /> The reader calls `read(buf)`. The stream copies bytes to the start of `buf` during the call and gives the count. The stream never pushes a chunk and never calls the adapter (item 2). |
| No bytes yet | <Badge type="tip" text="FACT" /> With no byte and no end, `read` gives `Pending` and never blocks. The adapter waits for the next network event (item 3). |
| Chunk size | <Badge type="tip" text="FACT" /> One `read` gives at most `min(buf.len(), maxChunkBytes)` bytes. <Badge type="info" text="DESIGN" /> The WebView sets the block size; the default chunk of the adapter is 16 KiB, within 8 to 64 KiB (item 4). |
| Backpressure | <Badge type="tip" text="FACT" /> `write` takes only the bytes that fit and gives the count; `free()` gives the room. Pending bytes are at most `prefixBufferBytes + maxChunkBytes` (item 6). <Badge type="info" text="DESIGN" /> When `free()` is 0, the adapter stops the network read. |
| Errors | <Badge type="tip" text="FACT" /> `fail(code)` drops the pending bytes. Every later `read` gives `Failed(code)`, never `End`: a body that ends early never looks like a complete document (item 5). |
| Order | <Badge type="tip" text="FACT" /> The bytes come out in the order of the `write` calls. The stream has one reader (item 7). The stream has no sequence number. <Badge type="tip" text="FACT" /> The byte channel has no sequence number either ([ADR-019](/engineering/architecture/adr/ADR-019-ffi-abi) §3 item 7, Accepted, H-171). |
| Copies | <Badge type="tip" text="FACT" /> `write` copies each byte once into the stream; `read` copies each byte once out of it. `copied_bytes()` counts both, so one document byte that goes in and out counts 2. <Badge type="info" text="DESIGN" /> The FFI reports this count as the metric `ffi_copy_bytes` (one copy per direction across the boundary, [ADR-002](/engineering/architecture/adr/ADR-002-ffi-technology)). Do not claim "zero copy" without a measurement. |

<Badge type="tip" text="FACT" /> The engine uses the prefix bound for live intercepts and network input. A complete document already has a size limit in the core. The stream takes its allocation with `VecDeque::from` and counts only the bytes read out. A discarded input byte adds no copy. See [FFI boundary §8](/engineering/core/ffi#_8-the-byte-channel).

## 4. Platform constraints

| Platform | Mechanism | Constraint |
|---|---|---|
| Android | `WebViewClient.shouldInterceptRequest` returns a `WebResourceResponse` with an `InputStream` <Badge type="tip" text="FACT" /> | The callback runs on a WebView background thread; the stream read blocks that thread. Redirects and some headers need care. |
| iOS | No public interception of `https` main-frame loads in `WKWebView` <Badge type="tip" text="FACT" /> | True streaming of a fetched main document may be impossible. See [iOS SDK](/engineering/platforms/ios) and ADR-003. |
| Web | Browser does the streaming | The web SDK does not stream documents; it applies updates. |

## 5. Verification

<Badge type="tip" text="FACT" /> The crate `rivqen-stream` has these tests (`crates/rivqen-stream/tests/stream_rules.rs`, `tests/stream_props.rs`, and the unit tests in `src/stream.rs`). Run them with `cargo test -p rivqen-stream`.

| Check | Tests |
|---|---|
| The bytes read equal the bytes written, in order, for any write size, any `buf` size and any interleaving (ADR-009 verification 1) | `stream_prop_bytes_equal_for_any_split`, `stream_read_keeps_order_across_wrap`, `stream_write_takes_what_fits_in_order` |
| Pending bytes never exceed `prefixBufferBytes + maxChunkBytes` with a slow reader; the stream never asks for more memory than the bound; the allocator may round up (verification 3) | `stream_prop_bound_holds`, `stream_bound_default_limits`, `stream_bound_is_prefix_plus_chunk`, `stream_bound_sum_saturates`, `stream_bound_capacity_never_above_bound`, `stream_bound_buffer_grows_only_on_write` |
| A failure is never an end (verification 2) | `stream_prop_fail_never_end`, `stream_fail_never_end`, `stream_fail_after_finish_before_end`, `stream_fail_after_finish_with_no_byte_left`, `stream_fail_and_close_free_the_buffer`, `stream_new_zero_chunk_fails_closed` |
| `write` takes only what fits; 0 when full, finished, failed or closed | `stream_write_full_gives_zero`, `stream_write_empty_slice_gives_zero`, `stream_write_after_finish_gives_zero`, `stream_write_after_fail_gives_zero`, `stream_write_after_close_gives_zero` |
| `read` gives 1 to `min(buf.len(), maxChunkBytes)` bytes; an empty `buf` gives `Pending` | `stream_read_at_most_max_chunk`, `stream_read_at_most_buf_len`, `stream_read_at_most_pending`, `stream_read_empty_buf_gives_pending_when_bytes_wait`, `stream_read_available_matches_next_read` |
| `Pending` when open and empty; `End` only after `finish` and the last byte, then for ever | `stream_end_pending_when_open_and_empty`, `stream_end_only_after_the_last_byte`, `stream_end_for_ever`, `stream_end_then_fail_keeps_end` |
| `close` drops the buffer and is idempotent | `stream_close_drops_the_buffer`, `stream_close_twice_is_the_same`, `stream_close_wins_over_every_state`, `stream_close_then_finish_or_fail_changes_nothing` |
| The copy counter | `stream_copied_bytes_counts_write_and_read_once`, `stream_copied_bytes_saturates` |
| No panic on any call order, also after `close`, with a zero chunk or a huge prefix | `stream_prop_no_panic` |
| `Debug` writes no document byte | `stream_debug_exact_text` |
| Other | `stream_limits_as_given`, `copy_into_takes_front_then_back` |

<Badge type="info" text="DESIGN" /> Not in the crate; the sessions and the FFI prove them (WP-09 S2 and later):

- Fault test: a truncated network stream leads to `Fallback`, and no cache commit.
- On a device (ADR-009 verification 5, WP-10).

<Badge type="tip" text="FACT" /> Through the byte channel of the FFI (WP-09 S1 T-06): the bytes equal for any chunk and capacity (`ffi_stream_prop_bytes_equal`), and no panic on any call order (`ffi_stream_prop_any_call_order_no_panic`), also under Miri ([FFI boundary](/engineering/core/ffi) §8).

<Badge type="tip" text="FACT" /> The stream properties run 512 cases on the host and 4 under Miri. The `stream_read_uninit_*` tests check fresh storage, terminal states, copy counts and discarded input. The FFI test reads a fresh allocation under Miri.

## 6. The crate `rivqen-stream`

<Badge type="tip" text="FACT" /> The crate is sans-I/O and has `#![forbid(unsafe_code)]`. No call blocks. Sources: `crates/rivqen-stream/src/stream.rs` (the stream), `crates/rivqen-stream/src/types.rs` (the value types). The API is not released.

### 6.1 Public items

| Name in the code | Kind | What it does |
|---|---|---|
| `DocumentStream` | struct | One bounded stream of one document, one producer, one reader |
| `DocumentStream::new(limits)` | function | An open, empty stream. It allocates no buffer before the first `write`. With `max_chunk_bytes == 0` the stream starts in `Failed(ConfigInvalid)` |
| `DocumentStream::from_document(bytes, max_chunk_bytes)` | function | Transfer a size-checked `Vec<u8>` into a finished stream. The stream reuses the allocation. A zero chunk gives `Failed(ConfigInvalid)` |
| `DocumentStream::discard_input()` | reader | Drop all pending input and accept further writes without storage while open (DL-262) |
| `DocumentStream::read_uninit(buf)` | reader | Same outcomes as `read` for a slice of `MaybeUninit<u8>`. Only `Bytes(n)` writes data, in the first `n` bytes (H-174) |
| `DocumentStream::limits()` | accessor | The limits of `new`. For a complete document the bound covers the original allocation and at least one chunk |
| `DocumentStream::state()` | accessor | The `StreamState` |
| `DocumentStream::write(bytes)` | producer | Takes the first bytes that fit, gives the count; 0 when the stream is not open or is full |
| `DocumentStream::free()` | producer | The bytes that a `write` can take now; 0 when the stream is not open |
| `DocumentStream::finish()` | producer | The document is complete; only an open stream changes |
| `DocumentStream::fail(code)` | producer | The document failed; drops the pending bytes (see §6.2 for when it has no effect) |
| `DocumentStream::read(buf)` | reader | Copies at most `min(buf.len(), max_chunk_bytes)` bytes to the start of `buf`; gives a `ReadOutcome` |
| `DocumentStream::available()` | reader | The bytes that one `read` can give now: the pending bytes, at most `max_chunk_bytes` |
| `DocumentStream::close()` | reader | Drops the buffer; idempotent |
| `DocumentStream::copied_bytes()` | accessor | Bytes that `write` and `read` copied, saturating at `u64::MAX` |
| `StreamLimits { prefix_buffer_bytes, max_chunk_bytes }` | struct | The two limits of one stream (`prefixBufferBytes`, `maxChunkBytes` of [resource limits](/engineering/core/resource-limits)); the session builds it from the checked engine configuration |
| `ReadOutcome::Bytes(n)` | variant | `n` bytes (1 or more) are at the start of the buffer |
| `ReadOutcome::Pending` | variant | No byte can go into the buffer now and no end |
| `ReadOutcome::End` | variant | Every byte of the complete document was read; every later read gives `End` |
| `ReadOutcome::Failed(code)` | variant | The producer failed with this catalog code; every later read gives the same value |
| `ReadOutcome::Closed` | variant | The reader closed the stream; every later read gives `Closed` |
| `StreamState::Open` | variant | The producer can write |
| `StreamState::Finished` | variant | The producer finished; the reader can still read pending bytes. The state stays `Finished` after the reader got `End` |
| `StreamState::Failed(code)` | variant | The producer failed with this catalog code |
| `StreamState::Closed` | variant | The reader closed the stream; the buffer is dropped |

### 6.2 Rules

1. **Bound.** The bound is `prefix_buffer_bytes + max_chunk_bytes` (a saturating sum). The pending bytes and the capacity of the buffer are never above the bound. The buffer grows only in `write`: the capacity doubles, but never above the bound. `fail` and `close` free the buffer.
2. **`read` order of checks.** `Closed` gives `Closed`. `Failed(code)` gives `Failed(code)`. No pending byte gives `End` after `finish`, else `Pending`. Pending bytes and an empty `buf` give `Pending`. Else `Bytes(n)`.
3. **`fail` has an effect** on an open stream, and on a finished stream whose reader did not get `End` yet: the core checks the whole document after `finish`, and a failed check must reach the reader as an error. `fail` has no effect on a failed stream (the first code stays), on a closed stream, and after the reader got `End` (an `End` stays an `End`).
4. **`close` wins.** `close` changes every state to `Closed`. After `close`, `finish` and `fail` have no effect.
5. **Fail closed.** `max_chunk_bytes == 0` gives a stream that starts in `Failed(ConfigInvalid)`: no `read` could give a byte, so the reader would wait for ever (INV-05). When the allocator refuses to grow the buffer, `write` gives 0 and the stream fails with `MemoryBudgetExceeded`.
6. **`Debug`** writes the state, `end_read`, the pending count, the bound, `copied_bytes` and the limits, never a document byte. Example: `DocumentStream { state: Open, end_read: false, pending: 4, bound: 12, copied_bytes: 12, limits: StreamLimits { prefix_buffer_bytes: 8, max_chunk_bytes: 4 } }`.

## Related

- [FFI boundary](/engineering/core/ffi)
- [Resource limits](/engineering/core/resource-limits)
- [ADR-009](/engineering/architecture/adr/#adr-009)
