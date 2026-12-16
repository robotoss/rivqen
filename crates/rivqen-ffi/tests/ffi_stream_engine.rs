// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! Request deadlines and the discard phase through the SDK interface.
#![allow(unsafe_code, clippy::unwrap_used, clippy::arithmetic_side_effects)]
use rivqen_ffi::abi::{
    rq_stream_write,
    status::{CLOSED, OK},
};
use rivqen_ffi::control::{
    FfiAction, FfiCredentials, FfiEngine, FfiEvent, FfiField, FfiNow, FfiOpenRequest,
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
                Some(vec![9; 16]),
            )
            .unwrap();
        let (id, stream) = out.actions.iter().find_map(request_stream).unwrap();
        let r = Self {
            engine,
            session: out.session,
            id,
            stream,
            timeout,
        };
        let head = FfiResponseHead {
            request: id,
            status: 200,
            fields: vec![FfiField {
                name: "content-type".into(),
                value: "text/html".into(),
            }],
            final_url: url,
            redirected: false,
            fields_visible: true,
            credentials: FfiCredentials::Absent,
        };
        let actions = r.send(0, FfiEvent::HttpResponseHead { head });
        assert!(actions.contains(&FfiAction::ScheduleTimer {
            deadline_ms: timeout
        }));
        r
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
}

#[test]
fn ffi_stream_progress_requires_a_byte_and_rearms_after_early_tick() {
    let r = Request::new();
    assert_eq!(r.write(b"x"), (OK, 1));
    assert_eq!(r.body(10), []);
    assert_eq!(r.body(20), []);
    assert_eq!(
        r.tick(r.timeout),
        [FfiAction::ScheduleTimer {
            deadline_ms: r.timeout + 10
        }]
    );
    let actions = r.tick(r.timeout + 10);
    assert!(
        actions
            .iter()
            .any(|a| matches!(a, FfiAction::LoadNormally { .. }))
    );
    assert_eq!(r.write(b"x"), (CLOSED, 0));
    assert_eq!(r.tick(r.timeout + 11), []);
}

#[test]
#[cfg(not(miri))] // The default body limit exceeds five MiB.
fn ffi_stream_core_refusal_drains_without_storage_until_deadline() {
    let r = Request::new();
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
fn ffi_stream_stalled_legacy_intercept_fails_and_loads_normally() {
    use rivqen_ffi::abi::{rq_stream_available, status::FAILED};
    let (r, store, dir, url) = legacy_request("stall");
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
    let actions = r.tick(r.timeout + 2);
    assert!(actions.contains(&FfiAction::InterceptEnd {
        intercept: 9,
        complete: false
    }));
    assert!(actions.contains(&FfiAction::LoadNormally { url }));
    assert_eq!(r.write(b"x"), (CLOSED, 0));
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
    let (r, store, dir, _) = legacy_request("complete");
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

#[test]
#[cfg(all(feature = "legacy", not(miri)))]
fn ffi_stream_slow_intercept_never_exceeds_prefix_plus_chunk() {
    let (r, store, dir, url) = legacy_request("slow");
    let limits = ffi_default_engine_config().limits;
    let bound = usize::try_from(limits.prefix_buffer_bytes + limits.max_chunk_bytes).unwrap();
    let prefix = vec![b'a'; bound];
    assert_eq!(r.write(&prefix), (OK, bound));
    drop(r.body(2));
    drop(r.send(2, FfiEvent::WebViewReady));
    let answer = r.send(2, FfiEvent::Intercept { intercept: 9 });
    let handle = answer
        .iter()
        .find_map(|a| match a {
            FfiAction::InterceptHead { stream, .. } => Some(Handle::from_raw(*stream)),
            _ => None,
        })
        .unwrap();
    assert_eq!(r.engine.registry().copied_bytes(handle), Ok(bound as u64));
    assert_eq!(r.write(b"x"), (OK, 1));
    let actions = r.body(3);
    assert!(actions.contains(&FfiAction::LoadNormally { url }));
    assert_eq!(r.engine.registry().copied_bytes(handle), Ok(bound as u64));
    r.engine.shutdown().unwrap();
    store.shutdown().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}
