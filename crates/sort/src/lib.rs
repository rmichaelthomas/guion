//! Sorting for code whose speed does not rest on it, which costs the browser VM little.
//!
//! The standard library builds a sort of several kilobytes for every type and order it is given.
//! Natively the functions here are the standard ones. In a WebAssembly module every one of them
//! sorts a list of places with one shared sort and then moves the elements there, so each use adds
//! a few hundred bytes. The result is the same: the shared sort is stable, and the unstable forms
//! are only for orders in which equal elements cannot be told apart.

use std::cmp::Ordering;

pub trait ColdSort<T> {
    fn cold_sort(&mut self)
    where
        T: Ord;
    fn cold_sort_by(&mut self, compare: impl FnMut(&T, &T) -> Ordering);
    fn cold_sort_by_key<K: Ord>(&mut self, key: impl FnMut(&T) -> K);
    /// For elements where equal ones are alike.
    fn cold_sort_unstable(&mut self)
    where
        T: Ord;
    /// For orders that leave no two different elements equal.
    fn cold_sort_unstable_by(&mut self, compare: impl FnMut(&T, &T) -> Ordering);
    /// For keys that no two different elements share.
    fn cold_sort_unstable_by_key<K: Ord>(&mut self, key: impl FnMut(&T) -> K);
}

#[cfg(not(target_family = "wasm"))]
impl<T> ColdSort<T> for [T] {
    #[inline]
    fn cold_sort(&mut self)
    where
        T: Ord,
    {
        self.sort();
    }

    #[inline]
    fn cold_sort_by(&mut self, compare: impl FnMut(&T, &T) -> Ordering) {
        self.sort_by(compare);
    }

    #[inline]
    fn cold_sort_by_key<K: Ord>(&mut self, key: impl FnMut(&T) -> K) {
        self.sort_by_key(key);
    }

    #[inline]
    fn cold_sort_unstable(&mut self)
    where
        T: Ord,
    {
        self.sort_unstable();
    }

    #[inline]
    fn cold_sort_unstable_by(&mut self, compare: impl FnMut(&T, &T) -> Ordering) {
        self.sort_unstable_by(compare);
    }

    #[inline]
    fn cold_sort_unstable_by_key<K: Ord>(&mut self, key: impl FnMut(&T) -> K) {
        self.sort_unstable_by_key(key);
    }
}

#[cfg(target_family = "wasm")]
impl<T> ColdSort<T> for [T] {
    fn cold_sort(&mut self)
    where
        T: Ord,
    {
        by_places(self, T::cmp);
    }

    fn cold_sort_by(&mut self, compare: impl FnMut(&T, &T) -> Ordering) {
        by_places(self, compare);
    }

    fn cold_sort_by_key<K: Ord>(&mut self, mut key: impl FnMut(&T) -> K) {
        by_places(self, |a, b| key(a).cmp(&key(b)));
    }

    fn cold_sort_unstable(&mut self)
    where
        T: Ord,
    {
        by_places(self, T::cmp);
    }

    fn cold_sort_unstable_by(&mut self, compare: impl FnMut(&T, &T) -> Ordering) {
        by_places(self, compare);
    }

    fn cold_sort_unstable_by_key<K: Ord>(&mut self, mut key: impl FnMut(&T) -> K) {
        by_places(self, |a, b| key(a).cmp(&key(b)));
    }
}

/// The one sort: the places `0..length` in the order `compare` puts them, equal ones as they were.
#[cfg(any(target_family = "wasm", test))]
#[inline(never)]
fn order(length: usize, compare: &mut dyn FnMut(usize, usize) -> Ordering) -> Vec<usize> {
    let mut places: Vec<usize> = (0..length).collect();
    places.sort_by(|&a, &b| compare(a, b));
    places
}

#[cfg(any(target_family = "wasm", test))]
fn by_places<T>(list: &mut [T], mut compare: impl FnMut(&T, &T) -> Ordering) {
    let mut places = order(list.len(), &mut |a, b| compare(&list[a], &list[b]));
    // Each place names the element that belongs there; follow each ring of moves once.
    for start in 0..list.len() {
        let mut at = start;
        loop {
            let from = places[at];
            places[at] = at;
            if from == start {
                break;
            }
            list.swap(at, from);
            at = from;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sorts_as_the_stable_sort_does() {
        let mut state = 7u32;
        for length in 0..300 {
            let list: Vec<(u32, usize)> = (0..length)
                .map(|i| {
                    state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                    ((state >> 16) % 17, i)
                })
                .collect();
            let mut wanted = list.clone();
            wanted.sort_by_key(|e| e.0);
            let mut found = list;
            by_places(&mut found, |a, b| a.0.cmp(&b.0));
            assert_eq!(found, wanted);
        }
    }
}
