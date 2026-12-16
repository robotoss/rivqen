// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! Model the token capacity, cancellation and non-reuse.
use proptest::{prelude::*, test_runner::RngSeed};
use rivqen_cache::key::Partition;
use rivqen_core::action::CacheKey;
use rivqen_ffi::store::TokenTable;
use std::collections::BTreeSet;

proptest! {
    #![proptest_config(ProptestConfig {
        cases: if cfg!(miri) { 4 } else { 128 },
        rng_seed: RngSeed::Fixed(61),
        failure_persistence: None,
        ..ProptestConfig::default()
    })]
    #[test]
    fn tokens_follow_model(ops in prop::collection::vec(0u64..160, 1..320)) {
        let table = TokenTable::default();
        let key = CacheKey::new(Partition::Public, rivqen_model::ids::CacheKey::from_bytes([0; 32]));
        let mut live = BTreeSet::new();
        let mut last = 0u64;
        for op in ops {
            if op < 60 {
                table.discard(op);
                live.remove(&op);
            } else {
                let got = table.insert_lookup(key, None);
                if live.len() == TokenTable::MAX_ROUTINE_ENTRIES {
                    prop_assert!(got.is_none());
                } else {
                    last = last.saturating_add(1);
                    prop_assert_eq!(got, Some(last));
                    live.insert(last);
                }
            }
            prop_assert!(table.take_lookup(op).is_none());
        }
    }
}
