//! The object type: members kept in sorted key order, with the order they were inserted in
//! remembered beside it.
//!
//! Iteration, equality and every default output are in key order, exactly as a plain sorted map
//! would give them. The insertion order is extra: a key inserted for the first time goes last,
//! replacing the value of a key keeps its place, removing a key forgets it, and
//! [`Members::iter_in_order`] lists the members that way (how Python's `dict` lists them).
//! Equality ignores the insertion order.

use crate::value::Value;
use guion_sort::ColdSort as _;
use std::borrow::Borrow;
use std::collections::btree_map::{self, BTreeMap};
use std::fmt::{self, Debug};
use std::ops::Index;

/// A member's value and the place it was inserted at.
#[derive(Clone)]
#[doc(hidden)]
pub struct Slot<V> {
    order: u32,
    value: V,
}

impl<V: PartialEq> PartialEq for Slot<V> {
    fn eq(&self, other: &Self) -> bool {
        self.value == other.value
    }
}

impl<V: Eq> Eq for Slot<V> {}

/// A JSON object. Members are kept sorted by key, so iteration and output are in key order; the
/// order they were inserted in is remembered too.
#[derive(Clone, PartialEq, Eq)]
pub struct Members<K, V> {
    /// The orders of the members are always 0 up to `len() - 1`, each used once.
    members: BTreeMap<K, Slot<V>>,
}

/// The object of a [`Value`].
pub type Map<K = String, V = Value> = Members<K, V>;

macro_rules! iterator {
    ($(#[$meta:meta])* $name:ident<$($life:lifetime,)? $k:ident, $v:ident>($inner:ty) -> $item:ty, |$pattern:pat_param| $map:expr) => {
        $(#[$meta])*
        pub struct $name<$($life,)? $k, $v>($inner);

        impl<$($life,)? $k, $v> Iterator for $name<$($life,)? $k, $v> {
            type Item = $item;

            #[inline]
            fn next(&mut self) -> Option<Self::Item> {
                self.0.next().map(|$pattern| $map)
            }

            #[inline]
            fn size_hint(&self) -> (usize, Option<usize>) {
                self.0.size_hint()
            }
        }

        impl<$($life,)? $k, $v> DoubleEndedIterator for $name<$($life,)? $k, $v> {
            #[inline]
            fn next_back(&mut self) -> Option<Self::Item> {
                self.0.next_back().map(|$pattern| $map)
            }
        }

        impl<$($life,)? $k, $v> ExactSizeIterator for $name<$($life,)? $k, $v> {}
    };
}

iterator!(
    /// The members in key order.
    Iter<'a, K, V>(btree_map::Iter<'a, K, Slot<V>>) -> (&'a K, &'a V), |(key, slot)| (key, &slot.value)
);
iterator!(
    IterMut<'a, K, V>(btree_map::IterMut<'a, K, Slot<V>>) -> (&'a K, &'a mut V), |(key, slot)| (key, &mut slot.value)
);
iterator!(
    Values<'a, K, V>(btree_map::Values<'a, K, Slot<V>>) -> &'a V, |slot| &slot.value
);
iterator!(
    ValuesMut<'a, K, V>(btree_map::ValuesMut<'a, K, Slot<V>>) -> &'a mut V, |slot| &mut slot.value
);
iterator!(
    IntoIter<K, V>(btree_map::IntoIter<K, Slot<V>>) -> (K, V), |(key, slot)| (key, slot.value)
);
iterator!(
    IntoValues<K, V>(btree_map::IntoValues<K, Slot<V>>) -> V, |slot| slot.value
);

impl<K, V> Default for Members<K, V> {
    fn default() -> Self {
        Members {
            members: BTreeMap::new(),
        }
    }
}

impl<K: Ord, V> Members<K, V> {
    pub fn new() -> Self {
        Members::default()
    }

    pub fn clear(&mut self) {
        self.members.clear();
    }

    pub fn get<Q>(&self, key: &Q) -> Option<&V>
    where
        K: Borrow<Q>,
        Q: ?Sized + Ord,
    {
        self.members.get(key).map(|slot| &slot.value)
    }

    pub fn get_key_value<Q>(&self, key: &Q) -> Option<(&K, &V)>
    where
        K: Borrow<Q>,
        Q: ?Sized + Ord,
    {
        self.members
            .get_key_value(key)
            .map(|(key, slot)| (key, &slot.value))
    }

    pub fn contains_key<Q>(&self, key: &Q) -> bool
    where
        K: Borrow<Q>,
        Q: ?Sized + Ord,
    {
        self.members.contains_key(key)
    }

    pub fn get_mut<Q>(&mut self, key: &Q) -> Option<&mut V>
    where
        K: Borrow<Q>,
        Q: ?Sized + Ord,
    {
        self.members.get_mut(key).map(|slot| &mut slot.value)
    }

    /// Inserts a member and returns the value it replaced. A new key goes last in insertion
    /// order; replacing a key's value keeps its place.
    pub fn insert(&mut self, key: K, value: V) -> Option<V> {
        let next = self.members.len() as u32;
        match self.members.entry(key) {
            btree_map::Entry::Occupied(mut slot) => {
                Some(std::mem::replace(&mut slot.get_mut().value, value))
            }
            btree_map::Entry::Vacant(slot) => {
                slot.insert(Slot { order: next, value });
                None
            }
        }
    }

    pub fn remove<Q>(&mut self, key: &Q) -> Option<V>
    where
        K: Borrow<Q>,
        Q: ?Sized + Ord,
    {
        let slot = self.members.remove(key)?;
        self.close_gap(slot.order);
        Some(slot.value)
    }

    pub fn remove_entry<Q>(&mut self, key: &Q) -> Option<(K, V)>
    where
        K: Borrow<Q>,
        Q: ?Sized + Ord,
    {
        let (key, slot) = self.members.remove_entry(key)?;
        self.close_gap(slot.order);
        Some((key, slot.value))
    }

    /// Renumbers after the member that had order `gone` was removed.
    fn close_gap(&mut self, gone: u32) {
        for slot in self.members.values_mut() {
            if slot.order > gone {
                slot.order -= 1;
            }
        }
    }

    /// Moves every member of `other` in, in `other`'s insertion order.
    pub fn append(&mut self, other: &mut Self)
    where
        K: Clone,
    {
        let taken = std::mem::take(other);
        for (key, value) in taken.into_iter_in_order() {
            self.insert(key, value);
        }
    }

    /// The member for `key`, inserting `value` last when there is none, as
    /// `entry(key).or_insert(value)` does for a map.
    pub fn entry(&mut self, key: K) -> Entry<'_, K, V> {
        Entry { map: self, key }
    }

    pub fn len(&self) -> usize {
        self.members.len()
    }

    pub fn is_empty(&self) -> bool {
        self.members.is_empty()
    }

    /// The members in key order.
    pub fn iter(&self) -> Iter<'_, K, V> {
        Iter(self.members.iter())
    }

    pub fn iter_mut(&mut self) -> IterMut<'_, K, V> {
        IterMut(self.members.iter_mut())
    }

    pub fn keys(&self) -> btree_map::Keys<'_, K, Slot<V>> {
        self.members.keys()
    }

    pub fn values(&self) -> Values<'_, K, V> {
        Values(self.members.values())
    }

    pub fn values_mut(&mut self) -> ValuesMut<'_, K, V> {
        ValuesMut(self.members.values_mut())
    }

    pub fn into_keys(self) -> btree_map::IntoKeys<K, Slot<V>> {
        self.members.into_keys()
    }

    pub fn into_values(self) -> IntoValues<K, V> {
        IntoValues(self.members.into_values())
    }

    pub fn retain<F>(&mut self, mut keep: F)
    where
        F: FnMut(&K, &mut V) -> bool,
    {
        self.members.retain(|key, slot| keep(key, &mut slot.value));
        let mut orders: Vec<u32> = self.members.values().map(|slot| slot.order).collect();
        orders.cold_sort_unstable();
        for slot in self.members.values_mut() {
            slot.order = orders.partition_point(|&order| order < slot.order) as u32;
        }
    }

    pub fn first_key_value(&self) -> Option<(&K, &V)> {
        self.members
            .first_key_value()
            .map(|(key, slot)| (key, &slot.value))
    }

    pub fn last_key_value(&self) -> Option<(&K, &V)> {
        self.members
            .last_key_value()
            .map(|(key, slot)| (key, &slot.value))
    }

    /// The members in the order they were inserted in (a parsed object: the order its text
    /// writes them).
    pub fn iter_in_order(&self) -> Vec<(&K, &V)> {
        let mut members: Vec<(u32, &K, &V)> = self
            .members
            .iter()
            .map(|(key, slot)| (slot.order, key, &slot.value))
            .collect();
        members.cold_sort_unstable_by_key(|member| member.0);
        members
            .into_iter()
            .map(|(_, key, value)| (key, value))
            .collect()
    }

    /// The keys in insertion order.
    pub fn keys_in_order(&self) -> Vec<&K> {
        self.iter_in_order()
            .into_iter()
            .map(|(key, _)| key)
            .collect()
    }

    /// The members in the order they were inserted in, consuming the object.
    pub fn into_iter_in_order(self) -> impl Iterator<Item = (K, V)> {
        let mut members: Vec<(u32, K, V)> = self
            .members
            .into_iter()
            .map(|(key, slot)| (slot.order, key, slot.value))
            .collect();
        members.cold_sort_unstable_by_key(|member| member.0);
        members.into_iter().map(|(_, key, value)| (key, value))
    }
}

/// The result of [`Members::entry`].
pub struct Entry<'a, K, V> {
    map: &'a mut Members<K, V>,
    key: K,
}

impl<'a, K: Ord + Clone, V> Entry<'a, K, V> {
    pub fn or_insert(self, value: V) -> &'a mut V {
        if !self.map.members.contains_key(&self.key) {
            self.map.insert(self.key.clone(), value);
        }
        self.map
            .get_mut(&self.key)
            .expect("the member was just inserted")
    }
}

impl<K: Ord + Debug, V: Debug> Debug for Members<K, V> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_map().entries(self.iter()).finish()
    }
}

impl Index<&str> for Members<String, Value> {
    type Output = Value;

    fn index(&self, key: &str) -> &Value {
        self.get(key).expect("no entry found for key")
    }
}

impl<K: Ord, V> FromIterator<(K, V)> for Members<K, V> {
    fn from_iter<I: IntoIterator<Item = (K, V)>>(iter: I) -> Self {
        let mut map = Members::new();
        for (key, value) in iter {
            map.insert(key, value);
        }
        map
    }
}

impl<K: Ord, V> Extend<(K, V)> for Members<K, V> {
    fn extend<I: IntoIterator<Item = (K, V)>>(&mut self, iter: I) {
        for (key, value) in iter {
            self.insert(key, value);
        }
    }
}

impl<K: Ord, V> IntoIterator for Members<K, V> {
    type Item = (K, V);
    type IntoIter = IntoIter<K, V>;

    fn into_iter(self) -> Self::IntoIter {
        IntoIter(self.members.into_iter())
    }
}

impl<'a, K: Ord, V> IntoIterator for &'a Members<K, V> {
    type Item = (&'a K, &'a V);
    type IntoIter = Iter<'a, K, V>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl<'a, K: Ord, V> IntoIterator for &'a mut Members<K, V> {
    type Item = (&'a K, &'a mut V);
    type IntoIter = IterMut<'a, K, V>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter_mut()
    }
}
