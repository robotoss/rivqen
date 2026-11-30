// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! The handle table (FFI-01, FFI-02; ADR-002 notes L-2 and "one handle table
//! per engine"; DL-245).
//!
//! This module is safe Rust (the check script enforces it, DL-242): a handle
//! is a key of the table, never a pointer. A foreign caller can give any
//! 64-bit value; the table refuses a value that it did not give, a value of a
//! removed entry and a value of an older generation of a slot.
//!
//! Layout of a handle (the same on every target, L-2):
//!
//! | Bits | Field |
//! |---|---|
//! | 0 to 23 | slot index + 1 (0 is never given, so the raw value 0 is never valid) |
//! | 24 to 62 | generation of the slot (39 bits) |
//! | 63 | always 0 (a handle is a non-negative Java `long`) |
//!
//! A slot gets a new generation each time its value is removed. When the
//! generation of a slot is at [`GENERATION_MAX`], the remove retires the slot:
//! the table never uses it again, so a generation never wraps (L-2).
//!
//! Memory: the table keeps at most `capacity` slots and a free queue with room
//! for every slot. `new` reserves no memory; `insert` grows the two in steps
//! and never above `capacity`; `remove` never reserves memory. A free slot is
//! used again in the order of the removes (first removed, first used), so the
//! removes of a busy table spread over all its free slots.

use std::collections::VecDeque;
use std::fmt;

/// Bits of the slot field (slot index + 1).
const SLOT_BITS: u32 = 24;

/// Mask of the slot field.
const SLOT_MASK: u64 = (1 << SLOT_BITS) - 1;

/// Bits of the generation field: the rest of the 64 bits less the top bit.
const GENERATION_BITS: u32 = u64::BITS - SLOT_BITS - 1;

/// The last generation of a slot. A remove at this generation retires the
/// slot.
pub const GENERATION_MAX: u64 = (1 << GENERATION_BITS) - 1;

/// The largest capacity of a table: the slot field holds the slot index + 1,
/// and the value 0 of the field is never given. [`HandleTable::new`] uses this
/// value for a larger capacity. Equal to the slot mask (a unit test checks
/// it).
pub const MAX_CAPACITY: usize = (1 << SLOT_BITS) - 1;

/// The smallest step (in slots) of a growth of the slot list.
const MIN_GROWTH: usize = 4;

/// An opaque 64-bit handle. The value 0 is never a valid handle.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Handle(u64);

impl Handle {
    /// The handle with this raw value, as a foreign caller gives it. Any
    /// value is allowed: the table refuses a value that it did not give.
    #[must_use]
    pub const fn from_raw(raw: u64) -> Self {
        Self(raw)
    }

    /// The raw value that crosses the boundary.
    #[must_use]
    pub const fn raw(self) -> u64 {
        self.0
    }

    /// The handle of slot `index` at `generation`; `None` when a field does
    /// not fit its bits.
    fn encode(index: usize, generation: u64) -> Option<Self> {
        let slot = u64::try_from(index).ok()?.checked_add(1)?;
        if slot > SLOT_MASK || generation > GENERATION_MAX {
            return None;
        }
        Some(Self((generation << SLOT_BITS) | slot))
    }

    /// The slot index and the generation of a raw value; `None` for a value
    /// that the layout cannot give (slot field 0, top bit set).
    fn decode(self) -> Option<(usize, u64)> {
        let index = (self.0 & SLOT_MASK).checked_sub(1)?;
        let generation = self.0 >> SLOT_BITS;
        if generation > GENERATION_MAX {
            return None;
        }
        Some((usize::try_from(index).ok()?, generation))
    }
}

impl fmt::Debug for Handle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Handle({:#018x})", self.0)
    }
}

/// One slot of the table.
enum Slot<T> {
    /// A live value; its handle has this generation.
    Occupied { generation: u64, value: T },
    /// No value; the next handle of the slot has this generation. The index
    /// of the slot is in the free queue once.
    Vacant { generation: u64 },
    /// The generation is at its end: the slot is never used again.
    Retired,
}

/// A bounded table that maps opaque 64-bit handles to values.
///
/// A handle is valid from `insert` until `remove`, and never again after it.
/// No call panics on any raw value. The table has no lock: the owner (the
/// engine object of the FFI) serializes the calls.
pub struct HandleTable<T> {
    /// At most `capacity` slots.
    slots: Vec<Slot<T>>,
    /// The index of each `Vacant` slot, once, in the order of the removes. Its
    /// reserved room is at least `slots.len()`, so a push never reserves
    /// memory.
    free: VecDeque<usize>,
    /// The most live values; at most [`MAX_CAPACITY`].
    capacity: usize,
    /// The number of `Occupied` slots.
    live: usize,
    /// The number of `Retired` slots.
    retired: usize,
}

impl<T> HandleTable<T> {
    /// An empty table for at most `capacity` live values. A capacity above
    /// [`MAX_CAPACITY`] becomes [`MAX_CAPACITY`]. Reserves no memory.
    #[must_use]
    pub fn new(capacity: usize) -> Self {
        Self {
            slots: Vec::new(),
            free: VecDeque::new(),
            capacity: capacity.min(MAX_CAPACITY),
            live: 0,
            retired: 0,
        }
    }

    /// The most live values of the table (after the limit of
    /// [`MAX_CAPACITY`]).
    #[must_use]
    pub fn capacity(&self) -> usize {
        self.capacity
    }

    /// Stores `value` and gives its new handle.
    ///
    /// `None` when the table is full or no slot can give a new handle: when
    /// `capacity` live values exist, when every slot that is not live is
    /// retired, or when the memory for a new slot cannot be reserved. On
    /// `None` the table does not change and `value` is dropped.
    #[must_use = "the value stays in the table until its handle is removed"]
    pub fn insert(&mut self, value: T) -> Option<Handle> {
        // Every slot is live, free or retired, and `slots.len() <= capacity`.
        // So when `capacity` values are live, or every slot that is not live
        // is retired, `free` is empty and `grow` finds no room: `None`.
        if self.free.is_empty() {
            self.grow()?;
        }
        // Invariant: `free` was not empty, or `grow` pushed one index.
        let index = *self.free.front()?;
        // Invariant: every index of `free` is below `slots.len()`.
        let slot = self.slots.get_mut(index)?;
        let Slot::Vacant { generation } = *slot else {
            // Invariant: `free` holds only the indexes of `Vacant` slots. Not
            // reached.
            return None;
        };
        let handle = Handle::encode(index, generation)?;
        *slot = Slot::Occupied { generation, value };
        // The front of `free` is `index`: take it out of the queue.
        self.free.pop_front();
        // Invariant: `live < slots.len() <= MAX_CAPACITY` (this slot was
        // free), so the add does not saturate.
        self.live = self.live.saturating_add(1);
        Some(handle)
    }

    /// Adds one `Vacant` slot at generation 0 and puts its index into the
    /// free queue; `None` when `capacity` slots exist or the memory cannot be
    /// reserved. The slot list grows in steps (at least [`MIN_GROWTH`], at
    /// most the room left) and the free queue gets room for every slot.
    fn grow(&mut self) -> Option<()> {
        let index = self.slots.len();
        let room = self.capacity.checked_sub(index).filter(|room| *room > 0)?;
        if index == self.slots.capacity() {
            let step = index.max(MIN_GROWTH).min(room);
            self.slots.try_reserve_exact(step).ok()?;
        }
        // Invariant: `free.len() <= slots.len() <= slots.capacity()`, so the
        // subtraction does not fail.
        let wanted = self.slots.capacity().checked_sub(self.free.len())?;
        self.free.try_reserve_exact(wanted).ok()?;
        self.slots.push(Slot::Vacant { generation: 0 });
        self.free.push_back(index);
        Some(())
    }

    /// The value of `handle`; `None` for a handle that the table did not
    /// give, that was removed or that has an older generation.
    #[must_use]
    pub fn get(&self, handle: Handle) -> Option<&T> {
        let (index, generation) = handle.decode()?;
        match self.slots.get(index)? {
            Slot::Occupied {
                generation: current,
                value,
            } if *current == generation => Some(value),
            _ => None,
        }
    }

    /// The value of `handle` for a change; `None` as for [`Self::get`].
    #[must_use]
    pub fn get_mut(&mut self, handle: Handle) -> Option<&mut T> {
        let (index, generation) = handle.decode()?;
        match self.slots.get_mut(index)? {
            Slot::Occupied {
                generation: current,
                value,
            } if *current == generation => Some(value),
            _ => None,
        }
    }

    /// The value, once. A second `remove` of the handle gives `None`.
    ///
    /// The slot gets the next generation and goes to the end of the free
    /// queue; at [`GENERATION_MAX`] the slot is retired. Reserves no memory.
    pub fn remove(&mut self, handle: Handle) -> Option<T> {
        let (index, generation) = handle.decode()?;
        let slot = self.slots.get_mut(index)?;
        let next = generation
            .checked_add(1)
            .filter(|next| *next <= GENERATION_MAX);
        let after = match next {
            Some(next) => Slot::Vacant { generation: next },
            None => Slot::Retired,
        };
        let value = match std::mem::replace(slot, after) {
            Slot::Occupied {
                generation: current,
                value,
            } if current == generation => value,
            other => {
                // A free, retired or other-generation slot: put it back.
                *slot = other;
                return None;
            }
        };
        if next.is_some() {
            // Invariant: the reserved room of `free` is at least
            // `slots.len()`, and `free` does not hold `index` yet, so the
            // push does not reserve memory.
            self.free.push_back(index);
        } else {
            // Invariant: `retired + live <= slots.len() <= MAX_CAPACITY`.
            self.retired = self.retired.saturating_add(1);
        }
        // Invariant: the slot was `Occupied`, so `live >= 1`.
        self.live = self.live.saturating_sub(1);
        Some(value)
    }

    /// The number of live values.
    #[must_use]
    pub fn len(&self) -> usize {
        self.live
    }

    /// `true` when the table has no live value.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.live == 0
    }
}

/// Writes the counts of the table, never a value.
impl<T> fmt::Debug for HandleTable<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HandleTable")
            .field("capacity", &self.capacity)
            .field("len", &self.live)
            .field("slots", &self.slots.len())
            .field("free", &self.free.len())
            .field("retired", &self.retired)
            .finish()
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects
)]
mod tests {
    //! Tests that need the private fields: the end of a generation (a slot
    //! that starts near [`GENERATION_MAX`]) and the memory invariants. The
    //! other tests are in `tests/ffi_handle_*.rs`.

    use super::*;
    use proptest::prelude::*;
    use proptest::test_runner::RngSeed;

    impl<T> HandleTable<T> {
        /// Test constructor: a table whose first `slots` slots exist and are
        /// free at `generation`. Compiled only for the unit tests of this
        /// crate, so no other crate can reach it.
        fn with_generation(capacity: usize, slots: usize, generation: u64) -> Self {
            let mut table = Self::new(capacity);
            for index in 0..slots {
                table.slots.push(Slot::Vacant { generation });
                table.free.push_back(index);
            }
            table.check();
            table
        }

        /// Checks every invariant of the table.
        fn check(&self) {
            let mut live = 0;
            let mut retired = 0;
            let mut vacant = Vec::new();
            for (index, slot) in self.slots.iter().enumerate() {
                match slot {
                    Slot::Occupied { generation, .. } => {
                        assert!(*generation <= GENERATION_MAX);
                        live += 1;
                    }
                    Slot::Vacant { generation } => {
                        assert!(*generation <= GENERATION_MAX);
                        vacant.push(index);
                    }
                    Slot::Retired => retired += 1,
                }
            }
            let mut free: Vec<usize> = self.free.iter().copied().collect();
            free.sort_unstable();
            assert_eq!(free, vacant, "free holds every vacant slot once");
            assert_eq!(live, self.live);
            assert_eq!(retired, self.retired);
            assert!(self.capacity <= MAX_CAPACITY);
            assert!(self.live <= self.capacity);
            assert!(self.slots.len() <= self.capacity);
            assert!(self.free.capacity() >= self.slots.len());
        }
    }

    #[test]
    fn ffi_handle_generation_never_wraps() {
        let mut table = HandleTable::with_generation(1, 1, GENERATION_MAX - 1);
        let first = table.insert("a").unwrap();
        assert_eq!(first.raw(), ((GENERATION_MAX - 1) << SLOT_BITS) | 1);
        assert_eq!(table.remove(first), Some("a"));
        let last = table.insert("b").unwrap();
        assert_eq!(last.raw(), (GENERATION_MAX << SLOT_BITS) | 1);
        assert!(i64::try_from(last.raw()).is_ok(), "fits a Java long");
        assert_eq!(table.remove(last), Some("b"));
        table.check();
        assert_eq!(table.retired, 1);
        assert!(table.free.is_empty());
        // The one slot is retired: no new handle, and no old one is valid.
        assert_eq!(table.insert("c"), None);
        for old in [first, last, Handle::from_raw(1)] {
            assert_eq!(table.get(old), None);
            assert_eq!(table.remove(old), None);
        }
        assert!(table.is_empty());
        table.check();
    }

    #[test]
    fn ffi_handle_full_every_free_slot_retired() {
        let mut table = HandleTable::with_generation(3, 2, GENERATION_MAX);
        let a = table.insert(1).unwrap();
        let b = table.insert(2).unwrap();
        let c = table.insert(3).unwrap();
        assert_eq!(c.raw(), 3, "the third slot is new, at generation 0");
        assert_eq!(table.remove(a), Some(1));
        assert_eq!(table.remove(b), Some(2));
        assert_eq!(table.len(), 1);
        assert_eq!(table.insert(4), None, "two slots retired, one live");
        assert_eq!(table.remove(c), Some(3));
        let d = table.insert(5).unwrap();
        assert_eq!(d.raw(), (1 << SLOT_BITS) | 3);
        assert_eq!(table.get(d), Some(&5));
        table.check();
    }

    #[test]
    fn ffi_handle_debug_exact_text_retired() {
        let mut table = HandleTable::with_generation(2, 1, GENERATION_MAX);
        let h = table.insert(7).unwrap();
        assert_eq!(table.remove(h), Some(7));
        assert_eq!(
            format!("{table:?}"),
            "HandleTable { capacity: 2, len: 0, slots: 1, free: 0, retired: 1 }"
        );
    }

    #[test]
    fn ffi_handle_layout_bounds() {
        assert_eq!(GENERATION_BITS, 39);
        assert_eq!(MAX_CAPACITY, 16_777_215);
        assert_eq!(u64::try_from(MAX_CAPACITY).unwrap(), SLOT_MASK);
        let top = Handle::encode(MAX_CAPACITY - 1, GENERATION_MAX).unwrap();
        assert_eq!(top.raw(), u64::try_from(i64::MAX).unwrap());
        assert_eq!(top.decode(), Some((MAX_CAPACITY - 1, GENERATION_MAX)));
        assert_eq!(Handle::encode(MAX_CAPACITY, 0), None);
        assert_eq!(Handle::encode(0, GENERATION_MAX + 1), None);
        assert_eq!(Handle::encode(usize::MAX, 0), None);
        assert_eq!(Handle::from_raw(0).decode(), None);
        assert_eq!(Handle::from_raw((1 << 63) | 1).decode(), None);
        assert_eq!(Handle::from_raw(1 << SLOT_BITS).decode(), None);
    }

    #[test]
    fn ffi_handle_memory_never_above_capacity() {
        for capacity in [0, 1, 2, 3, 4, 5, 7, 9, 33] {
            let mut table = HandleTable::new(capacity);
            assert_eq!(table.slots.capacity(), 0, "new reserves nothing");
            let mut handles = Vec::new();
            while let Some(h) = table.insert(()) {
                handles.push(h);
                table.check();
                assert!(table.slots.capacity() <= capacity);
            }
            assert_eq!(handles.len(), capacity);
            assert_eq!(table.slots.len(), capacity);
            for h in handles {
                assert_eq!(table.remove(h), Some(()));
                table.check();
            }
            // Growth steps: at least MIN_GROWTH, doubling, never above the
            // capacity.
            assert_eq!(table.slots.capacity(), capacity);
        }
    }

    #[test]
    fn ffi_handle_growth_steps() {
        let mut table = HandleTable::new(100);
        let mut seen = Vec::new();
        for _ in 0..100 {
            let _kept = table.insert(()).unwrap();
            let cap = table.slots.capacity();
            if seen.last() != Some(&cap) {
                seen.push(cap);
            }
        }
        assert_eq!(seen, [4, 8, 16, 32, 64, 100]);
        table.check();
    }

    #[derive(Debug, Clone)]
    enum Op {
        Insert,
        Remove(usize),
    }

    fn op() -> impl Strategy<Value = Op> {
        prop_oneof![Just(Op::Insert), any::<usize>().prop_map(Op::Remove)]
    }

    proptest! {
        // Miri is about 1000 times slower than a normal run: a few cases
        // there, the full count on the host.
        #![proptest_config(ProptestConfig {
            cases: if cfg!(miri) { 4 } else { 256 },
            rng_seed: RngSeed::Fixed(9),
            failure_persistence: None,
            ..ProptestConfig::default()
        })]

        #[test]
        fn ffi_handle_prop_invariants(
            capacity in 0usize..6,
            made in 0usize..6,
            start in prop_oneof![Just(0u64), Just(GENERATION_MAX - 2), Just(GENERATION_MAX)],
            ops in prop::collection::vec(op(), 0..60),
        ) {
            let mut table = HandleTable::with_generation(capacity, made.min(capacity), start);
            let mut handles: Vec<Handle> = Vec::new();
            for op in ops {
                match op {
                    Op::Insert => {
                        if let Some(h) = table.insert(()) {
                            handles.push(h);
                        }
                    }
                    Op::Remove(i) if !handles.is_empty() => {
                        let h = handles.swap_remove(i % handles.len());
                        prop_assert_eq!(table.remove(h), Some(()));
                        prop_assert_eq!(table.remove(h), None);
                    }
                    Op::Remove(_) => {}
                }
                table.check();
                prop_assert_eq!(table.len(), handles.len());
            }
        }
    }
}
