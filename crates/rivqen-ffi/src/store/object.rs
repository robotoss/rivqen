// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

use super::{FfiKeyProvider, LookupOutcome, TokenTable, keys::Keys};
use crate::abi::status::error_number;
use rivqen_cache::{
    driver::{StorageDriver, StoreError},
    txn::TxnOutcome,
};
use rivqen_core::{
    action::CacheKey,
    event::{LookupResult, Snapshot},
};
use rivqen_model::{
    error::{ErrorCode, HasErrorCode},
    time::UnixTime,
};
use rivqen_store::driver::FileStore;
use std::{
    fmt,
    panic::{AssertUnwindSafe, catch_unwind},
    path::Path,
    sync::{Arc, Mutex, TryLockError},
};

/// Error fields contain only catalog data and a static operation name.
#[derive(Debug, uniffi::Error)]
#[non_exhaustive]
pub enum FfiStoreError {
    /// Another call owns the store. No token was consumed.
    Busy,
    /// The operation failed.
    Failed {
        /// Stable error catalog number.
        number: u32,
        /// Operation name, without arguments.
        op: String,
        /// Retry the same maintenance commit after a driver failure.
        token_kept: bool,
    },
}
impl fmt::Display for FfiStoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Busy => f.write_str("store busy"),
            Self::Failed { number, op, .. } => write!(f, "store error {number} in {op}"),
        }
    }
}
impl std::error::Error for FfiStoreError {}

fn failure(code: ErrorCode, op: &str, token_kept: bool) -> FfiStoreError {
    // All catalog numbers are in 1..=20. Unknown codes map to 18.
    FfiStoreError::Failed {
        number: u32::try_from(error_number(code)).unwrap_or(18),
        op: op.into(),
        token_kept,
    }
}
impl From<StoreError> for FfiStoreError {
    fn from(e: StoreError) -> Self {
        failure(e.code(), e.op(), false)
    }
}

/// A stale write can be refused without a driver failure.
#[derive(Debug, PartialEq, Eq, uniffi::Enum)]
#[non_exhaustive]
pub enum FfiCommitOutcome {
    /// The driver applied the change.
    Applied,
    /// The driver refused the change.
    Refused,
}

type Driver = FileStore<Keys>;

/// File cache and the token table shared with the engine.
#[derive(uniffi::Object)]
pub struct FfiStore {
    driver: Mutex<Option<Driver>>,
    tokens: Arc<TokenTable>,
}

// A callback may panic with a payload whose destructor also panics.
// Contain that second unwind as in the byte channel (FFI-05).
fn guarded_drop<T>(value: T) {
    if let Err(second) = catch_unwind(AssertUnwindSafe(move || drop(value))) {
        std::mem::forget(second);
    }
}

impl Drop for FfiStore {
    fn drop(&mut self) {
        self.tokens.close();
    }
}

impl FfiStore {
    /// Share this table with the Rust engine adapter.
    #[must_use]
    pub fn tokens(&self) -> Arc<TokenTable> {
        Arc::clone(&self.tokens)
    }

    fn call<T>(
        &self,
        op: &str,
        run: impl FnOnce(&mut Option<Driver>) -> Result<T, FfiStoreError>,
    ) -> Result<T, FfiStoreError> {
        let mut driver = match self.driver.try_lock() {
            Ok(g) => g,
            Err(TryLockError::WouldBlock) => return Err(FfiStoreError::Busy),
            Err(TryLockError::Poisoned(e)) => {
                self.tokens.close();
                guarded_drop(e.into_inner().take());
                return Err(failure(ErrorCode::InternalError, op, false));
            }
        };
        // Keep the guard across unwind so no other caller can see the
        // partially mutated driver before it is retired.
        catch_unwind(AssertUnwindSafe(|| run(&mut driver))).unwrap_or_else(|payload| {
            self.tokens.close();
            guarded_drop(driver.take());
            guarded_drop(payload);
            Err(failure(ErrorCode::InternalError, op, false))
        })
    }
}

fn read(
    driver: &mut Driver,
    request: CacheKey,
    public: Option<CacheKey>,
    now: UnixTime,
) -> Result<LookupResult, StoreError> {
    let mut result = LookupResult::new(
        driver
            .read(request.partition, &request.key, now)?
            .map(Snapshot::new),
        driver.partition_epoch(request.partition)?,
        driver.site_epoch()?,
    );
    result.disabled = driver.key_disabled(request.partition, &request.key, now)?;
    if let Some(key) = public {
        result.public = driver
            .read(key.partition, &key.key, now)?
            .map(Snapshot::new);
        result.public_epoch = driver.partition_epoch(key.partition)?;
    }
    Ok(result)
}

#[uniffi::export]
impl FfiStore {
    /// Open a cache directory and run recovery at the supplied Unix time.
    /// # Errors
    /// Invalid root, driver or key failure, or a caught panic.
    #[uniffi::constructor]
    pub fn open(
        root: String,
        key_provider: Box<dyn FfiKeyProvider>,
        now_wall_s: u64,
    ) -> Result<Arc<Self>, FfiStoreError> {
        catch_unwind(AssertUnwindSafe(move || {
            if root.is_empty() || root.len() > 4096 || root.contains('\0') {
                return Err(failure(ErrorCode::ConfigInvalid, "open", false));
            }
            let mut driver = FileStore::open(
                Path::new(&root),
                Keys {
                    provider: key_provider,
                },
            )?;
            driver.recover(UnixTime(now_wall_s))?;
            Ok(Arc::new(Self {
                driver: Mutex::new(Some(driver)),
                tokens: Arc::default(),
            }))
        }))
        .unwrap_or_else(|payload| {
            guarded_drop(payload);
            Err(failure(ErrorCode::InternalError, "open", false))
        })
    }

    /// Complete a lookup. Pass the same id to the engine to consume the result.
    /// # Errors
    /// Busy, closed, invalid token, read failure, budget limit or panic.
    pub fn lookup(&self, token: u64, now_wall_s: u64) -> Result<(), FfiStoreError> {
        self.call("lookup", |state| {
            let driver = state
                .as_mut()
                .ok_or_else(|| failure(ErrorCode::StorageUnavailable, "closed", false))?;
            let (request, public) = self
                .tokens
                .begin_lookup(token)
                .ok_or_else(|| failure(ErrorCode::ConfigInvalid, "lookup", false))?;
            match read(driver, request, public, UnixTime(now_wall_s)) {
                Ok(r) => {
                    if self.tokens.finish_lookup(token, LookupOutcome::Ready(r)) {
                        Ok(())
                    } else {
                        Err(failure(ErrorCode::MemoryBudgetExceeded, "lookup", false))
                    }
                }
                Err(e) => {
                    self.tokens.finish_lookup(token, LookupOutcome::Failed);
                    Err(e.into())
                }
            }
        })
    }

    /// Apply one commit token. A refusal is a completed call.
    /// # Errors
    /// Busy, closed, invalid token, driver failure or panic.
    pub fn commit(&self, token: u64) -> Result<FfiCommitOutcome, FfiStoreError> {
        self.call("commit", |state| {
            let driver = state
                .as_mut()
                .ok_or_else(|| failure(ErrorCode::StorageUnavailable, "closed", false))?;
            apply_commit(&self.tokens, token, |txn| {
                driver.apply(txn.into_transaction())
            })
        })
    }

    /// Close the driver and invalidate pending work. Safe to repeat.
    /// # Errors
    /// Busy or a caught panic.
    pub fn shutdown(&self) -> Result<(), FfiStoreError> {
        self.call("shutdown", |state| {
            self.tokens.close();
            state.take();
            Ok(())
        })
    }
}

pub(super) fn apply_commit(
    tokens: &TokenTable,
    token: u64,
    apply: impl FnOnce(rivqen_core::action::CacheTxn) -> Result<TxnOutcome, StoreError>,
) -> Result<FfiCommitOutcome, FfiStoreError> {
    let txn = tokens
        .begin_commit(token)
        .ok_or_else(|| failure(ErrorCode::ConfigInvalid, "commit", false))?;
    // DL-274: maintenance stays reserved through every driver error.
    let outcome = apply(txn).map_err(|e| failure(e.code(), e.op(), tokens.retained(token)))?;
    tokens.discard(token);
    Ok(match outcome {
        TxnOutcome::Applied { .. } => FfiCommitOutcome::Applied,
        TxnOutcome::Refused(_) => FfiCommitOutcome::Refused,
    })
}
