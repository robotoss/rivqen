// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

use rivqen_cache::{
    driver::{StoreError, StoreErrorKind},
    key::Partition,
};
use rivqen_store::crypto::{DataKey, KeyProvider};
use std::fmt;
use zeroize::Zeroize;

/// The platform could not complete a key operation. No platform text crosses.
#[derive(Debug, uniffi::Error)]
#[non_exhaustive]
pub enum FfiKeyError {
    /// Key storage or randomness unavailable.
    Unavailable,
}

impl fmt::Display for FfiKeyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("key port unavailable")
    }
}
impl std::error::Error for FfiKeyError {}
impl From<uniffi::UnexpectedUniFFICallbackError> for FfiKeyError {
    fn from(_: uniffi::UnexpectedUniFFICallbackError) -> Self {
        Self::Unavailable
    }
}

/// Synchronous platform key port. Do not call Rivqen from a callback.
#[uniffi::export(callback_interface)]
pub trait FfiKeyProvider: Send + Sync {
    /// Get or create the 32-byte key for this name.
    /// # Errors
    /// Return unavailable if the key cannot be obtained.
    fn data_key(&self, name: String) -> Result<Vec<u8>, FfiKeyError>;
    /// Delete the key. Return true also when it was already absent.
    /// # Errors
    /// Return unavailable if deletion cannot be confirmed.
    fn delete_key(&self, name: String) -> Result<bool, FfiKeyError>;
    /// Give exactly this many bytes from the system random source.
    /// # Errors
    /// Return unavailable if the source fails.
    fn random(&self, len: u32) -> Result<Vec<u8>, FfiKeyError>;
}

fn name(partition: Partition) -> String {
    match partition {
        Partition::Public => "public".into(),
        Partition::Scoped(id) => {
            const HEX: &[u8; 16] = b"0123456789abcdef";
            let mut s = String::from("p-");
            for b in id.as_bytes() {
                // Each nibble is in 0..16.
                #[allow(clippy::indexing_slicing)]
                {
                    s.push(char::from(HEX[usize::from(b >> 4)]));
                    s.push(char::from(HEX[usize::from(b & 15)]));
                }
            }
            s
        }
    }
}

pub(super) struct Keys {
    pub provider: Box<dyn FfiKeyProvider>,
    // FileStore can report a later metadata error in place of a deletion
    // error. Keep this fact independently until the commit returns.
    pub delete_failed: bool,
}

fn unavailable(op: &'static str) -> StoreError {
    StoreError::new(StoreErrorKind::Unavailable, op)
}

impl KeyProvider for Keys {
    fn data_key(&mut self, p: Partition) -> Result<DataKey, StoreError> {
        let error = unavailable("data_key");
        let mut bytes = self.provider.data_key(name(p)).map_err(|_| error)?;
        if bytes.len() != 32 || bytes.iter().all(|b| *b == 0) {
            bytes.as_mut_slice().zeroize();
            return Err(error);
        }
        // The size was checked above. DataKey wipes the slice on copy.
        Ok(DataKey::from_bytes(
            bytes.as_mut_slice().try_into().map_err(|_| error)?,
        ))
    }
    fn delete_key(&mut self, p: Partition) -> Result<(), StoreError> {
        if let Ok(true) = self.provider.delete_key(name(p)) {
            Ok(())
        } else {
            self.delete_failed = true;
            Err(unavailable("delete_key"))
        }
    }
    fn random(&mut self, buf: &mut [u8]) -> Result<(), StoreError> {
        let error = unavailable("random");
        if buf.len() > 256 {
            return Err(error);
        }
        // The 256-byte cap fits u32.
        let len = u32::try_from(buf.len()).map_err(|_| error)?;
        let mut bytes = self.provider.random(len).map_err(|_| error)?;
        if bytes.len() != buf.len() || (len >= 8 && bytes.iter().all(|b| *b == 0)) {
            bytes.as_mut_slice().zeroize();
            return Err(error);
        }
        buf.copy_from_slice(&bytes);
        bytes.as_mut_slice().zeroize();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Bytes(Vec<u8>);
    impl FfiKeyProvider for Bytes {
        fn data_key(&self, _: String) -> Result<Vec<u8>, FfiKeyError> {
            Ok(self.0.clone())
        }
        fn random(&self, len: u32) -> Result<Vec<u8>, FfiKeyError> {
            assert!(len <= 256);
            Ok(self.0.clone())
        }
        fn delete_key(&self, _: String) -> Result<bool, FfiKeyError> {
            Ok(true)
        }
    }
    fn keys(bytes: Vec<u8>) -> Keys {
        Keys {
            provider: Box::new(Bytes(bytes)),
            delete_failed: false,
        }
    }

    #[test]
    fn exact_key_and_random_contract() {
        for n in [0, 1, 7, 8, 31, 32, 33, 255, 256, 257] {
            for b in [0, 1] {
                let mut k = keys(vec![b; n]);
                assert_eq!(k.data_key(Partition::Public).is_ok(), n == 32 && b != 0);
                let mut out = vec![42; n];
                let valid = n <= 256 && (n < 8 || b != 0);
                assert_eq!(k.random(&mut out).is_ok(), valid);
                assert_eq!(out, vec![if valid { b } else { 42 }; n]);
                assert!(k.random(&mut vec![42; n.saturating_add(1)]).is_err());
            }
        }
        let mut bytes = vec![0; 31];
        bytes.push(1);
        assert!(keys(bytes).data_key(Partition::Public).is_ok());
    }
}
