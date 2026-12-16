// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! Read into fresh storage and discard abandoned input.
use rivqen_model::error::ErrorCode;
use rivqen_stream::{DocumentStream, ReadOutcome, StreamLimits};
use std::mem::MaybeUninit;

#[test]
fn stream_read_uninit_terminal_states() {
    let mut buf = [MaybeUninit::uninit(); 3];
    let mut s = DocumentStream::from_document(vec![1, 2, 3], 2);
    assert_eq!(s.read_uninit(&mut []), ReadOutcome::Pending);
    assert_eq!(s.read_uninit(&mut buf), ReadOutcome::Bytes(2));
    assert_eq!(s.read_uninit(&mut buf), ReadOutcome::Bytes(1));
    assert_eq!(s.read_uninit(&mut buf), ReadOutcome::End);
    s.close();
    assert_eq!(s.read_uninit(&mut buf), ReadOutcome::Closed);
    let mut s = DocumentStream::from_document(vec![1], 0);
    assert_eq!(
        s.read_uninit(&mut buf),
        ReadOutcome::Failed(ErrorCode::ConfigInvalid)
    );
}

#[test]
fn stream_read_uninit_discard_drops_pending_and_future_bytes() {
    let mut s = DocumentStream::new(StreamLimits {
        prefix_buffer_bytes: 1,
        max_chunk_bytes: 2,
    });
    assert_eq!(s.write(b"full"), 3);
    s.discard_input();
    assert_eq!(s.write(b"more"), 3);
    assert_eq!(s.available(), 0);
    assert_eq!(s.copied_bytes(), 3);
    assert_eq!(
        s.read_uninit(&mut [MaybeUninit::uninit()]),
        ReadOutcome::Pending
    );
    s.fail(ErrorCode::TransportDisconnected);
    assert_eq!(s.write(b"x"), 0);
    assert_eq!(
        s.read_uninit(&mut []),
        ReadOutcome::Failed(ErrorCode::TransportDisconnected)
    );
}
