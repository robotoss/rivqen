// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! Unit tests of the handle table through its public calls (WP-09 S1 T-02).
//! The end of a generation needs a private test constructor: that test is in
//! `src/handle.rs` (`ffi_handle_generation_never_wraps`).

#![allow(
    clippy::unwrap_used,
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    clippy::many_single_char_names
)]

use rivqen_ffi::handle::{GENERATION_MAX, Handle, HandleTable, MAX_CAPACITY};

/// The raw value of slot `index` at `generation` (the layout of the module
/// documentation: slot index + 1 in bits 0 to 23, generation above).
fn raw(index: u64, generation: u64) -> u64 {
    (generation << 24) | (index + 1)
}

/// Raw values that no table gives: slot field 0, the top bit, the generation
/// field over its end.
const NEVER_GIVEN: [u64; 5] = [0, 1 << 24, 1 << 63, (1 << 63) | 1, u64::MAX];

#[test]
fn ffi_handle_zero_is_invalid() {
    let mut table = HandleTable::new(4);
    let h = table.insert("a").unwrap();
    assert_ne!(h.raw(), 0);
    let zero = Handle::from_raw(0);
    assert_eq!(table.get(zero), None);
    assert_eq!(table.get_mut(zero), None);
    assert_eq!(table.remove(zero), None);
    assert_eq!(table.len(), 1);
}

#[test]
fn ffi_handle_layout() {
    let mut table = HandleTable::new(4);
    let a = table.insert('a').unwrap();
    let b = table.insert('b').unwrap();
    assert_eq!(a.raw(), raw(0, 0));
    assert_eq!(b.raw(), raw(1, 0));
    assert_eq!(table.remove(a), Some('a'));
    let c = table.insert('c').unwrap();
    assert_eq!(c.raw(), raw(0, 1), "slot 0 again, generation 1");
}

#[test]
fn ffi_handle_get_and_get_mut() {
    let mut table = HandleTable::new(2);
    let h = table.insert(String::from("x")).unwrap();
    assert_eq!(table.get(h).map(String::as_str), Some("x"));
    table.get_mut(h).unwrap().push('y');
    assert_eq!(table.get(h).map(String::as_str), Some("xy"));
    assert_eq!(table.remove(h).as_deref(), Some("xy"));
}

#[test]
fn ffi_handle_len_and_is_empty() {
    let mut table = HandleTable::new(3);
    assert!(table.is_empty());
    assert_eq!(table.len(), 0);
    let a = table.insert(1).unwrap();
    let b = table.insert(2).unwrap();
    assert!(!table.is_empty());
    assert_eq!(table.len(), 2);
    assert_eq!(table.remove(a), Some(1));
    assert_eq!(table.len(), 1);
    assert_eq!(table.remove(a), None);
    assert_eq!(table.len(), 1, "a failed remove changes nothing");
    assert_eq!(table.remove(b), Some(2));
    assert!(table.is_empty());
}

#[test]
fn ffi_handle_stale_after_remove() {
    let mut table = HandleTable::new(2);
    let h = table.insert(10).unwrap();
    assert_eq!(table.remove(h), Some(10));
    assert_eq!(table.get(h), None);
    assert_eq!(table.get_mut(h), None);
    assert_eq!(table.remove(h), None);
}

#[test]
fn ffi_handle_stale_old_generation() {
    let mut table = HandleTable::new(1);
    let old = table.insert(1).unwrap();
    assert_eq!(table.remove(old), Some(1));
    let new = table.insert(2).unwrap();
    assert_ne!(old, new, "same slot, new generation");
    assert_eq!(table.get(old), None);
    assert_eq!(table.get_mut(old), None);
    assert_eq!(table.remove(old), None);
    assert_eq!(table.get(new), Some(&2), "the stale remove left the value");
}

#[test]
fn ffi_handle_stale_newer_generation() {
    // A handle of a later generation than the slot has now is forged.
    let mut table = HandleTable::new(1);
    let h = table.insert(1).unwrap();
    let later = Handle::from_raw(raw(0, 1));
    assert_eq!(table.get(later), None);
    assert_eq!(table.get_mut(later), None);
    assert_eq!(table.remove(later), None);
    assert_eq!(table.get(h), Some(&1));
}

#[test]
fn ffi_handle_stale_over_many_reuses() {
    let mut table = HandleTable::new(1);
    let first = table.insert(0).unwrap();
    assert_eq!(table.remove(first), Some(0));
    let mut seen = vec![first.raw()];
    for i in 1..200 {
        let h = table.insert(i).unwrap();
        assert!(!seen.contains(&h.raw()), "a handle is never given twice");
        seen.push(h.raw());
        assert_eq!(table.get(first), None);
        assert_eq!(table.remove(h), Some(i));
    }
}

#[test]
fn ffi_handle_forged_never_given() {
    let mut table = HandleTable::new(4);
    let h = table.insert(1).unwrap();
    let forged = [
        h.raw() + 1,         // the next slot, not made
        raw(3, 0),           // in the capacity, not made
        raw(4, 0),           // over the capacity
        h.raw() ^ (1 << 24), // another generation
        h.raw() | (1 << 62), // a far generation
        raw(MAX_CAPACITY as u64 - 1, GENERATION_MAX),
    ];
    for bad in forged.into_iter().chain(NEVER_GIVEN) {
        let bad = Handle::from_raw(bad);
        assert_eq!(table.get(bad), None, "{bad:?}");
        assert_eq!(table.get_mut(bad), None, "{bad:?}");
        assert_eq!(table.remove(bad), None, "{bad:?}");
    }
    assert_eq!(table.len(), 1);
    assert_eq!(table.get(h), Some(&1));
}

#[test]
fn ffi_handle_forged_on_empty_table() {
    let mut table: HandleTable<u8> = HandleTable::new(0);
    for bad in NEVER_GIVEN.into_iter().chain([1, 2, raw(0, 1)]) {
        let bad = Handle::from_raw(bad);
        assert_eq!(table.get(bad), None);
        assert_eq!(table.get_mut(bad), None);
        assert_eq!(table.remove(bad), None);
    }
    assert!(table.is_empty());
}

#[test]
fn ffi_handle_forged_free_slot() {
    // A slot that exists but is free: its next handle is not valid yet.
    let mut table = HandleTable::new(2);
    let a = table.insert(1).unwrap();
    assert_eq!(table.remove(a), Some(1));
    let next = Handle::from_raw(raw(0, 1));
    assert_eq!(table.get(next), None);
    assert_eq!(table.remove(next), None);
    assert_eq!(table.insert(2), Some(next), "the free slot gives it now");
}

#[test]
fn ffi_handle_double_remove() {
    let mut table = HandleTable::new(2);
    let a = table.insert(vec![1_u8, 2]).unwrap();
    let b = table.insert(vec![3_u8]).unwrap();
    assert_eq!(table.remove(a), Some(vec![1, 2]));
    assert_eq!(table.remove(a), None);
    assert_eq!(table.len(), 1);
    assert_eq!(table.get(b), Some(&vec![3]), "the other value stays");
}

#[test]
fn ffi_handle_reuse_new_generation() {
    let mut table = HandleTable::new(3);
    let a = table.insert('a').unwrap();
    let b = table.insert('b').unwrap();
    let c = table.insert('c').unwrap();
    assert_eq!(table.remove(b), Some('b'));
    assert_eq!(table.remove(a), Some('a'));
    // The first removed slot (b, slot 1) is used first.
    let d = table.insert('d').unwrap();
    assert_eq!(d.raw(), raw(1, 1));
    let e = table.insert('e').unwrap();
    assert_eq!(e.raw(), raw(0, 1));
    assert_eq!(table.get(b), None);
    assert_eq!(table.get(a), None);
    assert_eq!(table.get(c), Some(&'c'));
    assert_eq!(table.get(d), Some(&'d'));
    assert_eq!(table.get(e), Some(&'e'));
}

#[test]
fn ffi_handle_full_capacity() {
    let mut table = HandleTable::new(3);
    let handles: Vec<Handle> = (0..3).map(|i| table.insert(i).unwrap()).collect();
    assert_eq!(table.insert(9), None);
    assert_eq!(table.len(), 3, "a refused insert changes nothing");
    assert_eq!(table.remove(handles[1]), Some(1));
    let again = table.insert(4).unwrap();
    assert_eq!(again.raw(), raw(1, 1));
    assert_eq!(table.insert(5), None);
}

#[test]
fn ffi_handle_full_zero_capacity() {
    let mut table = HandleTable::new(0);
    assert_eq!(table.capacity(), 0);
    assert_eq!(table.insert(()), None);
    assert!(table.is_empty());
}

#[test]
fn ffi_handle_full_capacity_limit() {
    let mut table = HandleTable::new(usize::MAX);
    assert_eq!(table.capacity(), MAX_CAPACITY);
    assert_eq!(
        HandleTable::<()>::new(MAX_CAPACITY).capacity(),
        MAX_CAPACITY
    );
    assert_eq!(
        HandleTable::<()>::new(MAX_CAPACITY - 1).capacity(),
        MAX_CAPACITY - 1
    );
    let h = table.insert(1).unwrap();
    assert_eq!(h.raw(), 1);
    assert_eq!(table.remove(h), Some(1));
}

#[test]
fn ffi_handle_drop_of_a_refused_value() {
    use std::rc::Rc;
    let shared = Rc::new(());
    let mut table = HandleTable::new(1);
    let h = table.insert(Rc::clone(&shared)).unwrap();
    assert_eq!(table.insert(Rc::clone(&shared)), None);
    assert_eq!(Rc::strong_count(&shared), 2, "the refused value is dropped");
    drop(table.remove(h));
    assert_eq!(Rc::strong_count(&shared), 1);
    let _kept = table.insert(Rc::clone(&shared)).unwrap();
    drop(table);
    assert_eq!(Rc::strong_count(&shared), 1, "the table drops its values");
}

#[test]
fn ffi_handle_debug_exact_text() {
    assert_eq!(
        format!("{:?}", Handle::from_raw(0)),
        "Handle(0x0000000000000000)"
    );
    assert_eq!(
        format!("{:?}", Handle::from_raw(raw(2, 5))),
        "Handle(0x0000000005000003)"
    );
    assert_eq!(
        format!("{:?}", Handle::from_raw(u64::MAX)),
        "Handle(0xffffffffffffffff)"
    );

    let mut table = HandleTable::new(4);
    assert_eq!(
        format!("{table:?}"),
        "HandleTable { capacity: 4, len: 0, slots: 0, free: 0, retired: 0 }"
    );
    let a = table.insert(String::from("secret page bytes")).unwrap();
    let _b = table.insert(String::from("secret page bytes")).unwrap();
    assert_eq!(table.remove(a).as_deref(), Some("secret page bytes"));
    let text = format!("{table:?}");
    assert_eq!(
        text,
        "HandleTable { capacity: 4, len: 1, slots: 2, free: 1, retired: 0 }"
    );
    assert!(!text.contains("secret"), "no value of T");
}
