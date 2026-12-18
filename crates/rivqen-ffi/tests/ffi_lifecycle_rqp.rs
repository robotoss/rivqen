// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! Lifecycle suite, Rust layer, RQP without a store (ADR-019 verification
//! 1; WP-09 S2 T-05). The body bytes go through the C export
//! `rq_stream_write`, as the SDK writes them. Miri runs this file
//! (`-Zmiri-strict-provenance`): no store, no file, no thread.

#![allow(
    unsafe_code,
    clippy::unwrap_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects
)]

use std::ptr;
use std::sync::Arc;

use rivqen_ffi::abi::status::{END, FAILED, OK, PENDING, error_number};
use rivqen_ffi::abi::{rq_stream_close, rq_stream_read, rq_stream_write};
use rivqen_ffi::control::{
    FfiAction, FfiCredentials, FfiEngine, FfiErrorCode, FfiEvent, FfiField, FfiHttpFailureKind,
    FfiNow, FfiOpenRequest, FfiOutcome, FfiPressureLevel, FfiResponseHead, FfiSession,
    FfiSessionActions, ffi_abi_version, ffi_default_engine_config,
};
use rivqen_model::error::ErrorCode;

const ORIGIN: &str = "https://shop.example.com";
const URL: &str = "https://shop.example.com/catalog";

fn now(mono_ms: u64) -> FfiNow {
    FfiNow {
        mono_ms,
        wall_s: 1_800_000_000,
    }
}

fn engine() -> Arc<FfiEngine> {
    let mut config = ffi_default_engine_config();
    config.rqp_allowlist = vec![ORIGIN.to_owned()];
    FfiEngine::new(config, ffi_abi_version(), None).unwrap()
}

fn open(engine: &FfiEngine) -> FfiSessionActions {
    let request = FfiOpenRequest {
        url: URL.to_owned(),
        anonymous: false,
        network_valid: true,
        platform_fields: vec![FfiField {
            name: "x-platform".to_owned(),
            value: "1".to_owned(),
        }],
    };
    engine
        .open(now(0), request, vec![7; 32], vec![1; 32], Some(vec![9; 16]))
        .unwrap()
}

/// The request id and the body stream of the one request in `actions`.
fn request_of(actions: &[FfiAction]) -> (u64, u64) {
    let sends: Vec<_> = actions
        .iter()
        .filter_map(|a| match a {
            FfiAction::SendHttpRequest {
                request,
                body_stream,
                fallback: false,
                ..
            } => Some((*request, *body_stream)),
            _ => None,
        })
        .collect();
    assert_eq!(sends.len(), 1, "{actions:?}");
    sends[0]
}

/// Writes `bytes` into the input stream as the SDK does.
fn write(engine: &FfiEngine, stream: u64, bytes: &[u8]) -> (i32, usize) {
    let mut n = 0;
    // SAFETY: the registry lives as long as `engine`, which outlives the
    // call; `bytes` is valid for `len` reads; `n` is a live local.
    let status = unsafe {
        rq_stream_write(
            ptr::from_ref(engine.registry()),
            stream,
            bytes.as_ptr(),
            bytes.len(),
            &raw mut n,
        )
    };
    (status, n)
}

fn head(request: u64) -> FfiEvent {
    FfiEvent::HttpResponseHead {
        head: FfiResponseHead {
            request,
            status: 200,
            fields: vec![FfiField {
                name: "content-type".to_owned(),
                value: "text/html".to_owned(),
            }],
            final_url: URL.to_owned(),
            redirected: false,
            fields_visible: true,
            credentials: FfiCredentials::Absent,
        },
    }
}

fn live(engine: &FfiEngine) -> usize {
    engine.registry().live_streams().unwrap()
}

fn plain_fallback(actions: &[FfiAction]) {
    assert_eq!(
        actions,
        [
            FfiAction::LoadNormally {
                url: URL.to_owned()
            },
            FfiAction::Result {
                outcome: FfiOutcome::Fallback { code: None },
                error: None,
                legacy: None
            },
            FfiAction::SessionClosed
        ]
    );
}

#[test]
fn ffi_lifecycle_rqp_open_events_close_then_cancel() {
    let engine = engine();
    let out = open(&engine);
    assert_eq!(
        out.session,
        FfiSession {
            id: 1,
            generation: 0
        }
    );
    let (request, stream) = request_of(&out.actions);
    assert_eq!(live(&engine), 1);
    let after_head = engine.handle(now(1), out.session, head(request)).unwrap();
    assert!(
        after_head
            .iter()
            .all(|a| matches!(a, FfiAction::ScheduleTimer { .. })),
        "{after_head:?}"
    );
    assert_eq!(write(&engine, stream, b"<p>plain page</p>"), (OK, 17));
    let body = engine
        .handle(now(2), out.session, FfiEvent::HttpBodyAvailable { request })
        .unwrap();
    assert_eq!(body, []);
    let end = engine
        .handle(now(3), out.session, FfiEvent::HttpCompleted { request })
        .unwrap();
    plain_fallback(&end);
    assert_eq!(live(&engine), 0, "the input stream went at the end");
    // After the close: nothing, then the cancel frees the entry.
    for event in [
        FfiEvent::WebViewReady,
        FfiEvent::HttpCompleted { request },
        FfiEvent::Tick {
            deadline_ms: 1 << 40,
        },
    ] {
        assert_eq!(engine.handle(now(4), out.session, event).unwrap(), []);
    }
    assert_eq!(engine.session_count(), 1);
    assert_eq!(engine.cancel(now(5), out.session).unwrap(), []);
    assert_eq!(engine.cancel(now(5), out.session).unwrap(), []);
    assert_eq!(engine.session_count(), 0);
    assert_eq!(engine.tokens().len(), 0);
    assert_eq!(engine.take_log(64).unwrap().records, []);
}

#[test]
fn ffi_lifecycle_rqp_a_full_input_stream_drains_on_body_available() {
    let engine = engine();
    let out = open(&engine);
    let (request, stream) = request_of(&out.actions);
    drop(engine.handle(now(1), out.session, head(request)).unwrap());
    let limits = ffi_default_engine_config().limits;
    let bound = usize::try_from(limits.prefix_buffer_bytes + limits.max_chunk_bytes).unwrap();
    let body = vec![b'a'; bound + 10];
    assert_eq!(write(&engine, stream, &body), (OK, bound));
    assert_eq!(write(&engine, stream, &body[bound..]), (PENDING, 0));
    let drained = engine
        .handle(now(2), out.session, FfiEvent::HttpBodyAvailable { request })
        .unwrap();
    assert!(
        drained
            .iter()
            .all(|a| matches!(a, FfiAction::ScheduleTimer { .. })),
        "{drained:?}"
    );
    assert_eq!(write(&engine, stream, &body[bound..]), (OK, 10));
    let end = engine
        .handle(now(3), out.session, FfiEvent::HttpCompleted { request })
        .unwrap();
    plain_fallback(&end);
}

#[test]
fn ffi_lifecycle_rqp_a_failed_request_closes_its_stream() {
    let engine = engine();
    let out = open(&engine);
    let (request, _) = request_of(&out.actions);
    let failed = engine
        .handle(
            now(1),
            out.session,
            FfiEvent::HttpFailed {
                request,
                kind: FfiHttpFailureKind::Connection,
            },
        )
        .unwrap();
    assert_eq!(failed.last(), Some(&FfiAction::SessionClosed), "{failed:?}");
    assert!(failed.contains(&FfiAction::LoadNormally {
        url: URL.to_owned()
    }));
    assert_eq!(live(&engine), 0);
}

#[test]
fn ffi_lifecycle_rqp_reload_gives_the_next_generation_and_drops_the_old_one() {
    let engine = engine();
    let out = open(&engine);
    let (old_request, old_stream) = request_of(&out.actions);
    let reloaded = engine
        .reload(now(1), out.session, Some(vec![5; 16]), true)
        .unwrap();
    assert_eq!(
        reloaded.session,
        FfiSession {
            id: out.session.id,
            generation: 1
        }
    );
    let (new_request, new_stream) = request_of(&reloaded.actions);
    assert_ne!(new_request, old_request);
    assert_ne!(new_stream, old_stream);
    assert_eq!(live(&engine), 1, "the old input stream went");
    assert_eq!(
        write(&engine, old_stream, b"x"),
        (rivqen_ffi::abi::status::CLOSED, 0)
    );
    // The old generation reaches nothing.
    assert_eq!(
        engine
            .handle(
                now(2),
                out.session,
                FfiEvent::HttpCompleted {
                    request: old_request
                }
            )
            .unwrap(),
        []
    );
    assert_eq!(
        engine.reload(now(2), out.session, None, true).unwrap(),
        FfiSessionActions {
            session: out.session,
            actions: Vec::new()
        }
    );
    drop(
        engine
            .handle(now(3), reloaded.session, head(new_request))
            .unwrap(),
    );
    let end = engine
        .handle(
            now(3),
            reloaded.session,
            FfiEvent::HttpCompleted {
                request: new_request,
            },
        )
        .unwrap();
    plain_fallback(&end);
}

#[test]
fn ffi_lifecycle_rqp_navigation_cancelled_is_cancel() {
    let engine = engine();
    let out = open(&engine);
    let cancelled = engine
        .handle(now(1), out.session, FfiEvent::NavigationCancelled)
        .unwrap();
    // FSM-04: no normal load after a cancel.
    assert!(
        !cancelled
            .iter()
            .any(|a| matches!(a, FfiAction::LoadNormally { .. })),
        "{cancelled:?}"
    );
    assert_eq!(cancelled.last(), Some(&FfiAction::SessionClosed));
    assert_eq!(engine.session_count(), 0);
    assert_eq!(live(&engine), 0);
}

#[test]
fn ffi_lifecycle_rqp_memory_pressure_stops_a_buffering_session() {
    let engine = engine();
    let out = open(&engine);
    let groups = engine
        .on_memory_pressure(now(1), FfiPressureLevel::Critical)
        .unwrap();
    assert_eq!(groups.len(), 1, "{groups:?}");
    assert_eq!(groups[0].session, out.session);
    assert!(groups[0].actions.iter().any(|a| matches!(
        a,
        FfiAction::Result {
            error: Some(FfiErrorCode::MemoryBudgetExceeded),
            ..
        }
    )));
    assert_eq!(groups[0].actions.last(), Some(&FfiAction::SessionClosed));
    assert_eq!(live(&engine), 0);
}

#[test]
fn ffi_lifecycle_rqp_request_carries_the_field_lines_of_the_core() {
    // A default-build check of `map::fields` (core field lines out).
    let engine = engine();
    let out = open(&engine);
    let fields = out
        .actions
        .iter()
        .find_map(|a| match a {
            FfiAction::SendHttpRequest { fields, .. } => Some(fields.clone()),
            _ => None,
        })
        .unwrap();
    let lines: Vec<(&str, &str)> = fields
        .iter()
        .map(|f| (f.name.as_str(), f.value.as_str()))
        .collect();
    // The field lines of the RQP request (negotiation §6.1), in the order
    // of the core: the map keeps each name, value and the order.
    assert_eq!(
        lines,
        [
            ("rq-version", "1"),
            ("rq-capabilities", "(block-patch)"),
            ("accept", "text/html")
        ]
    );
}

// ------------------------------------------- DL-273, DL-277 (RQP)

/// The full page of `FX-RQ-C05-TYPE-UPPERCASE` (an RQP first visit).
const PAGE: &[u8] =
    include_bytes!("../../../fixtures/rqp/protocol/FX-RQ-C05-TYPE-UPPERCASE/response.body");

fn page_head(request: u64) -> FfiEvent {
    let field = |name: &str, value: &str| FfiField {
        name: name.to_owned(),
        value: value.to_owned(),
    };
    FfiEvent::HttpResponseHead {
        head: FfiResponseHead {
            request,
            status: 200,
            fields: vec![
                field("content-type", "text/html; charset=utf-8"),
                field("rq-version", "1"),
                field("etag", "\"r1.RdZd06nCaPfKHlfMbqXINPA1sGSJ58jvWVRWF94FDz8\""),
                field("cache-control", "no-cache"),
            ],
            final_url: URL.to_owned(),
            redirected: false,
            fields_visible: true,
            credentials: FfiCredentials::Absent,
        },
    }
}

/// An RQP first visit of `URL` (the manifest of the page binds it) in the partition of 32 bytes `partition`,
/// with no store: the engine shows the full page. The session and the
/// `LoadDocument` stream.
fn document(engine: &FfiEngine, partition: u8) -> (FfiSession, u64) {
    let request = FfiOpenRequest {
        url: URL.to_owned(),
        anonymous: false,
        network_valid: true,
        platform_fields: Vec::new(),
    };
    let out = engine
        .open(
            now(0),
            request,
            vec![partition; 32],
            vec![1; 32],
            Some(vec![9; 16]),
        )
        .unwrap();
    let (request, stream) = request_of(&out.actions);
    drop(
        engine
            .handle(now(1), out.session, page_head(request))
            .unwrap(),
    );
    assert_eq!(write(engine, stream, PAGE), (OK, PAGE.len()));
    let end = engine
        .handle(now(2), out.session, FfiEvent::HttpCompleted { request })
        .unwrap();
    let docs: Vec<_> = end
        .iter()
        .filter_map(|a| match a {
            FfiAction::LoadDocument { stream, .. } => Some(*stream),
            _ => None,
        })
        .collect();
    assert_eq!(docs.len(), 1, "{end:?}");
    (out.session, docs[0])
}

/// Reads `stream` until a status other than `OK`: the bytes, the status
/// and the count or error number of the last call.
fn read_all(engine: &FfiEngine, stream: u64) -> (Vec<u8>, i32, usize) {
    let mut out = Vec::new();
    let mut buf = [0u8; 256];
    loop {
        let mut n = 0;
        // SAFETY: as in `write`, with `buf` valid for `len` writes.
        let status = unsafe {
            rq_stream_read(
                ptr::from_ref(engine.registry()),
                stream,
                buf.as_mut_ptr(),
                buf.len(),
                &raw mut n,
            )
        };
        if status != OK {
            return (out, status, n);
        }
        out.extend_from_slice(&buf[..n]);
    }
}

fn close(engine: &FfiEngine, stream: u64) -> i32 {
    // SAFETY: as in `write`.
    unsafe { rq_stream_close(ptr::from_ref(engine.registry()), stream) }
}

/// The result of a read of a stream that failed with
/// `AUTH_PARTITION_CHANGED` before its first byte.
fn auth_failed() -> (Vec<u8>, i32, usize) {
    (
        Vec::new(),
        FAILED,
        error_number(ErrorCode::AuthPartitionChanged),
    )
}

#[test]
fn ffi_lifecycle_rqp_partition_change_fails_the_unread_outputs_of_the_partition() {
    let engine = engine();
    // Partition 7: an open navigation with an unread page, one with a page
    // read to END, a cancelled one with an unread page. Partition 8: an
    // open and a cancelled navigation with unread pages.
    let (_, unread) = document(&engine, 7);
    let (_, read) = document(&engine, 7);
    let (gone, cancelled) = document(&engine, 7);
    let (_, other) = document(&engine, 8);
    let (gone_other, cancelled_other) = document(&engine, 8);
    assert_eq!(read_all(&engine, read), (PAGE.to_vec(), END, 0));
    drop(engine.cancel(now(3), gone).unwrap());
    drop(engine.cancel(now(3), gone_other).unwrap());
    drop(engine.on_partition_changed(now(4), vec![7; 32]).unwrap());
    // DL-273 and DL-277: no page of the old account shows after the change.
    assert_eq!(read_all(&engine, unread), auth_failed());
    assert_eq!(read_all(&engine, cancelled), auth_failed());
    // A reader that saw END keeps END; partition 8 keeps its pages.
    assert_eq!(read_all(&engine, read), (Vec::new(), END, 0));
    assert_eq!(read_all(&engine, other), (PAGE.to_vec(), END, 0));
    assert_eq!(read_all(&engine, cancelled_other), (PAGE.to_vec(), END, 0));
    for stream in [unread, read, cancelled, other, cancelled_other] {
        assert_eq!(close(&engine, stream), OK);
    }
    assert_eq!(live(&engine), 0);
}

#[test]
fn ffi_lifecycle_rqp_partition_changed_event_fails_the_unread_outputs_of_its_session() {
    let engine = engine();
    let (a, unread) = document(&engine, 7);
    let (b, read) = document(&engine, 7);
    let (_, other) = document(&engine, 7);
    assert_eq!(read_all(&engine, read), (PAGE.to_vec(), END, 0));
    // DL-277: the event names one session; it also reaches a session that
    // closed after its page.
    drop(
        engine
            .handle(now(3), a, FfiEvent::PartitionChanged)
            .unwrap(),
    );
    drop(
        engine
            .handle(now(3), b, FfiEvent::PartitionChanged)
            .unwrap(),
    );
    assert_eq!(read_all(&engine, unread), auth_failed());
    assert_eq!(read_all(&engine, read), (Vec::new(), END, 0));
    assert_eq!(read_all(&engine, other), (PAGE.to_vec(), END, 0));
    for stream in [unread, read, other] {
        assert_eq!(close(&engine, stream), OK);
    }
}
