// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! Properties of the handle table (WP-09 S1 T-02): the same answers as a
//! `HashMap` model, no handle valid twice, and no panic on any raw value.
//!
//! Under Miri a case takes about a thousand times longer: the case count is
//! small there and full on the host.

#![allow(clippy::unwrap_used, clippy::arithmetic_side_effects)]

use std::collections::{HashMap, HashSet};

use proptest::prelude::*;
use proptest::test_runner::RngSeed;
use rivqen_ffi::handle::{Handle, HandleTable};

const CASES: u32 = if cfg!(miri) { 4 } else { 256 };

#[derive(Debug, Clone)]
enum Op {
    Insert(u32),
    /// Get a handle that the table gave (an index into the list of given
    /// handles, live or removed).
    Get(usize),
    GetMut(usize, u32),
    Remove(usize),
    /// Any raw value as a handle.
    GetRaw(u64),
    RemoveRaw(u64),
}

fn op() -> impl Strategy<Value = Op> {
    prop_oneof![
        3 => any::<u32>().prop_map(Op::Insert),
        2 => any::<usize>().prop_map(Op::Get),
        1 => (any::<usize>(), any::<u32>()).prop_map(|(i, v)| Op::GetMut(i, v)),
        2 => any::<usize>().prop_map(Op::Remove),
        1 => any::<u64>().prop_map(Op::GetRaw),
        1 => any::<u64>().prop_map(Op::RemoveRaw),
    ]
}

/// A raw value near the values that a small table gives, or any value.
fn raw_value() -> impl Strategy<Value = u64> {
    prop_oneof![
        (0u64..8, 0u64..4).prop_map(|(slot, generation)| (generation << 24) | slot),
        any::<u64>(),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig {
        cases: CASES,
        rng_seed: RngSeed::Fixed(29),
        failure_persistence: None,
        ..ProptestConfig::default()
    })]

    #[test]
    fn ffi_handle_prop_model(
        capacity in 0usize..6,
        ops in prop::collection::vec(op(), 0..80),
    ) {
        let mut table = HandleTable::new(capacity);
        let mut model: HashMap<u64, u32> = HashMap::new();
        let mut given: Vec<Handle> = Vec::new();
        let mut ever: HashSet<u64> = HashSet::new();
        let pick = |given: &[Handle], i: usize| given.get(i % given.len().max(1)).copied();
        for op in ops {
            match op {
                Op::Insert(v) => {
                    if let Some(h) = table.insert(v) {
                        prop_assert!(model.len() < capacity);
                        prop_assert_ne!(h.raw(), 0);
                        prop_assert!(h.raw() < 1 << 63);
                        prop_assert!(ever.insert(h.raw()), "handle given twice: {:?}", h);
                        model.insert(h.raw(), v);
                        given.push(h);
                    } else {
                        prop_assert_eq!(model.len(), capacity);
                    }
                }
                Op::Get(i) => {
                    if let Some(h) = pick(&given, i) {
                        prop_assert_eq!(table.get(h), model.get(&h.raw()));
                    }
                }
                Op::GetMut(i, v) => {
                    if let Some(h) = pick(&given, i) {
                        let got = table.get_mut(h);
                        prop_assert_eq!(got.is_some(), model.contains_key(&h.raw()));
                        if let Some(slot) = got {
                            *slot = v;
                            model.insert(h.raw(), v);
                        }
                    }
                }
                Op::Remove(i) => {
                    if let Some(h) = pick(&given, i) {
                        prop_assert_eq!(table.remove(h), model.remove(&h.raw()));
                    }
                }
                Op::GetRaw(raw) => {
                    let h = Handle::from_raw(raw);
                    prop_assert_eq!(table.get(h), model.get(&raw));
                }
                Op::RemoveRaw(raw) => {
                    let h = Handle::from_raw(raw);
                    prop_assert_eq!(table.remove(h), model.remove(&raw));
                }
            }
            prop_assert_eq!(table.len(), model.len());
            prop_assert_eq!(table.is_empty(), model.is_empty());
        }
    }

    #[test]
    fn ffi_handle_prop_no_panic_any_raw(
        live in 0usize..5,
        removed in 0usize..5,
        raws in prop::collection::vec(raw_value(), 1..40),
    ) {
        let mut table = HandleTable::new(8);
        let mut handles: Vec<Handle> = (0..live + removed)
            .map(|i| table.insert(i).unwrap())
            .collect();
        for h in handles.drain(live..) {
            prop_assert!(table.remove(h).is_some());
        }
        let valid: HashMap<u64, usize> = handles
            .iter()
            .map(|h| (h.raw(), *table.get(*h).unwrap()))
            .collect();
        for raw in raws {
            let h = Handle::from_raw(raw);
            let expected = valid.get(&raw).copied();
            prop_assert_eq!(table.get(h).copied(), expected);
            prop_assert_eq!(table.get_mut(h).map(|v| *v), expected);
        }
        prop_assert_eq!(table.len(), live);
    }
}
