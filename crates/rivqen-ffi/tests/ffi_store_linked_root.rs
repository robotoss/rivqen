// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! Lifecycle of the store object when a symbolic link is above the root
//! (WP-09 S3 FX-12, H-188): on macOS the temporary directories and on iOS
//! the app containers are under `/var -> /private/var`. The store opens,
//! answers a lookup, applies a commit, shuts down and opens again through
//! the linked path.

// The store runs bundled SQLite (C code): Miri cannot run it.
#![cfg(all(unix, not(miri)))]
#![allow(clippy::unwrap_used, clippy::panic, clippy::indexing_slicing)]

use std::path::{Path, PathBuf};
use std::sync::Arc;

use rivqen_ffi::control::{
    FfiAction, FfiEngine, FfiEngineConfig, FfiEvent, FfiNow, FfiOpenRequest, ffi_abi_version,
    ffi_default_engine_config,
};
use rivqen_ffi::store::{FfiCommitOutcome, FfiKeyError, FfiKeyProvider, FfiStore};

const ORIGIN: &str = "https://shop.example.com";
const URL: &str = "https://shop.example.com/catalog";
const WALL: u64 = 1_800_000_000;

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

/// `<base>/real/` and `<base>/via -> <base>/real`; removed on drop.
struct LinkedBase(PathBuf);

impl LinkedBase {
    fn new(name: &str) -> Self {
        let base = std::env::temp_dir().join(format!(
            "rivqen-ffi-linked-root-{name}-{}",
            std::process::id()
        ));
        drop(std::fs::remove_dir_all(&base));
        std::fs::create_dir_all(base.join("real")).unwrap();
        std::os::unix::fs::symlink(base.join("real"), base.join("via")).unwrap();
        Self(base)
    }

    /// The store root as the app gives it: under the link.
    fn root(&self) -> String {
        self.0
            .join("via")
            .join("cache")
            .to_str()
            .unwrap()
            .to_owned()
    }

    fn real_root(&self) -> PathBuf {
        self.0.join("real").join("cache")
    }
}

impl Drop for LinkedBase {
    fn drop(&mut self) {
        drop(std::fs::remove_dir_all(&self.0));
    }
}

fn config() -> FfiEngineConfig {
    let mut config = ffi_default_engine_config();
    config.rqp_allowlist = vec![ORIGIN.to_owned()];
    config
}

fn now(mono_ms: u64) -> FfiNow {
    FfiNow {
        mono_ms,
        wall_s: WALL,
    }
}

fn single_token(actions: &[FfiAction], lookup: bool) -> u64 {
    let tokens: Vec<u64> = actions
        .iter()
        .filter_map(|a| match a {
            FfiAction::CacheLookup { token } if lookup => Some(*token),
            FfiAction::CommitCache { token } if !lookup => Some(*token),
            _ => None,
        })
        .collect();
    assert_eq!(tokens.len(), 1, "{actions:?}");
    tokens[0]
}

fn has_files(dir: &Path) -> bool {
    std::fs::read_dir(dir).is_ok_and(|mut entries| entries.next().is_some())
}

#[test]
fn ffi_store_linked_root_h188_opens_answers_commits_and_reopens() {
    let base = LinkedBase::new("lifecycle");
    let store = FfiStore::open(base.root(), Box::new(Keys), WALL).unwrap();
    let engine = FfiEngine::new(config(), ffi_abi_version(), Some(Arc::clone(&store))).unwrap();

    // A lookup through the store.
    let request = FfiOpenRequest {
        url: URL.to_owned(),
        anonymous: false,
        network_valid: true,
        platform_fields: Vec::new(),
    };
    let out = engine
        .open(now(0), request, vec![7; 32], vec![1; 32], Some(vec![9; 16]))
        .unwrap();
    let token = single_token(&out.actions, true);
    store.lookup(token, WALL).unwrap();
    let next = engine
        .handle(now(1), out.session, FfiEvent::CacheLookupDone { token })
        .unwrap();
    assert!(
        next.iter()
            .any(|a| matches!(a, FfiAction::SendHttpRequest { .. })),
        "{next:?}"
    );

    // A commit applied by the store (a revoke of the partition).
    let groups = engine.on_partition_changed(now(2), vec![7; 32]).unwrap();
    let actions: Vec<FfiAction> = groups.into_iter().flat_map(|g| g.actions).collect();
    let token = single_token(&actions, false);
    assert_eq!(store.commit(token).unwrap(), FfiCommitOutcome::Applied);

    // The files are in the real directory.
    assert!(has_files(&base.real_root()));
    engine.shutdown().unwrap();
    store.shutdown().unwrap();

    // The SDK opens the store again through the same linked path.
    let store = FfiStore::open(base.root(), Box::new(Keys), WALL).unwrap();
    store.shutdown().unwrap();
}
