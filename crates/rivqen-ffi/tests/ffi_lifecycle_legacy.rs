// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! Lifecycle suite, Rust layer, the legacy session (WP-09 S2 T-05; feature
//! `legacy`): the cookie as a method argument, the document and the
//! intercept answers through the byte channel, read with `rq_stream_read`
//! as the SDK reads them.

// The store runs bundled SQLite (C code): Miri cannot run it.
#![cfg(all(feature = "legacy", not(miri)))]
#![allow(
    unsafe_code,
    clippy::unwrap_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects
)]

use std::path::PathBuf;
use std::ptr;
use std::sync::Arc;

use rivqen_ffi::abi::status::{CLOSED, END, FAILED, OK, error_number};
use rivqen_ffi::abi::{rq_stream_close, rq_stream_read, rq_stream_write};
use rivqen_ffi::control::{
    FfiAction, FfiCredentials, FfiEngine, FfiEvent, FfiField, FfiLegacyCodes, FfiNow,
    FfiOpenRequest, FfiOutcome, FfiPresentation, FfiResponseHead, FfiSession, ffi_abi_version,
    ffi_default_engine_config,
};
use rivqen_ffi::store::{FfiCommitOutcome, FfiKeyError, FfiKeyProvider, FfiStore};
use rivqen_model::error::ErrorCode;

const ORIGIN: &str = "https://shop.example.com";
const URL: &str = "https://shop.example.com/catalog";
const WALL: u64 = 1_800_000_000;
const BODY: &[u8] = b"<html><head><title>t</title></head><body>hello</body></html>";

struct Keys;

impl FfiKeyProvider for Keys {
    fn data_key(&self, _: String) -> Result<Vec<u8>, FfiKeyError> {
        Ok(vec![5; 32])
    }
    fn delete_key(&self, _: String) -> Result<bool, FfiKeyError> {
        Ok(true)
    }
    fn random(&self, len: u32) -> Result<Vec<u8>, FfiKeyError> {
        Ok((0..len)
            .map(|i| u8::try_from(i % 251).unwrap() ^ 0x5a)
            .collect())
    }
}

struct Fixture {
    dir: PathBuf,
    store: Arc<FfiStore>,
    engine: Arc<FfiEngine>,
}

impl Fixture {
    fn new(name: &str, presentation: FfiPresentation) -> Self {
        let dir =
            std::env::temp_dir().join(format!("rivqen-ffi-legacy-{name}-{}", std::process::id()));
        drop(std::fs::remove_dir_all(&dir));
        std::fs::create_dir_all(&dir).unwrap();
        let store = FfiStore::open(dir.to_str().unwrap().into(), Box::new(Keys), WALL).unwrap();
        let mut config = ffi_default_engine_config();
        config.legacy_origins = vec![ORIGIN.to_owned()];
        config.legacy_presentation = presentation;
        let engine = FfiEngine::new(config, ffi_abi_version(), Some(Arc::clone(&store))).unwrap();
        Self { dir, store, engine }
    }

    fn handle(&self, session: FfiSession, event: FfiEvent) -> Vec<FfiAction> {
        self.engine.handle(now(), session, event).unwrap()
    }

    /// Opens a session, answers the lookup from the store and the cookie
    /// read; gives the session and its request.
    fn start(&self, cookie: Option<&str>) -> (FfiSession, u64, u64, Vec<FfiField>) {
        self.start_at(URL, 7, cookie)
    }

    /// [`Self::start`] for `url` in the partition of 32 bytes `partition`.
    fn start_at(
        &self,
        url: &str,
        partition: u8,
        cookie: Option<&str>,
    ) -> (FfiSession, u64, u64, Vec<FfiField>) {
        let request = FfiOpenRequest {
            url: url.to_owned(),
            anonymous: false,
            network_valid: true,
            platform_fields: Vec::new(),
        };
        let out = self
            .engine
            .open(now(), request, vec![partition; 32], vec![1; 32], None)
            .unwrap();
        let [FfiAction::CacheLookup { token }] = out.actions.as_slice() else {
            panic!("{out:?}");
        };
        self.store.lookup(*token, WALL).unwrap();
        let read = self.handle(out.session, FfiEvent::CacheLookupDone { token: *token });
        assert_eq!(read, [FfiAction::ReadCookie]);
        let sent = self
            .engine
            .handle_cookie(now(), out.session, cookie.map(str::to_owned))
            .unwrap();
        let Some(FfiAction::SendHttpRequest {
            request,
            body_stream,
            fields,
            ..
        }) = sent.first().cloned()
        else {
            panic!("{sent:?}");
        };
        (out.session, request, body_stream, fields)
    }

    fn respond(&self, session: FfiSession, request: u64) -> Vec<FfiAction> {
        self.respond_at(session, request, URL)
    }

    fn respond_at(&self, session: FfiSession, request: u64, url: &str) -> Vec<FfiAction> {
        self.respond_with(session, request, url, true)
    }

    /// The answer head of `respond`, with or without its `set-cookie`.
    fn respond_with(
        &self,
        session: FfiSession,
        request: u64,
        url: &str,
        set_cookie: bool,
    ) -> Vec<FfiAction> {
        let f = |n: &str, v: &str| FfiField {
            name: n.to_owned(),
            value: v.to_owned(),
        };
        let head = FfiResponseHead {
            request,
            status: 200,
            fields: vec![
                f("content-type", "text/html; charset=utf-8"),
                f("etag", "3e3184cbd12e5294959effe6f2d9985f50f4ea5d"),
                f("template-tag", "3c771bf015df2c410a41a6012804f645b3acc1bc"),
                f("cache-offline", "true"),
                f("template-change", "true"),
                f("set-cookie", "sid=2"),
            ]
            .into_iter()
            .filter(|field| set_cookie || field.name != "set-cookie")
            .collect(),
            final_url: url.to_owned(),
            redirected: false,
            fields_visible: true,
            credentials: FfiCredentials::Absent,
        };
        self.handle(session, FfiEvent::HttpResponseHead { head })
    }

    fn write(&self, stream: u64, bytes: &[u8]) -> (i32, usize) {
        let mut n = 0;
        // SAFETY: the registry lives as long as `self.engine`; `bytes` is
        // valid for `len` reads; `n` is a live local.
        let status = unsafe {
            rq_stream_write(
                ptr::from_ref(self.engine.registry()),
                stream,
                bytes.as_ptr(),
                bytes.len(),
                &raw mut n,
            )
        };
        (status, n)
    }

    /// Reads `stream` to its end: the bytes and the last status and out
    /// value.
    fn read_all(&self, stream: u64) -> (Vec<u8>, i32, usize) {
        let mut out = Vec::new();
        let mut buf = [0u8; 16];
        loop {
            let mut n = 0;
            // SAFETY: as in `write`, with `buf` valid for `len` writes.
            let status = unsafe {
                rq_stream_read(
                    ptr::from_ref(self.engine.registry()),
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

    fn close(&self, stream: u64) -> i32 {
        // SAFETY: as in `write`.
        unsafe { rq_stream_close(ptr::from_ref(self.engine.registry()), stream) }
    }

    fn live(&self) -> usize {
        self.engine.registry().live_streams().unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        drop(self.store.shutdown());
        drop(std::fs::remove_dir_all(&self.dir));
    }
}

const fn now() -> FfiNow {
    FfiNow {
        mono_ms: 1,
        wall_s: WALL,
    }
}

fn without_timers(actions: Vec<FfiAction>) -> Vec<FfiAction> {
    actions
        .into_iter()
        .filter(|a| !matches!(a, FfiAction::ScheduleTimer { .. }))
        .collect()
}

#[test]
fn ffi_lifecycle_legacy_quick_document_through_the_byte_channel() {
    let f = Fixture::new("quick", FfiPresentation::Quick);
    let (session, request, body_stream, fields) = f.start(Some("sid=PLANTED"));
    // CL-09, CL-11: the cookie of the answer is a field of the request.
    assert_eq!(
        fields,
        [
            FfiField {
                name: "accept-diff".to_owned(),
                value: "true".to_owned()
            },
            FfiField {
                name: "cookie".to_owned(),
                value: "sid=PLANTED".to_owned()
            }
        ]
    );
    let head = without_timers(f.respond(session, request));
    assert_eq!(
        head,
        [FfiAction::StoreCookies {
            cookies: vec!["sid=2".to_owned()]
        }]
    );
    assert_eq!(f.write(body_stream, BODY), (OK, BODY.len()));
    assert_eq!(
        f.handle(session, FfiEvent::HttpBodyAvailable { request }),
        []
    );
    let end = without_timers(f.handle(session, FfiEvent::HttpCompleted { request }));
    assert!(
        matches!(
            end.as_slice(),
            [FfiAction::Result {
                outcome: FfiOutcome::FirstLoad,
                error: None,
                legacy: Some(FfiLegacyCodes { .. })
            }]
        ),
        "{end:?}"
    );
    let ready = without_timers(f.handle(session, FfiEvent::WebViewReady));
    let [
        FfiAction::LoadDocument {
            status: 200,
            stream,
            len,
            fields,
        },
    ] = ready.as_slice()
    else {
        panic!("{ready:?}");
    };
    assert_eq!(*len, BODY.len() as u64);
    assert!(fields.iter().any(|f| f.name == "content-type"));
    assert_eq!(f.read_all(*stream), (BODY.to_vec(), END, 0));
    let message = without_timers(f.handle(session, FfiEvent::PageMessageRequest));
    assert!(
        matches!(message.as_slice(), [FfiAction::PageMessage { text }] if text.contains("\"srcCode\"")),
        "{message:?}"
    );
    let cancelled = f.engine.cancel(now(), session).unwrap();
    assert_eq!(cancelled.last(), Some(&FfiAction::SessionClosed));
    // The document stream stays until the reader closes it.
    assert_eq!(f.live(), 1);
    assert_eq!(f.close(*stream), OK);
    assert_eq!(f.live(), 0);
    assert_eq!(f.engine.session_count(), 0);
    assert_eq!(f.store.tokens().len(), 0);
    assert_eq!(f.engine.take_log(64).unwrap().records, []);
}

#[test]
fn ffi_lifecycle_legacy_standard_answers_the_intercept_through_a_stream() {
    let f = Fixture::new("standard", FfiPresentation::Standard);
    let (session, request, body_stream, _) = f.start(None);
    drop(f.respond(session, request));
    assert_eq!(f.write(body_stream, BODY), (OK, BODY.len()));
    drop(f.handle(session, FfiEvent::HttpCompleted { request }));
    let ready = without_timers(f.handle(session, FfiEvent::WebViewReady));
    assert_eq!(
        ready,
        [FfiAction::LoadNormally {
            url: URL.to_owned()
        }]
    );
    let answer = without_timers(f.handle(session, FfiEvent::Intercept { intercept: 9 }));
    let [
        FfiAction::InterceptHead {
            intercept: 9,
            status: 200,
            stream,
            ..
        },
        FfiAction::InterceptEnd {
            intercept: 9,
            complete: true,
        },
    ] = answer.as_slice()
    else {
        panic!("{answer:?}");
    };
    assert_eq!(f.read_all(*stream), (BODY.to_vec(), END, 0));
    // CL-20 item 5: a second intercept gets no document.
    let again = without_timers(f.handle(session, FfiEvent::Intercept { intercept: 10 }));
    assert_eq!(again, [FfiAction::InterceptNull { intercept: 10 }]);
    assert_eq!(f.close(*stream), OK);
    drop(f.engine.cancel(now(), session).unwrap());
    assert_eq!(f.live(), 0);
}

#[test]
fn ffi_lifecycle_legacy_cancel_fails_an_open_intercept_answer() {
    let f = Fixture::new("cancel", FfiPresentation::Standard);
    let (session, request, body_stream, _) = f.start(None);
    drop(f.respond(session, request));
    let half = BODY.len() / 2;
    assert_eq!(f.write(body_stream, &BODY[..half]), (OK, half));
    drop(f.handle(session, FfiEvent::HttpBodyAvailable { request }));
    drop(f.handle(session, FfiEvent::WebViewReady));
    let answer = without_timers(f.handle(session, FfiEvent::Intercept { intercept: 9 }));
    let Some(FfiAction::InterceptHead { stream, .. }) = answer.first().cloned() else {
        panic!("{answer:?}");
    };
    let cancelled = f.engine.cancel(now(), session).unwrap();
    assert!(
        cancelled.contains(&FfiAction::InterceptEnd {
            intercept: 9,
            complete: false
        }),
        "{cancelled:?}"
    );
    // An error is never END (ADR-009 item 5).
    let (_, status, number) = f.read_all(stream);
    assert_eq!(status, FAILED);
    assert_eq!(number, error_number(ErrorCode::TransportDisconnected));
    assert_eq!(f.close(stream), OK);
    assert_eq!(f.close(stream), CLOSED);
    assert_eq!(f.live(), 0);
}

#[test]
fn ffi_lifecycle_legacy_without_a_store_does_not_open() {
    let mut config = ffi_default_engine_config();
    config.legacy_origins = vec![ORIGIN.to_owned()];
    let engine = FfiEngine::new(config, ffi_abi_version(), None).unwrap();
    let request = FfiOpenRequest {
        url: URL.to_owned(),
        anonymous: false,
        network_valid: true,
        platform_fields: Vec::new(),
    };
    let out = engine
        .open(now(), request, vec![7; 32], vec![1; 32], None)
        .unwrap();
    // DL-267: a failed read at the opening closes like a disabled key.
    assert!(
        !out.actions.iter().any(|a| matches!(
            a,
            FfiAction::SendHttpRequest { .. } | FfiAction::CacheLookup { .. }
        )),
        "{out:?}"
    );
    assert!(
        out.actions.contains(&FfiAction::LoadNormally {
            url: URL.to_owned()
        }),
        "{out:?}"
    );
    assert_eq!(engine.registry().live_streams().unwrap(), 0);
}

#[test]
fn ffi_lifecycle_legacy_reload_during_a_lookup_keeps_the_lookup() {
    let f = Fixture::new("reload-lookup", FfiPresentation::Quick);
    let request = FfiOpenRequest {
        url: URL.to_owned(),
        anonymous: false,
        network_valid: true,
        platform_fields: Vec::new(),
    };
    let out = f
        .engine
        .open(now(), request, vec![7; 32], vec![1; 32], None)
        .unwrap();
    let [FfiAction::CacheLookup { token }] = out.actions.as_slice() else {
        panic!("{out:?}");
    };
    // DL-274 (1): the legacy refresh keeps the running lookup and asks no
    // new one; the token belongs to the new generation.
    let reloaded = f.engine.reload(now(), out.session, None, true).unwrap();
    assert_eq!(reloaded.session.generation, out.session.generation + 1);
    assert_eq!(reloaded.actions, []);
    assert_eq!(f.store.tokens().len(), 1);
    f.store.lookup(*token, WALL).unwrap();
    // The core got the `CacheResult` (a `CacheFailed` would close the
    // session, DL-267): the session goes on to the cookie read.
    let read = f.handle(
        reloaded.session,
        FfiEvent::CacheLookupDone { token: *token },
    );
    assert_eq!(read, [FfiAction::ReadCookie]);
    assert_eq!(f.store.tokens().len(), 0);
    assert_eq!(f.engine.take_log(64).unwrap().records, []);
    drop(f.engine.cancel(now(), reloaded.session).unwrap());
}

#[test]
fn ffi_lifecycle_legacy_reload_keeps_a_streaming_intercept() {
    let f = Fixture::new("reload-stream", FfiPresentation::Standard);
    let (session, request, body_stream, _) = f.start(None);
    drop(f.respond(session, request));
    let half = BODY.len() / 2;
    assert_eq!(f.write(body_stream, &BODY[..half]), (OK, half));
    drop(f.handle(session, FfiEvent::HttpBodyAvailable { request }));
    drop(f.handle(session, FfiEvent::WebViewReady));
    let answer = without_timers(f.handle(session, FfiEvent::Intercept { intercept: 9 }));
    let [FfiAction::InterceptHead { stream, .. }] = answer.as_slice() else {
        panic!("{answer:?}");
    };
    // DL-274 (2): the legacy refresh keeps the input stream, the intercept
    // stream and the core timer of the session.
    let reloaded = f.engine.reload(now(), session, None, true).unwrap();
    assert!(
        !reloaded.actions.iter().any(|a| matches!(
            a,
            FfiAction::InterceptEnd { .. } | FfiAction::LoadNormally { .. }
        )),
        "{reloaded:?}"
    );
    let next = reloaded.session;
    assert_eq!(f.write(body_stream, &BODY[half..]), (OK, BODY.len() - half));
    drop(f.handle(next, FfiEvent::HttpBodyAvailable { request }));
    let end = without_timers(f.handle(next, FfiEvent::HttpCompleted { request }));
    assert!(
        end.contains(&FfiAction::InterceptEnd {
            intercept: 9,
            complete: true
        }),
        "{end:?}"
    );
    assert_eq!(f.read_all(*stream), (BODY.to_vec(), END, 0));
    assert_eq!(f.close(*stream), OK);
    drop(f.engine.cancel(now(), next).unwrap());
    assert_eq!(f.live(), 0);
}

/// A quick legacy page of `url` in `partition`, complete and given to the
/// web view: the `LoadDocument` stream.
fn quick_document(f: &Fixture, url: &str, partition: u8) -> (FfiSession, u64) {
    let (session, request, body_stream, _) = f.start_at(url, partition, None);
    drop(f.respond_at(session, request, url));
    assert_eq!(f.write(body_stream, BODY), (OK, BODY.len()));
    drop(f.handle(session, FfiEvent::HttpCompleted { request }));
    let ready = without_timers(f.handle(session, FfiEvent::WebViewReady));
    let [FfiAction::LoadDocument { stream, .. }] = ready.as_slice() else {
        panic!("{ready:?}");
    };
    (session, *stream)
}

#[test]
fn ffi_lifecycle_legacy_dl273_partition_change_fails_the_unread_outputs() {
    let f = Fixture::new("dl273", FfiPresentation::Quick);
    let (a, unread) = quick_document(&f, URL, 7);
    let (b, read) = quick_document(&f, &format!("{URL}/b"), 7);
    let (c, other) = quick_document(&f, &format!("{URL}/c"), 8);
    assert_eq!(f.read_all(read), (BODY.to_vec(), END, 0));
    let groups = f.engine.on_partition_changed(now(), vec![7; 32]).unwrap();
    assert!(
        matches!(
            groups[0].actions.as_slice(),
            [FfiAction::CommitCache { .. }]
        ),
        "{groups:?}"
    );
    // The page of the old account is never shown after the change.
    let (bytes, status, number) = f.read_all(unread);
    assert_eq!(bytes, []);
    assert_eq!(status, FAILED);
    assert_eq!(number, error_number(ErrorCode::AuthPartitionChanged));
    // A reader that saw END keeps END; another partition keeps its page.
    assert_eq!(f.read_all(read), (Vec::new(), END, 0));
    assert_eq!(f.read_all(other), (BODY.to_vec(), END, 0));
    for (session, stream) in [(a, unread), (b, read), (c, other)] {
        drop(f.engine.cancel(now(), session).unwrap());
        assert_eq!(f.close(stream), OK);
    }
    assert_eq!(f.live(), 0);
}

#[test]
fn ffi_lifecycle_legacy_dl277_partition_change_fails_the_unread_outputs_of_cancelled_navigations() {
    let f = Fixture::new("dl277-cancel", FfiPresentation::Quick);
    let (a, unread) = quick_document(&f, URL, 7);
    let (b, read) = quick_document(&f, &format!("{URL}/b"), 7);
    let (c, other) = quick_document(&f, &format!("{URL}/c"), 8);
    assert_eq!(f.read_all(read), (BODY.to_vec(), END, 0));
    // The navigations end; their documents stay until the reader closes
    // them.
    for session in [a, b, c] {
        drop(f.engine.cancel(now(), session).unwrap());
    }
    assert_eq!(f.engine.session_count(), 0);
    drop(f.engine.on_partition_changed(now(), vec![7; 32]).unwrap());
    // The page of the old account is never shown after the change.
    let (bytes, status, number) = f.read_all(unread);
    assert_eq!(bytes, []);
    assert_eq!(status, FAILED);
    assert_eq!(number, error_number(ErrorCode::AuthPartitionChanged));
    // A reader that saw END keeps END; another partition keeps its page.
    assert_eq!(f.read_all(read), (Vec::new(), END, 0));
    assert_eq!(f.read_all(other), (BODY.to_vec(), END, 0));
    for stream in [unread, read, other] {
        assert_eq!(f.close(stream), OK);
    }
    assert_eq!(f.live(), 0);
}

#[test]
fn ffi_lifecycle_legacy_dl277_partition_changed_event_fails_the_unread_outputs_of_its_session() {
    let f = Fixture::new("dl277-event", FfiPresentation::Quick);
    let (a, unread) = quick_document(&f, URL, 7);
    let (b, read) = quick_document(&f, &format!("{URL}/b"), 7);
    let (c, other) = quick_document(&f, &format!("{URL}/c"), 7);
    assert_eq!(f.read_all(read), (BODY.to_vec(), END, 0));
    drop(f.handle(a, FfiEvent::PartitionChanged));
    drop(f.handle(b, FfiEvent::PartitionChanged));
    // The page of the old account is never shown after the event.
    let (bytes, status, number) = f.read_all(unread);
    assert_eq!(bytes, []);
    assert_eq!(status, FAILED);
    assert_eq!(number, error_number(ErrorCode::AuthPartitionChanged));
    // A reader that saw END keeps END; the event names one session, so
    // another session of the partition keeps its page.
    assert_eq!(f.read_all(read), (Vec::new(), END, 0));
    assert_eq!(f.read_all(other), (BODY.to_vec(), END, 0));
    for (session, stream) in [(a, unread), (b, read), (c, other)] {
        drop(f.engine.cancel(now(), session).unwrap());
        assert_eq!(f.close(stream), OK);
    }
    assert_eq!(f.live(), 0);
}

#[test]
fn ffi_lifecycle_legacy_a_cacheable_page_gives_a_commit_token_that_the_store_applies() {
    // The page of the legacy fixtures that the `etag` of `respond` names
    // (a stored page: its `sonicdiff` blocks and its template tag).
    const PAGE: &[u8] = include_bytes!("../../../fixtures/legacy/pages/a.html");
    let f = Fixture::new("commit", FfiPresentation::Quick);
    let (session, request, body_stream, _) = f.start(None);
    drop(f.respond_with(session, request, URL, false));
    assert_eq!(f.write(body_stream, PAGE), (OK, PAGE.len()));
    let end = without_timers(f.handle(session, FfiEvent::HttpCompleted { request }));
    let Some(FfiAction::CommitCache { token }) = end.first().cloned() else {
        panic!("{end:?}");
    };
    assert_eq!(f.store.tokens().len(), 1);
    assert_eq!(f.store.commit(token).unwrap(), FfiCommitOutcome::Applied);
    assert_eq!(f.store.tokens().len(), 0);
    drop(f.engine.cancel(now(), session).unwrap());
    assert_eq!(f.engine.take_log(64).unwrap().records, []);
}
