// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! Request deadlines and the discard phase through the SDK interface.
//!
//! The FFI puts no head or progress deadline on a request: the core
//! deadlines (`ScheduleTimer`, `Tick`) decide (DL-234 (d), DL-274 (3)). The
//! FFI deadline only ends a discarding drain (DL-262).
#![allow(
    unsafe_code,
    clippy::unwrap_used,
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    clippy::panic
)]
use rivqen_ffi::abi::{
    rq_stream_write,
    status::{CLOSED, OK},
};
use rivqen_ffi::control::{
    FfiAction, FfiCredentials, FfiEngine, FfiErrorCode, FfiEvent, FfiField, FfiNow, FfiOpenRequest,
    FfiResponseHead, FfiSession, ffi_abi_version, ffi_default_engine_config,
};
#[cfg(not(miri))]
use rivqen_ffi::handle::Handle;
use std::sync::Arc;

const ORIGIN: &str = "https://shop.example.com";
fn now(mono_ms: u64) -> FfiNow {
    FfiNow {
        mono_ms,
        wall_s: 1_800_000_000,
    }
}

struct Request {
    engine: Arc<FfiEngine>,
    session: FfiSession,
    id: u64,
    stream: u64,
    timeout: u64,
}

fn request_stream(action: &FfiAction) -> Option<(u64, u64)> {
    match action {
        FfiAction::SendHttpRequest {
            request,
            body_stream,
            ..
        } => Some((*request, *body_stream)),
        _ => None,
    }
}

impl Request {
    fn new() -> Self {
        let mut config = ffi_default_engine_config();
        let timeout = config.limits.timeout_first_byte_ms;
        config.rqp_allowlist = vec![ORIGIN.into()];
        let engine = FfiEngine::new(config, ffi_abi_version(), None).unwrap();
        let out = engine
            .open(
                now(0),
                FfiOpenRequest {
                    url: format!("{ORIGIN}/catalog"),
                    anonymous: false,
                    network_valid: true,
                    platform_fields: vec![],
                },
                vec![7; 32],
                vec![1; 32],
                Some(vec![9; 16]),
            )
            .unwrap();
        let (id, stream) = out.actions.iter().find_map(request_stream).unwrap();
        // The head deadline of the core (DL-234 (d)): the smaller of
        // `timeoutConnect` + `timeoutFirstByte` and `timeoutTotal`; no FFI
        // deadline before it.
        let limits = ffi_default_engine_config().limits;
        let head_deadline =
            (limits.timeout_connect_ms + limits.timeout_first_byte_ms).min(limits.timeout_total_ms);
        assert!(
            out.actions
                .iter()
                .filter(|a| matches!(a, FfiAction::ScheduleTimer { .. }))
                .all(|a| *a
                    == FfiAction::ScheduleTimer {
                        deadline_ms: head_deadline
                    }),
            "{out:?}"
        );
        Self {
            engine,
            session: out.session,
            id,
            stream,
            timeout,
        }
    }

    /// A started request with its head at `ms`.
    fn with_head(ms: u64) -> Self {
        let r = Self::new();
        drop(r.head(ms));
        r
    }

    fn head(&self, ms: u64) -> Vec<FfiAction> {
        let head = FfiResponseHead {
            request: self.id,
            status: 200,
            fields: vec![FfiField {
                name: "content-type".into(),
                value: "text/html".into(),
            }],
            final_url: format!("{ORIGIN}/catalog"),
            redirected: false,
            fields_visible: true,
            credentials: FfiCredentials::Absent,
        };
        self.send(ms, FfiEvent::HttpResponseHead { head })
    }

    fn send(&self, ms: u64, event: FfiEvent) -> Vec<FfiAction> {
        self.engine.handle(now(ms), self.session, event).unwrap()
    }
    fn tick(&self, deadline_ms: u64) -> Vec<FfiAction> {
        self.send(deadline_ms, FfiEvent::Tick { deadline_ms })
    }
    fn write(&self, bytes: &[u8]) -> (i32, usize) {
        let mut n = 0;
        // SAFETY: the engine and byte slice outlive the call. n is disjoint.
        let status = unsafe {
            rq_stream_write(
                self.engine.registry(),
                self.stream,
                bytes.as_ptr(),
                bytes.len(),
                &raw mut n,
            )
        };
        (status, n)
    }
    fn body(&self, ms: u64) -> Vec<FfiAction> {
        self.send(ms, FfiEvent::HttpBodyAvailable { request: self.id })
    }
    fn completed(&self, ms: u64) -> Vec<FfiAction> {
        self.send(ms, FfiEvent::HttpCompleted { request: self.id })
    }
}

const PAGE: &[u8] = b"<html><head><title>t</title></head><body>hello</body></html>";

/// The end of a plain HTML answer (no RQP manifest): a normal load of the
/// page with no error, as for a fast answer.
fn plain_end(actions: &[FfiAction]) -> bool {
    matches!(
        actions,
        [
            FfiAction::LoadNormally { .. },
            FfiAction::Result {
                outcome: rivqen_ffi::control::FfiOutcome::Fallback { code: None },
                error: None,
                ..
            },
            FfiAction::SessionClosed
        ]
    )
}

fn error_of(actions: &[FfiAction]) -> Option<FfiErrorCode> {
    actions.iter().find_map(|a| match a {
        FfiAction::Result { error, .. } => *error,
        _ => None,
    })
}

#[test]
fn ffi_stream_rqp_answer_at_12_s_with_defaults_succeeds() {
    // `timeoutFirstByte` is 10 s, the core head deadline is 15 s.
    let r = Request::new();
    assert!(r.timeout < 12_000);
    let head = r.head(12_000);
    assert_eq!(error_of(&head), None, "{head:?}");
    assert_eq!(r.write(PAGE), (OK, PAGE.len()));
    assert_eq!(r.body(12_100), []);
    let end = r.completed(12_200);
    assert!(plain_end(&end), "{end:?}");
}

#[test]
fn ffi_stream_stall_between_chunks_below_timeout_total_is_no_failure() {
    let r = Request::with_head(1_000);
    assert_eq!(r.write(&PAGE[..10]), (OK, 10));
    assert_eq!(r.body(1_000), []);
    // A stall of 19 s (longer than `timeoutFirstByte`), inside the 30 s of
    // `timeoutTotal`: the SDK timer of the FFI never fires a failure.
    let total = ffi_default_engine_config().limits.timeout_total_ms;
    assert_eq!(
        r.tick(r.timeout + 1_000),
        [FfiAction::ScheduleTimer { deadline_ms: total }]
    );
    assert_eq!(r.write(&PAGE[10..]), (OK, PAGE.len() - 10));
    assert_eq!(r.body(20_000), []);
    let end = r.completed(20_000);
    assert!(plain_end(&end), "{end:?}");
}

#[test]
fn ffi_stream_core_head_deadline_gives_timeout_first_byte() {
    let r = Request::new();
    let limits = ffi_default_engine_config().limits;
    let at =
        (limits.timeout_connect_ms + limits.timeout_first_byte_ms).min(limits.timeout_total_ms);
    assert_eq!(
        r.tick(at - 1),
        [FfiAction::ScheduleTimer { deadline_ms: at }]
    );
    let actions = r.tick(at);
    assert_eq!(
        error_of(&actions),
        Some(FfiErrorCode::TimeoutFirstByte),
        "{actions:?}"
    );
    assert!(actions.contains(&FfiAction::SessionClosed));
    // The input stream of the failed request drains, then ends.
    assert_eq!(r.write(b"x"), (OK, 1));
    assert_eq!(r.tick(at + r.timeout), []);
    assert_eq!(r.write(b"x"), (CLOSED, 0));
}

#[test]
fn ffi_stream_core_total_deadline_gives_timeout_total() {
    let r = Request::with_head(1_000);
    let total = ffi_default_engine_config().limits.timeout_total_ms;
    assert_eq!(r.write(&PAGE[..10]), (OK, 10));
    assert_eq!(r.body(2_000), []);
    // An early wakeup of the SDK timer arms the core deadline again.
    assert_eq!(
        r.tick(15_000),
        [FfiAction::ScheduleTimer { deadline_ms: total }]
    );
    let actions = r.tick(total);
    assert_eq!(
        error_of(&actions),
        Some(FfiErrorCode::TimeoutTotal),
        "{actions:?}"
    );
    assert!(actions.contains(&FfiAction::SessionClosed));
}

#[test]
#[cfg(not(miri))] // The default body limit exceeds five MiB.
fn ffi_stream_core_refusal_drains_without_storage_until_deadline() {
    let r = Request::with_head(0);
    let limits = ffi_default_engine_config().limits;
    let bound = usize::try_from(limits.prefix_buffer_bytes + limits.max_chunk_bytes).unwrap();
    let bytes = vec![b'a'; bound];
    let mut closed = false;
    for _ in 0..12 {
        assert_eq!(r.write(&bytes), (OK, bound));
        if r.body(0).contains(&FfiAction::SessionClosed) {
            closed = true;
            break;
        }
    }
    assert!(closed);
    let copied = || {
        r.engine
            .registry()
            .copied_bytes(Handle::from_raw(r.stream))
            .unwrap()
    };
    let before = copied();
    for _ in 0..3 {
        assert_eq!(r.write(&bytes), (OK, bound));
        assert_eq!(r.body(1), []);
    }
    assert_eq!(copied(), before);
    assert_eq!(r.tick(r.timeout), []);
    assert_eq!(r.write(b"x"), (CLOSED, 0));
}

#[cfg(all(feature = "legacy", not(miri)))]
fn legacy_request(
    name: &str,
    max_document_bytes: Option<u64>,
) -> (
    Request,
    Arc<rivqen_ffi::store::FfiStore>,
    std::path::PathBuf,
    String,
) {
    use rivqen_ffi::control::FfiPresentation;
    use rivqen_ffi::store::{FfiKeyError, FfiKeyProvider, FfiStore};
    struct Keys;
    impl FfiKeyProvider for Keys {
        fn data_key(&self, _: String) -> Result<Vec<u8>, FfiKeyError> {
            Ok(vec![5; 32])
        }
        fn delete_key(&self, _: String) -> Result<bool, FfiKeyError> {
            Ok(true)
        }
        fn random(&self, len: u32) -> Result<Vec<u8>, FfiKeyError> {
            Ok(vec![7; usize::try_from(len).unwrap()])
        }
    }
    let dir = std::env::temp_dir().join(format!("rq-channel-{name}-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let store =
        FfiStore::open(dir.to_str().unwrap().into(), Box::new(Keys), now(0).wall_s).unwrap();
    let mut config = ffi_default_engine_config();
    config.legacy_origins = vec![ORIGIN.into()];
    config.legacy_presentation = FfiPresentation::Standard;
    if let Some(max) = max_document_bytes {
        config.limits.max_document_bytes = max;
    }
    let timeout = config.limits.timeout_first_byte_ms;
    let engine = FfiEngine::new(config, ffi_abi_version(), Some(store.clone())).unwrap();
    let url = format!("{ORIGIN}/catalog");
    let out = engine
        .open(
            now(0),
            FfiOpenRequest {
                url: url.clone(),
                anonymous: false,
                network_valid: true,
                platform_fields: vec![],
            },
            vec![7; 32],
            vec![1; 32],
            None,
        )
        .unwrap();
    let session = out.session;
    let token = out
        .actions
        .iter()
        .find_map(|a| match a {
            FfiAction::CacheLookup { token } => Some(*token),
            _ => None,
        })
        .unwrap();
    store.lookup(token, now(0).wall_s).unwrap();
    assert_eq!(
        engine
            .handle(now(0), session, FfiEvent::CacheLookupDone { token })
            .unwrap(),
        [FfiAction::ReadCookie]
    );
    let sent = engine.handle_cookie(now(0), session, None).unwrap();
    let (id, stream) = sent.iter().find_map(request_stream).unwrap();
    let r = Request {
        engine,
        session,
        id,
        stream,
        timeout,
    };
    let fields = [
        ("content-type", "text/html; charset=utf-8"),
        ("etag", "3e3184cbd12e5294959effe6f2d9985f50f4ea5d"),
        ("template-tag", "3c771bf015df2c410a41a6012804f645b3acc1bc"),
        ("cache-offline", "true"),
        ("template-change", "true"),
    ]
    .into_iter()
    .map(|(name, value)| FfiField {
        name: name.into(),
        value: value.into(),
    })
    .collect();
    drop(r.send(
        1,
        FfiEvent::HttpResponseHead {
            head: FfiResponseHead {
                request: id,
                status: 200,
                fields,
                final_url: url.clone(),
                redirected: false,
                fields_visible: true,
                credentials: FfiCredentials::Absent,
            },
        },
    ));
    (r, store, dir, url)
}

#[test]
#[cfg(all(feature = "legacy", not(miri)))]
fn ffi_stream_stalled_legacy_intercept_fails_at_the_core_deadline() {
    use rivqen_ffi::abi::{rq_stream_available, status::FAILED};
    let (r, store, dir, url) = legacy_request("stall", None);
    assert_eq!(r.write(b"<html>"), (OK, 6));
    drop(r.body(2));
    drop(r.send(2, FfiEvent::WebViewReady));
    let answer = r.send(2, FfiEvent::Intercept { intercept: 9 });
    let output = answer
        .iter()
        .find_map(|a| match a {
            FfiAction::InterceptHead { stream, .. } => Some(*stream),
            _ => None,
        })
        .unwrap();
    // The legacy core arms its own deadline; the FFI adds none.
    let at = answer
        .iter()
        .find_map(|a| match a {
            FfiAction::ScheduleTimer { deadline_ms } => Some(*deadline_ms),
            _ => None,
        })
        .unwrap();
    assert_eq!(
        r.tick(at - 1),
        [FfiAction::ScheduleTimer { deadline_ms: at }]
    );
    let actions = r.tick(at);
    assert!(actions.contains(&FfiAction::InterceptEnd {
        intercept: 9,
        complete: false
    }));
    assert!(actions.contains(&FfiAction::LoadNormally { url }));
    let mut n = 0;
    // SAFETY: the registry is live and n is a disjoint local.
    let status = unsafe { rq_stream_available(r.engine.registry(), output, &raw mut n) };
    assert_eq!(status, FAILED);
    r.engine.shutdown().unwrap();
    store.shutdown().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
#[cfg(all(feature = "legacy", not(miri)))]
fn ffi_stream_complete_intercept_transfers_the_allocation() {
    let (r, store, dir, _) = legacy_request("complete", None);
    let body = b"<html><head><title>t</title></head><body>hello</body></html>";
    assert_eq!(r.write(body), (OK, body.len()));
    drop(r.send(2, FfiEvent::HttpCompleted { request: r.id }));
    drop(r.send(2, FfiEvent::WebViewReady));
    let answer = r.send(2, FfiEvent::Intercept { intercept: 9 });
    let handle = answer
        .iter()
        .find_map(|a| match a {
            FfiAction::InterceptHead { stream, .. } => Some(Handle::from_raw(*stream)),
            _ => None,
        })
        .unwrap();
    assert_eq!(r.engine.registry().copied_bytes(handle), Ok(0));
    let mut dst = [0; 128];
    let mut n = 0;
    // SAFETY: the registry is live. Both outputs are disjoint local allocations.
    let status = unsafe {
        rivqen_ffi::abi::rq_stream_read(
            r.engine.registry(),
            handle.raw(),
            dst.as_mut_ptr(),
            dst.len(),
            &raw mut n,
        )
    };
    assert_eq!((status, n), (OK, body.len()));
    assert_eq!(dst.get(..n), Some(body.as_slice()));
    assert_eq!(r.engine.registry().copied_bytes(handle), Ok(n as u64));
    r.engine.shutdown().unwrap();
    store.shutdown().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

/// Reads `stream` to its end with `rq_stream_read`: the bytes and the last
/// status.
#[cfg(all(feature = "legacy", not(miri)))]
fn read_all(engine: &FfiEngine, stream: u64) -> (Vec<u8>, i32) {
    let mut out = Vec::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let mut n = 0;
        // SAFETY: the registry is live; buf and n are disjoint locals.
        let status = unsafe {
            rivqen_ffi::abi::rq_stream_read(
                engine.registry(),
                stream,
                buf.as_mut_ptr(),
                buf.len(),
                &raw mut n,
            )
        };
        if status != OK {
            return (out, status);
        }
        out.extend_from_slice(buf.get(..n).unwrap());
    }
}

/// Writes `bytes` into the input stream of `r` in pieces that fit it, with
/// `HttpBodyAvailable` after each piece, as the SDK does on `PENDING`.
#[cfg(all(feature = "legacy", not(miri)))]
fn write_all(r: &Request, ms: u64, bytes: &[u8]) {
    let mut rest = bytes;
    while !rest.is_empty() {
        let (status, n) = r.write(rest);
        assert!(
            status == OK || status == rivqen_ffi::abi::status::PENDING,
            "{status}"
        );
        rest = rest.get(n..).unwrap();
        let actions = r.body(ms);
        assert!(
            !actions
                .iter()
                .any(|a| matches!(a, FfiAction::LoadNormally { .. })),
            "{actions:?}"
        );
    }
}

#[test]
#[cfg(all(feature = "legacy", not(miri)))]
fn ffi_stream_live_intercept_holds_a_1_mib_page_that_arrived_before_it() {
    use rivqen_ffi::abi::status::END;
    let (r, store, dir, _) = legacy_request("mib", None);
    // 1 MiB is above `prefixBufferBytes` + `maxChunkBytes` (576 KiB) and
    // below `maxDocumentBytes` (5 MiB): the live stream holds it (DL-274 (4)).
    let limits = ffi_default_engine_config().limits;
    let page = vec![b'a'; 1024 * 1024];
    assert!(page.len() as u64 > limits.prefix_buffer_bytes + limits.max_chunk_bytes);
    write_all(&r, 2, &page);
    drop(r.send(2, FfiEvent::WebViewReady));
    let answer = r.send(2, FfiEvent::Intercept { intercept: 9 });
    let stream = answer
        .iter()
        .find_map(|a| match a {
            FfiAction::InterceptHead { stream, .. } => Some(*stream),
            _ => None,
        })
        .unwrap_or_else(|| panic!("{answer:?}"));
    assert!(
        !answer.iter().any(|a| matches!(
            a,
            FfiAction::LoadNormally { .. } | FfiAction::InterceptEnd { .. }
        )),
        "{answer:?}"
    );
    let end = r.completed(3);
    assert!(
        end.contains(&FfiAction::InterceptEnd {
            intercept: 9,
            complete: true
        }),
        "{end:?}"
    );
    let (bytes, status) = read_all(&r.engine, stream);
    assert_eq!(status, END);
    assert_eq!(bytes, page);
    r.engine.shutdown().unwrap();
    store.shutdown().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
#[cfg(all(feature = "legacy", not(miri)))]
fn ffi_stream_complete_intercept_of_exactly_max_document_bytes_is_delivered() {
    use rivqen_ffi::abi::status::END;
    const MIB: u64 = 1024 * 1024;
    let (r, store, dir, _) = legacy_request("exact", Some(MIB));
    let page = vec![b'a'; usize::try_from(MIB).unwrap()];
    write_all(&r, 2, &page);
    drop(r.completed(2));
    drop(r.send(2, FfiEvent::WebViewReady));
    let answer = r.send(2, FfiEvent::Intercept { intercept: 9 });
    let [
        FfiAction::InterceptHead { stream, .. },
        FfiAction::InterceptEnd {
            intercept: 9,
            complete: true,
        },
    ] = answer.as_slice()
    else {
        panic!("{answer:?}");
    };
    assert_eq!(read_all(&r.engine, *stream), (page, END));
    r.engine.shutdown().unwrap();
    store.shutdown().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
#[cfg(all(feature = "legacy", not(miri)))]
fn ffi_stream_cut_legacy_intercept_drains_the_rest_until_the_deadline() {
    use rivqen_ffi::abi::status::FAILED;
    const MIB: u64 = 1024 * 1024;
    let (r, store, dir, url) = legacy_request("cut", Some(MIB));
    drop(r.send(2, FfiEvent::WebViewReady));
    assert_eq!(r.write(b"<html>"), (OK, 6));
    drop(r.body(2));
    let answer = r.send(2, FfiEvent::Intercept { intercept: 9 });
    let output = answer
        .iter()
        .find_map(|a| match a {
            FfiAction::InterceptHead { stream, .. } => Some(*stream),
            _ => None,
        })
        .unwrap();
    // The body passes `maxDocumentBytes`: the core cuts the answer and
    // loads the page normally, with no close of the session.
    let chunk = vec![b'a'; 64 * 1024];
    let cut = (0..32)
        .find_map(|_| {
            assert_eq!(r.write(&chunk), (OK, chunk.len()));
            let actions = r.body(3);
            actions
                .contains(&FfiAction::InterceptEnd {
                    intercept: 9,
                    complete: false,
                })
                .then_some(actions)
        })
        .unwrap();
    assert!(cut.contains(&FfiAction::LoadNormally { url }), "{cut:?}");
    assert!(!cut.contains(&FfiAction::SessionClosed), "{cut:?}");
    let mut n = 0;
    // SAFETY: the registry is live and n is a disjoint local.
    let status =
        unsafe { rivqen_ffi::abi::rq_stream_available(r.engine.registry(), output, &raw mut n) };
    assert_eq!(status, FAILED);
    // The core reads no more: the rest of the body is discarded, and the
    // drain ends at its deadline.
    let input = Handle::from_raw(r.stream);
    let copied = r.engine.registry().copied_bytes(input).unwrap();
    assert_eq!(r.write(&chunk), (OK, chunk.len()));
    assert_eq!(r.body(4), []);
    assert_eq!(r.engine.registry().copied_bytes(input).unwrap(), copied);
    drop(r.tick(3 + r.timeout));
    assert_eq!(r.write(b"x"), (CLOSED, 0));
    r.engine.shutdown().unwrap();
    store.shutdown().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
#[cfg(all(feature = "legacy", not(miri)))]
fn ffi_stream_a_later_stop_keeps_the_deadline_of_a_running_drain() {
    const MIB: u64 = 1024 * 1024;
    let (r, store, dir, _) = legacy_request("cut-stop", Some(MIB));
    drop(r.send(2, FfiEvent::WebViewReady));
    assert_eq!(r.write(b"<html>"), (OK, 6));
    drop(r.body(2));
    drop(r.send(2, FfiEvent::Intercept { intercept: 9 }));
    // At 3 the core cuts the answer: the drain of the input starts, with
    // its deadline at 3 + `timeoutFirstByte` (DL-262).
    let chunk = vec![b'a'; 64 * 1024];
    let cut = (0..32).any(|_| {
        assert_eq!(r.write(&chunk), (OK, chunk.len()));
        r.body(3).contains(&FfiAction::InterceptEnd {
            intercept: 9,
            complete: false,
        })
    });
    assert!(cut);
    // A later stop of the session does not move the deadline of the drain
    // that runs: the writer never gets more time than one drain deadline.
    let stopped = r.send(1_000, FfiEvent::PartitionChanged);
    assert!(stopped.contains(&FfiAction::SessionClosed), "{stopped:?}");
    assert_eq!(r.write(&chunk), (OK, chunk.len()));
    drop(r.tick(3 + r.timeout));
    assert_eq!(r.write(b"x"), (CLOSED, 0));
    r.engine.shutdown().unwrap();
    store.shutdown().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}
