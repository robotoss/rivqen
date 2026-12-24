// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! Store boundary, including the callback under the driver lock.

// The store runs bundled SQLite (C code) and makes directories: Miri cannot run it.
#![cfg(not(miri))]
#![allow(clippy::unwrap_used, clippy::panic)]
use rivqen_cache::{
    key::{Partition, Protocol},
    policy::from_response_fields,
    txn::{
        CacheTransaction, EntryMeta, Epoch, Expect, Preconditions, SnapshotBody, TxnOp, Validators,
        Writer,
    },
};
use rivqen_core::action::{CacheKey, CacheTxn};
use rivqen_ffi::store::{
    FfiCommitOutcome, FfiKeyError, FfiKeyProvider, FfiStore, FfiStoreError, LookupOutcome,
    TokenTable,
};
use rivqen_model::{
    ids::{CacheKey as Hash, PartitionId},
    safe::PageBytes,
    time::UnixTime,
};
use std::{
    sync::{
        Arc, OnceLock, Weak,
        atomic::{AtomicBool, AtomicU8, Ordering::SeqCst},
    },
    thread,
};

struct Port<F> {
    delete: F,
    locked: Arc<AtomicBool>,
    counter: AtomicU8,
}
impl<F: Fn(String) -> Result<bool, FfiKeyError> + Send + Sync> FfiKeyProvider for Port<F> {
    fn data_key(&self, name: String) -> Result<Vec<u8>, FfiKeyError> {
        assert_eq!(name, "public");
        if self.locked.load(SeqCst) {
            return Err(FfiKeyError::Unavailable);
        }
        Ok(vec![123; 32])
    }
    fn delete_key(&self, name: String) -> Result<bool, FfiKeyError> {
        (self.delete)(name)
    }
    fn random(&self, len: u32) -> Result<Vec<u8>, FfiKeyError> {
        Ok(vec![self.counter.fetch_add(1, SeqCst); len as usize])
    }
}

fn port(
    delete: impl Fn(String) -> Result<bool, FfiKeyError> + Send + Sync + 'static,
    locked: Arc<AtomicBool>,
) -> Box<dyn FfiKeyProvider> {
    Box::new(Port {
        delete,
        locked,
        counter: AtomicU8::new(1),
    })
}
fn with_store(
    delete: impl Fn(String) -> Result<bool, FfiKeyError> + Send + Sync + 'static,
    test: impl FnOnce(&Arc<FfiStore>, &AtomicBool),
) {
    let path = std::env::temp_dir().join(format!(
        "rivqen-store-{}-{:?}",
        std::process::id(),
        thread::current().id()
    ));
    std::fs::create_dir(&path).unwrap();
    let locked = Arc::<AtomicBool>::default();
    let store = FfiStore::open(
        path.to_str().unwrap().into(),
        port(delete, locked.clone()),
        10,
    )
    .unwrap();
    test(&store, &locked);
    store.shutdown().unwrap();
    std::fs::remove_dir_all(path).unwrap();
}

fn txn(op: TxnOp) -> CacheTxn {
    CacheTxn::new(CacheTransaction {
        op,
        pre: Preconditions {
            entry: Expect::Any,
            writer: Writer::Maintenance,
            partition_epoch: Epoch(0),
            site_epoch: Epoch(0),
        },
    })
}
fn revoke() -> CacheTxn {
    txn(TxnOp::RevokePartition {
        partition: Partition::Scoped(PartitionId::from_bytes([0xab; 32])),
    })
}
fn public() -> CacheKey {
    CacheKey::new(Partition::Public, Hash::from_bytes([4; 32]))
}

fn replace() -> CacheTxn {
    let now = UnixTime(10);
    txn(TxnOp::Replace {
        meta: Box::new(EntryMeta {
            key: public().key,
            partition: Partition::Public,
            host: "example.org".into(),
            protocol: Protocol::Legacy,
            vary: vec![],
            validators: Validators::default(),
            policy: from_response_fields(&[], now, now),
            stored_at: now,
            last_used_at: now,
        }),
        body: Box::new(SnapshotBody {
            page: PageBytes::new(b"private".to_vec()),
            template: None,
            data: vec![],
            fields: vec![],
        }),
    })
}

#[test]
fn lookup_once_and_failed_read() {
    with_store(
        |_| Ok(true),
        |store, locked| {
            let t = store.tokens();
            let write = t.insert_commit(replace()).unwrap();
            assert!(store.lookup(write, 11).is_err());
            assert_eq!(store.commit(write).unwrap(), FfiCommitOutcome::Applied);
            assert!(store.commit(write).is_err());
            let request = CacheKey::new(
                Partition::Scoped(PartitionId::from_bytes([1; 32])),
                public().key,
            );
            let token = t.insert_lookup(request, Some(public())).unwrap();
            assert!(t.take_lookup(token).is_none());
            assert!(store.commit(token).is_err());
            store.lookup(token, 11).unwrap();
            assert!(store.lookup(token, 11).is_err());
            let Some(LookupOutcome::Ready(r)) = t.take_lookup(token) else {
                panic!("missing lookup")
            };
            assert!(r.request.is_none());
            assert_eq!(
                r.public.unwrap().entry().body.page,
                PageBytes::new(b"private".to_vec())
            );
            assert!(t.take_lookup(token).is_none());
            locked.store(true, SeqCst);
            let token = t.insert_lookup(public(), None).unwrap();
            assert!(matches!(
                store.lookup(token, 11),
                Err(FfiStoreError::Failed { number: 20, .. })
            ));
            assert!(matches!(t.take_lookup(token), Some(LookupOutcome::Failed)));
            assert!(t.take_lookup(token).is_none());
            let token = t.insert_commit(replace()).unwrap();
            assert!(matches!(
                store.commit(token),
                Err(FfiStoreError::Failed {
                    number: 20,
                    token_kept: false,
                    ..
                })
            ));
            assert!(matches!(
                store.commit(token),
                Err(FfiStoreError::Failed { number: 19, .. })
            ));
        },
    );
}

#[test]
fn deletion_retries_and_refusal() {
    let calls = AtomicU8::new(0);
    with_store(
        move |name| {
            let i = calls.fetch_add(1, SeqCst);
            if i < 2 {
                assert_eq!(name, format!("p-{}", "ab".repeat(32)));
            } else {
                assert_eq!(name, "public");
            }
            match i {
                0 => Ok(false),
                2 => Err(FfiKeyError::Unavailable),
                _ => Ok(true),
            }
        },
        |store, _| {
            let t = store.tokens();
            for change in [revoke(), txn(TxnOp::ClearSite { domain: None })] {
                let id = t.insert_commit(change).unwrap();
                let e = store.commit(id).unwrap_err();
                assert_eq!(
                    format!("{e:?}"),
                    r#"Failed { number: 20, op: "delete_key", token_kept: true }"#
                );
                assert_eq!(e.to_string(), "store error 20 in delete_key");
                assert_eq!(store.commit(id).unwrap(), FfiCommitOutcome::Applied);
                assert!(store.commit(id).is_err());
            }
            let id = t.insert_commit(replace()).unwrap();
            assert_eq!(store.commit(id).unwrap(), FfiCommitOutcome::Refused);
        },
    );
}

#[test]
fn callback_reentry_and_concurrent_call_are_busy() {
    let weak = Arc::new(OnceLock::<Weak<FfiStore>>::new());
    let callback = weak.clone();
    with_store(
        move |_| {
            let store = callback.get().unwrap().upgrade().unwrap();
            assert!(matches!(store.shutdown(), Err(FfiStoreError::Busy)));
            assert!(matches!(store.commit(1), Err(FfiStoreError::Busy)));
            let e = thread::spawn(move || store.lookup(2, 10))
                .join()
                .unwrap()
                .unwrap_err();
            assert!(matches!(e, FfiStoreError::Busy));
            Ok(true)
        },
        |store, _| {
            weak.set(Arc::downgrade(store)).unwrap();
            let t = store.tokens();
            let id = t.insert_commit(revoke()).unwrap();
            let read = t.insert_lookup(public(), None).unwrap();
            assert_eq!(store.commit(id).unwrap(), FfiCommitOutcome::Applied);
            store.lookup(read, 10).unwrap();
            store.shutdown().unwrap();
            assert!(t.take_lookup(read).is_none());
            assert!(t.insert_commit(revoke()).is_none());
        },
    );
}

#[test]
fn panic_closes_both() {
    with_store(
        |_| panic!("callback failed"),
        |store, _| {
            let t = store.tokens();
            let id = t.insert_commit(revoke()).unwrap();
            let read = t.insert_lookup(public(), None).unwrap();
            assert!(
                matches!(store.commit(id),Err(FfiStoreError::Failed{number:18,op,token_kept:false}) if op=="commit")
            );
            assert!(t.insert_commit(revoke()).is_none());
            assert!(matches!(
                store.lookup(read, 10),
                Err(FfiStoreError::Failed { number: 20, .. })
            ));
        },
    );
}

#[test]
fn invalid_roots_and_exact_diagnostics() {
    for root in [String::new(), "x\0y".into(), "é".repeat(2049)] {
        assert!(matches!(
            FfiStore::open(root, port(|_| Ok(true), Arc::default()), 0),
            Err(FfiStoreError::Failed { number: 19, .. })
        ));
    }
    assert_eq!(format!("{:?}", FfiStoreError::Busy), "Busy");
    assert_eq!(format!("{:?}", FfiKeyError::Unavailable), "Unavailable");
    assert_eq!(format!("{:?}", FfiCommitOutcome::Applied), "Applied");
    assert_eq!(format!("{:?}", FfiCommitOutcome::Refused), "Refused");
    assert_eq!(FfiStoreError::Busy.to_string(), "store busy");
    assert_eq!(FfiKeyError::Unavailable.to_string(), "key port unavailable");
}

#[test]
fn byte_limit_and_release() {
    let t = TokenTable::default();
    let clear = |n| {
        txn(TxnOp::ClearSite {
            domain: Some("a".repeat(n)),
        })
    };
    let token = t.insert_commit(clear(32 * 1024 * 1024)).unwrap();
    assert!(t.insert_commit(clear(1)).is_none());
    t.discard(token);
    assert_eq!(t.insert_commit(clear(1)), Some(2));
}

struct PanicKey;
impl FfiKeyProvider for PanicKey {
    fn data_key(&self, _: String) -> Result<Vec<u8>, FfiKeyError> {
        panic!("byte callback decoder")
    }
    fn random(&self, len: u32) -> Result<Vec<u8>, FfiKeyError> {
        Ok(vec![3; len as usize])
    }
    fn delete_key(&self, _: String) -> Result<bool, FfiKeyError> {
        Ok(true)
    }
}

#[test]
fn key_bytes_panic_invalidates_all_work() {
    let path = std::env::temp_dir().join(format!("rivqen-key-panic-{}", std::process::id()));
    std::fs::create_dir(&path).unwrap();
    let store = FfiStore::open(path.to_str().unwrap().into(), Box::new(PanicKey), 10).unwrap();
    let t = store.tokens();
    let write = t.insert_commit(replace()).unwrap();
    let pending = t.insert_lookup(public(), None).unwrap();
    assert!(
        matches!(store.commit(write),Err(FfiStoreError::Failed{number:18,op,token_kept:false}) if op=="commit")
    );
    assert!(matches!(
        store.lookup(pending, 10),
        Err(FfiStoreError::Failed { number: 20, .. })
    ));
    assert!(t.insert_lookup(public(), None).is_none());
    store.shutdown().unwrap();
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
fn lookup_over_budget_completes_as_failed() {
    with_store(
        |_| Ok(true),
        |store, _| {
            let t = store.tokens();
            let write = t.insert_commit(replace()).unwrap();
            assert_eq!(store.commit(write).unwrap(), FfiCommitOutcome::Applied);
            let full = t
                .insert_commit(txn(TxnOp::ClearSite {
                    // Leave one byte less than the host and page require.
                    domain: Some(
                        "x".repeat(32 * 1024 * 1024 - "example.org".len() - "private".len() + 1),
                    ),
                }))
                .unwrap();
            let read = t.insert_lookup(public(), None).unwrap();
            assert!(matches!(
                store.lookup(read, 10),
                Err(FfiStoreError::Failed { number: 13, .. })
            ));
            assert!(matches!(t.take_lookup(read), Some(LookupOutcome::Failed)));
            t.discard(full);
            let next = t.insert_lookup(public(), None).unwrap();
            store.lookup(next, 10).unwrap();
            assert!(matches!(t.take_lookup(next), Some(LookupOutcome::Ready(_))));
        },
    );
}

#[test]
fn panic_payload_cannot_unwind_out_of_store() {
    struct BadDrop;
    impl Drop for BadDrop {
        fn drop(&mut self) {
            panic!("payload drop")
        }
    }
    with_store(
        |_| std::panic::panic_any(BadDrop),
        |store, _| {
            let id = store.tokens().insert_commit(revoke()).unwrap();
            assert!(matches!(
                store.commit(id),
                Err(FfiStoreError::Failed { number: 18, .. })
            ));
            assert!(store.tokens().insert_commit(revoke()).is_none());
        },
    );
}

#[test]
fn dropping_store_invalidates_shared_tokens() {
    let path = std::env::temp_dir().join(format!("rivqen-drop-{}", std::process::id()));
    std::fs::create_dir(&path).unwrap();
    let store = FfiStore::open(
        path.to_str().unwrap().into(),
        port(|_| Ok(true), Arc::default()),
        10,
    )
    .unwrap();
    let tokens = store.tokens();
    assert!(tokens.insert_commit(revoke()).is_some());
    drop(store);
    assert!(tokens.is_empty());
    assert!(tokens.insert_commit(revoke()).is_none());
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
fn root_of_exactly_4096_bytes_reaches_the_driver() {
    // A single oversized component fails at the filesystem, after validation.
    let result = FfiStore::open("x".repeat(4096), port(|_| Ok(true), Arc::default()), 0);
    assert!(matches!(
        result,
        Err(FfiStoreError::Failed { number: 20, .. })
    ));
}

#[test]
fn field_update_charges_name_and_value_against_the_limit() {
    let t = TokenTable::default();
    let now = UnixTime(10);
    let update = || {
        txn(TxnOp::UpdateFields {
            partition: Partition::Public,
            key: public().key,
            fields: vec![rivqen_model::http::FieldLine::new("x-a", "bc")],
            policy: from_response_fields(&[], now, now),
        })
    };
    let _full = t
        .insert_commit(txn(TxnOp::ClearSite {
            domain: Some("a".repeat(32 * 1024 * 1024 - 5)),
        }))
        .unwrap();
    let id = t.insert_commit(update()).unwrap();
    assert!(
        t.insert_commit(txn(TxnOp::ClearSite {
            domain: Some("a".into())
        }))
        .is_none()
    );
    t.discard(id);
    assert!(t.insert_commit(update()).is_some());
}
