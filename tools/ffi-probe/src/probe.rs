// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! Disposable test fixtures for the host bindings. Never link into a product.
use std::{fmt, sync::Arc};

uniffi::setup_scaffolding!();

#[derive(uniffi::Record)]
pub struct Sample {
    pub label: String,
    pub count: u32,
}

#[derive(uniffi::Enum)]
pub enum Choice {
    First,
    #[cfg(feature = "extra-variant")]
    Second,
}

#[uniffi::export]
pub fn echo(choice: Choice) -> Choice {
    choice
}

#[derive(Debug, uniffi::Error)]
pub enum ProbeError {
    Failed {
        #[cfg(feature = "bad-message")]
        message: String,
    },
}

impl fmt::Display for ProbeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("probe failed")
    }
}

impl std::error::Error for ProbeError {}

fn failed() -> ProbeError {
    ProbeError::Failed {
        #[cfg(feature = "bad-message")]
        message: String::new(),
    }
}

#[derive(uniffi::Object)]
pub struct Session;

#[uniffi::export]
impl Session {
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        Arc::new(Self)
    }

    pub fn shutdown(&self) {}
}

#[cfg(feature = "bad-close")]
#[uniffi::export]
impl Session {
    pub fn close(&self) {}
}

// Intentional panic inputs for the two host boundary tests.
#[uniffi::export]
pub fn fallible() -> Result<(), ProbeError> {
    panic!("probe panic")
}

#[uniffi::export]
pub fn infallible() {
    panic!("probe panic")
}

#[uniffi::export(callback_interface)]
pub trait Observer: Send + Sync {
    fn on_caller(&self) -> bool;
    fn signal(&self) -> Result<(), ProbeError>;
    fn bytes(&self) -> Vec<u8>;
    fn flag(&self) -> bool;
}

#[uniffi::export]
pub fn on_caller(observer: Box<dyn Observer>, spawn: bool) -> Result<bool, ProbeError> {
    if spawn {
        std::thread::Builder::new()
            .spawn(move || observer.on_caller())
            .map_err(|_| failed())?
            .join()
            .map_err(|_| failed())
    } else {
        Ok(observer.on_caller())
    }
}

#[uniffi::export]
pub fn zero_scalar(observer: Box<dyn Observer>) -> Result<bool, ProbeError> {
    observer.signal()?;
    Ok(!observer.flag())
}

#[uniffi::export]
pub fn empty_bytes(observer: Box<dyn Observer>) -> Result<bool, ProbeError> {
    Ok(observer.bytes().is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use uniffi::{LiftReturn, RustCallStatus, RustCallStatusCode};

    #[test]
    fn enum_checksum_with_or_without_second_variant() {
        assert_eq!(uniffi_ffi_probe_checksum_func_echo(), 41376);
    }

    #[test]
    fn zero_callback_returns() {
        let status = RustCallStatus::default;
        let result =
            <Result<(), ProbeError> as LiftReturn<UniFfiTag>>::lift_foreign_return((), status());
        assert!(result.is_ok());
        assert!(!<bool as LiftReturn<UniFfiTag>>::lift_foreign_return(
            0,
            status()
        ));
    }

    #[test]
    fn zero_buffer_lacks_sequence_length() {
        type Bytes = Vec<u8>;
        let lift = <Bytes as LiftReturn<UniFfiTag>>::try_lift_successful_return;
        assert!(lift(uniffi::FfiDefault::ffi_default()).is_err());
        let empty = uniffi::RustBuffer::from_vec(vec![0; 4]);
        assert_eq!(lift(empty).unwrap(), Bytes::new());
    }

    #[test]
    fn panic_is_unexpected_error() {
        let mut status = RustCallStatus::default();
        uniffi_ffi_probe_fn_func_fallible(&mut status);
        let message = std::mem::ManuallyDrop::into_inner(status.error_buf).destroy_into_vec();
        assert_eq!(status.code, RustCallStatusCode::UnexpectedError);
        assert_eq!(message, b"probe panic");
    }
}
