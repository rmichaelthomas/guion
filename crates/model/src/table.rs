//! A hash table for `Map`'s storage: entries live in one dense vector (with their hashes), and a
//! power-of-two array of 32-bit indices points into it. Lookups take a hash the caller already
//! computed, keys are hashed once for the lifetime of the entry (growing re-reads the stored
//! hash), and small tables have no index array at all, only a scan over the stored hashes.

/// The size up to which lookups scan the entries instead of probing an index array.
const SCAN_LIMIT: usize = 8;
const EMPTY: u32 = u32::MAX;

#[derive(Clone)]
pub struct Table<T> {
    entries: Vec<(u64, T)>,
    /// Empty (`EMPTY`) while the table is small; otherwise a power of two at least twice
    /// `entries.len()`, linear probing, no tombstones (removal shifts the cluster back).
    indices: Vec<u32>,
}

impl<T> Default for Table<T> {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            indices: Vec::new(),
        }
    }
}

impl<T> Table<T> {
    #[inline]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    #[inline]
    fn ideal(&self, hash: u64) -> usize {
        (hash as usize) & (self.indices.len() - 1)
    }

    /// The position in the entry vector of the entry with this hash for which `eq` holds.
    #[inline]
    pub fn find(&self, hash: u64, eq: impl Fn(&T) -> bool) -> Option<usize> {
        if self.indices.is_empty() {
            return self
                .entries
                .iter()
                .position(|(stored, value)| *stored == hash && eq(value));
        }
        let mask = self.indices.len() - 1;
        let mut slot = self.ideal(hash);
        loop {
            let index = self.indices[slot];
            if index == EMPTY {
                return None;
            }
            let (stored, value) = &self.entries[index as usize];
            if *stored == hash && eq(value) {
                return Some(index as usize);
            }
            slot = (slot + 1) & mask;
        }
    }

    #[inline]
    pub fn get(&self, position: usize) -> &T {
        &self.entries[position].1
    }

    #[inline]
    pub fn get_mut(&mut self, position: usize) -> &mut T {
        &mut self.entries[position].1
    }

    /// Adds an entry known not to be in the table.
    pub fn insert_unique(&mut self, hash: u64, value: T) {
        let position = self.entries.len();
        assert!(position < EMPTY as usize - 1, "map is too large");
        self.entries.push((hash, value));
        if self.indices.is_empty() {
            if self.entries.len() <= SCAN_LIMIT {
                return;
            }
            self.rebuild(self.entries.len() * 2);
            return;
        }
        if self.entries.len() * 2 > self.indices.len() {
            self.rebuild(self.indices.len() * 2);
            return;
        }
        let mask = self.indices.len() - 1;
        let mut slot = self.ideal(hash);
        while self.indices[slot] != EMPTY {
            slot = (slot + 1) & mask;
        }
        self.indices[slot] = position as u32;
    }

    fn rebuild(&mut self, at_least: usize) {
        let size = at_least.next_power_of_two().max(16);
        let mask = size - 1;
        let mut indices = vec![EMPTY; size];
        for (position, (hash, _)) in self.entries.iter().enumerate() {
            let mut slot = (*hash as usize) & mask;
            while indices[slot] != EMPTY {
                slot = (slot + 1) & mask;
            }
            indices[slot] = position as u32;
        }
        self.indices = indices;
    }

    /// Removes the entry at `position`; the last entry takes its place in the vector.
    pub fn remove_at(&mut self, position: usize) -> T {
        if !self.indices.is_empty() {
            self.unlink(self.entries[position].0, position as u32);
            let last = self.entries.len() - 1;
            if position != last {
                // The last entry moves into `position`: repoint its index.
                let moved_hash = self.entries[last].0;
                let mask = self.indices.len() - 1;
                let mut slot = self.ideal(moved_hash);
                while self.indices[slot] != last as u32 {
                    slot = (slot + 1) & mask;
                }
                self.indices[slot] = position as u32;
            }
        }
        self.entries.swap_remove(position).1
    }

    /// Takes the index `target` (the entry with `hash`) out of the probe array, shifting the
    /// entries behind it back so every probe sequence stays unbroken.
    fn unlink(&mut self, hash: u64, target: u32) {
        let mask = self.indices.len() - 1;
        let mut hole = self.ideal(hash);
        while self.indices[hole] != target {
            hole = (hole + 1) & mask;
        }
        let mut next = (hole + 1) & mask;
        loop {
            let index = self.indices[next];
            if index == EMPTY {
                break;
            }
            let ideal = self.ideal(self.entries[index as usize].0);
            // Move the entry into the hole unless its ideal slot lies between the hole and it.
            if (next.wrapping_sub(ideal) & mask) >= (next.wrapping_sub(hole) & mask) {
                self.indices[hole] = index;
                hole = next;
            }
            next = (next + 1) & mask;
        }
        self.indices[hole] = EMPTY;
    }

    pub fn iter(&self) -> impl ExactSizeIterator<Item = &T> {
        self.entries.iter().map(|(_, value)| value)
    }
}

impl<T> IntoIterator for Table<T> {
    type Item = T;
    type IntoIter = std::iter::Map<std::vec::IntoIter<(u64, T)>, fn((u64, T)) -> T>;

    fn into_iter(self) -> Self::IntoIter {
        fn value<T>(entry: (u64, T)) -> T {
            entry.1
        }
        self.entries
            .into_iter()
            .map(value::<T> as fn((u64, T)) -> T)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use guion_sort::ColdSort as _;
    use std::collections::HashMap;

    fn hash_of(key: u32) -> u64 {
        // A poor hash on purpose: many collisions and long clusters.
        u64::from(key % 37) | (u64::from(key % 5) << 20)
    }

    #[test]
    fn it_matches_a_std_map_through_inserts_updates_and_removals() {
        let mut table: Table<(u32, u64)> = Table::default();
        let mut model: HashMap<u32, u64> = HashMap::new();
        let mut state = 0x1234_5678_9abc_def0u64;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        for round in 0..60_000 {
            let key = (next() % 700) as u32;
            let hash = hash_of(key);
            let found = table.find(hash, |entry| entry.0 == key);
            match next() % 3 {
                0 => {
                    let value = next();
                    match found {
                        Some(position) => table.get_mut(position).1 = value,
                        None => table.insert_unique(hash, (key, value)),
                    }
                    model.insert(key, value);
                }
                1 => {
                    let removed = found.map(|position| table.remove_at(position));
                    assert_eq!(
                        removed.map(|entry| entry.1),
                        model.remove(&key),
                        "round {round}"
                    );
                }
                _ => {
                    assert_eq!(
                        found.map(|position| table.get(position).1),
                        model.get(&key).copied()
                    );
                }
            }
            assert_eq!(table.len(), model.len());
        }
        let mut left: Vec<(u32, u64)> = table.into_iter().collect();
        left.cold_sort();
        let mut right: Vec<(u32, u64)> = model.into_iter().collect();
        right.cold_sort();
        assert_eq!(left, right);
    }

    #[test]
    fn small_tables_have_no_index_and_grow_past_the_scan_limit() {
        let mut table: Table<u32> = Table::default();
        for key in 0..SCAN_LIMIT as u32 {
            table.insert_unique(u64::from(key), key);
        }
        assert!(table.indices.is_empty());
        table.insert_unique(99, 99);
        assert!(!table.indices.is_empty());
        for key in 0..SCAN_LIMIT as u32 {
            assert_eq!(
                table
                    .find(u64::from(key), |v| *v == key)
                    .map(|p| *table.get(p)),
                Some(key)
            );
        }
        assert!(table.find(99, |v| *v == 99).is_some());
        assert!(table.find(98, |v| *v == 98).is_none());
    }
}
