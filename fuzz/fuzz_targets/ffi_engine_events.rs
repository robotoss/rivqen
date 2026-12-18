// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! Store-less engine (FFI §10). Lookups fail immediately and commits are
//! dropped. No cache token may reach the caller, even on a partition change.
//! Up to 96 triples: operation A–Z (wrapping), session or stream selector
//! ('0' is newest), argument ('0' is zero). Keep stale generations.
//! W writes the triple and up to 253 following input bytes without consuming
//! the following steps. Every input ends with a shutdown and stale calls.
//!
//! - O opens (low two bits: RQP, legacy, other, malformed), R reloads,
//!   C cancels, K answers a cookie, M applies pressure, Q changes the
//!   partition and S shuts down.
//! - H sends a head, B announces bytes, D completes and E fails HTTP.
//!   L gives a lookup token, T ticks, I intercepts, J requests a message.
//!   A, G and V signal web view readiness, bridge readiness and rendering.
//!   N, P and U are the session cancel, partition and pressure events.
//! - Y reads, F fails the stream and X closes it. Z also signals readiness.
//!
//! Shutdown is idempotent. The control API uses empty actions, a normal
//! load or RevokeLost after shutdown. CLOSED is a byte channel status.
#![no_main]

use libfuzzer_sys::fuzz_target;
use rivqen_ffi::abi::{
    RegistryError, StreamRegistry, rq_stream_close, rq_stream_read, rq_stream_write,
    status::{CLOSED, END, FAILED, PANIC},
};
use rivqen_ffi::control::*;
use rivqen_ffi::handle::Handle;
use rivqen_model::error::ErrorCode;

const RQP: &str = "https://shop.example.com";
const LEGACY: &str = "https://old.example.com";
const PATH: &str = "PrivatePathMarker";
const QUERY: &str = "PrivateQueryMarker";

fn redacted(value: &impl std::fmt::Debug) {
    let text = format!("{value:?}");
    assert!(!text.contains(PATH) && !text.contains(QUERY));
}

fn open_request(arg: u8) -> FfiOpenRequest {
    let origin = match arg & 3 {
        0 => RQP,
        1 => LEGACY,
        2 => "https://other.example.com",
        _ => "invalid",
    };
    FfiOpenRequest {
        url: format!("{origin}/{PATH}?q={QUERY}"),
        anonymous: arg & 4 != 0,
        network_valid: arg & 8 == 0,
        platform_fields: vec![],
    }
}

#[derive(Default)]
struct Stream {
    raw: u64,
    failed: bool,
    ended: bool,
}

impl Stream {
    fn step(&mut self, registry: &StreamRegistry, op: u8, bytes: &[u8], closed: bool) {
        let mut buf = [0u8; 256];
        let mut n = 0;
        let raw = self.raw;
        if op == b'F' {
            match registry.fail(Handle::from_raw(raw), ErrorCode::ConfigInvalid) {
                Ok(()) => {
                    assert!(!closed);
                    // DL-249: failure after the reader saw END has no effect.
                    if !self.ended {
                        self.failed = true;
                    }
                }
                Err(e) => assert_eq!(e, RegistryError::UnknownHandle),
            }
            return;
        }
        // SAFETY: the borrowed registry lives through each call. The input
        // slice is initialized. The output array and count are disjoint
        // writable locals and the lengths are those of the live buffers.
        let status = unsafe {
            match op {
                b'W' => rq_stream_write(registry, raw, bytes.as_ptr(), bytes.len(), &raw mut n),
                b'X' => rq_stream_close(registry, raw),
                _ => rq_stream_read(
                    registry,
                    raw,
                    buf.as_mut_ptr(),
                    buf.len().min(bytes.len()),
                    &raw mut n,
                ),
            }
        };
        assert_ne!(status, PANIC);
        if closed {
            assert_eq!(status, CLOSED);
        }
        if status == FAILED {
            self.failed = true;
        }
        if status == END {
            assert!(!self.failed);
            self.ended |= op == b'Y';
        }
    }
}

struct Navigation {
    session: FfiSession,
    request: u64,
    deadline: u64,
    url: String,
}

fn actions(nav: &mut Navigation, streams: &mut Vec<Stream>, list: Vec<FfiAction>, closed: bool) {
    redacted(&list);
    if closed {
        assert!(list.is_empty());
    }
    for action in list {
        let raw = match action {
            FfiAction::SendHttpRequest {
                request,
                body_stream,
                ..
            } => {
                nav.request = request;
                body_stream
            }
            FfiAction::LoadDocument { stream, .. } | FfiAction::InterceptHead { stream, .. } => {
                stream
            }
            FfiAction::ScheduleTimer { deadline_ms } => {
                nav.deadline = deadline_ms;
                continue;
            }
            FfiAction::CacheLookup { .. } | FfiAction::CommitCache { .. } => {
                unreachable!("no store")
            }
            _ => continue,
        };
        streams.push(Stream {
            raw,
            ..Stream::default()
        });
    }
}

fn event(op: u8, arg: u8, nav: &Navigation, level: FfiPressureLevel) -> FfiEvent {
    let request = if arg & 128 == 0 {
        nav.request
    } else {
        u64::from(arg)
    };
    match op {
        b'B' => FfiEvent::HttpBodyAvailable { request },
        b'D' => FfiEvent::HttpCompleted { request },
        b'E' => FfiEvent::HttpFailed {
            request,
            kind: match arg & 3 {
                0 => FfiHttpFailureKind::Refused,
                1 => FfiHttpFailureKind::Connection,
                2 => FfiHttpFailureKind::Tls,
                _ => FfiHttpFailureKind::Read,
            },
        },
        b'G' => FfiEvent::BridgeReady,
        b'H' => FfiEvent::HttpResponseHead {
            head: FfiResponseHead {
                request,
                status: [200, 304, 500, 206][usize::from(arg & 3)],
                fields: vec![FfiField {
                    name: "content-type".into(),
                    value: "text/html".into(),
                }],
                final_url: nav.url.clone(),
                redirected: arg & 4 != 0,
                fields_visible: arg & 8 == 0,
                credentials: match arg & 48 {
                    0 => FfiCredentials::Absent,
                    16 => FfiCredentials::Present,
                    _ => FfiCredentials::Unknown,
                },
            },
        },
        b'I' => FfiEvent::Intercept {
            intercept: u64::from(arg),
        },
        b'J' => FfiEvent::PageMessageRequest,
        b'L' => FfiEvent::CacheLookupDone {
            token: u64::from(arg),
        },
        b'N' => FfiEvent::NavigationCancelled,
        b'P' => FfiEvent::PartitionChanged,
        b'T' => FfiEvent::Tick {
            deadline_ms: if arg == 0 {
                nav.deadline
            } else {
                u64::from(arg)
            },
        },
        b'U' => FfiEvent::MemoryPressure { level },
        b'V' => FfiEvent::PageRendered,
        _ => FfiEvent::WebViewReady,
    }
}

fn check_log(engine: &FfiEngine) {
    let batch = engine.take_log(u32::MAX).unwrap();
    redacted(&batch);
    for record in batch.records {
        assert_ne!(record.kind, FfiLogKind::Panic);
        redacted(&record.origin);
        redacted(&record.op);
    }
}

fuzz_target!(|data: &[u8]| {
    let mut config = ffi_default_engine_config();
    config.rqp_allowlist = vec![RQP.into()];
    config.legacy_origins = vec![LEGACY.into()];
    let capacity = limits::registry_capacity(config.limits.max_active_sessions);
    let engine = FfiEngine::new(config, ffi_abi_version(), None).unwrap();
    let mut now = FfiNow {
        mono_ms: 0,
        wall_s: 1_800_000_000,
    };
    let mut closed = false;
    // Sentinels keep both selectors defined before the first open.
    let mut sessions = vec![Navigation {
        session: FfiSession {
            id: 0,
            generation: 0,
        },
        request: 0,
        deadline: 0,
        url: String::new(),
    }];
    let mut streams = vec![Stream::default()];
    for (i, step) in data.chunks(3).take(96).enumerate() {
        let op = b'A' + step[0].wrapping_sub(b'A') % 26;
        let sel = usize::from(step.get(1).copied().unwrap_or(b'0').wrapping_sub(b'0'));
        let arg = step.get(2).copied().unwrap_or(b'0').wrapping_sub(b'0');
        let index = sessions.len() - 1 - sel % sessions.len();
        let nav = &mut sessions[index];
        let session = nav.session;
        now.mono_ms += 1 + u64::from(arg) * 10;
        let level = if arg & 1 == 0 {
            FfiPressureLevel::Moderate
        } else {
            FfiPressureLevel::Critical
        };
        let partition = vec![arg >> 6; 32];
        let nonce = (arg & 16 == 0).then(|| vec![9; 16]);
        match op {
            b'O' | b'R' => {
                let (out, url) = if op == b'O' {
                    let req = open_request(arg);
                    redacted(&req);
                    let url = req.url.clone();
                    (
                        engine
                            .open(now, req, partition, vec![1; 32], nonce)
                            .unwrap(),
                        url,
                    )
                } else {
                    (
                        engine.reload(now, session, nonce, arg & 8 == 0).unwrap(),
                        nav.url.clone(),
                    )
                };
                redacted(&out);
                if closed && op == b'O' {
                    assert_eq!(out.session.id, 0);
                    assert_eq!(out.actions, [FfiAction::LoadNormally { url }]);
                } else {
                    let mut next = Navigation {
                        session: out.session,
                        request: nav.request,
                        deadline: nav.deadline,
                        url,
                    };
                    actions(&mut next, &mut streams, out.actions, closed);
                    sessions.push(next);
                }
            }
            b'M' | b'Q' => {
                let groups = if op == b'M' {
                    engine.on_memory_pressure(now, level)
                } else {
                    engine.on_partition_changed(now, partition)
                };
                redacted(&groups);
                if closed && op == b'Q' {
                    assert!(matches!(groups, Err(FfiEngineError::RevokeLost { .. })));
                } else {
                    let groups = groups.unwrap();
                    if closed {
                        assert!(groups.is_empty());
                    }
                    for group in groups {
                        let owner = sessions
                            .iter_mut()
                            .rev()
                            .find(|n| n.session == group.session)
                            .unwrap();
                        actions(owner, &mut streams, group.actions, closed);
                    }
                }
            }
            b'S' => {
                engine.shutdown().unwrap();
                closed = true;
            }
            b'W' | b'X' | b'Y' | b'F' => {
                let at = streams.len() - 1 - sel % streams.len();
                let rest = &data[i * 3..];
                streams[at].step(
                    engine.registry(),
                    op,
                    &rest[..rest.len().min(1 + usize::from(arg))],
                    closed,
                );
            }
            _ => {
                let list = match op {
                    b'C' => engine.cancel(now, session),
                    b'K' => {
                        engine.handle_cookie(now, session, (arg & 1 == 0).then(|| "a=b".into()))
                    }
                    _ => {
                        let ev = event(op, arg, nav, level);
                        redacted(&ev);
                        if let FfiEvent::Tick { deadline_ms } = ev {
                            now.mono_ms = now.mono_ms.max(deadline_ms);
                        }
                        engine.handle(now, session, ev)
                    }
                };
                actions(nav, &mut streams, list.unwrap(), closed);
            }
        }
        assert!(engine.session_count() <= limits::SESSIONS);
        assert!(engine.registry().live_streams().unwrap() <= capacity);
        check_log(&engine);
    }
    engine.shutdown().unwrap();
    assert_eq!(engine.session_count(), 0);
    assert_eq!(engine.registry().live_streams().unwrap(), 0);
    for stream in &mut streams {
        for op in [b'Y', b'W', b'X'] {
            stream.step(engine.registry(), op, b"x", true);
        }
    }
    check_log(&engine);
});
