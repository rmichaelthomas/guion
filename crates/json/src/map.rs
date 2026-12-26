//! The object type: members kept in sorted key order, with the order they were inserted in
//! remembered beside it.
//!
//! Iteration, equality and every default output are in key order, exactly as a plain sorted map
//! would give them. The insertion order is extra: a key inserted for the first time goes last,
//! replacing the value of a key keeps its place, removing a key forgets it, and
//! [`Members::iter_in_order`] lists the members that way (how Python's `dict` lists them).
//! Equality ignores the insertion order, and whether the object is kept as an array or a tree.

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
///
/// An object of up to [`SMALL_MEMBERS`] members is one sorted array, which is what most objects
/// in real documents are: no tree node is made for it and a lookup is a search of a few
/// neighbouring keys. A larger object is a sorted tree, so inserting into it stays logarithmic.
/// The two forms list, compare and print the same.
#[derive(Clone)]
pub struct Members<K, V> {
    /// The orders of the members are always 0 up to `len() - 1`, each used once.
    members: Repr<K, V>,
}

/// The most members an object keeps as one sorted array.
const SMALL_MEMBERS: usize = 16;

/// The room a small object takes for its first member.
const FIRST_ROOM: usize = 8;

#[derive(Clone)]
#[allow(clippy::box_collection)]
enum Repr<K, V> {
    /// Sorted by key, at most `SMALL_MEMBERS` long.
    Small(Vec<(K, Slot<V>)>),
    /// Boxed, so that an object is no larger than the tree alone was: sizes of JSON values are
    /// part of what a program is charged.
    Large(Box<BTreeMap<K, Slot<V>>>),
}

impl<K: PartialEq, V: PartialEq> PartialEq for Members<K, V> {
    fn eq(&self, other: &Self) -> bool {
        self.len() == other.len()
            && self
                .raw_iter()
                .zip(other.raw_iter())
                .all(|(left, right)| left.0 == right.0 && left.1.value == right.1.value)
    }
}

impl<K: Eq, V: Eq> Eq for Members<K, V> {}

/// The object of a [`Value`].
pub type Map<K = String, V = Value> = Members<K, V>;

/// Either form's members in key order.
enum Raw<S, L> {
    Small(S),
    Large(L),
}

impl<S, L, T> Iterator for Raw<S, L>
where
    S: Iterator<Item = T>,
    L: Iterator<Item = T>,
{
    type Item = T;

    #[inline]
    fn next(&mut self) -> Option<T> {
        match self {
            Raw::Small(members) => members.next(),
            Raw::Large(members) => members.next(),
        }
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        match self {
            Raw::Small(members) => members.size_hint(),
            Raw::Large(members) => members.size_hint(),
        }
    }
}

impl<S, L, T> DoubleEndedIterator for Raw<S, L>
where
    S: DoubleEndedIterator<Item = T>,
    L: DoubleEndedIterator<Item = T>,
{
    #[inline]
    fn next_back(&mut self) -> Option<T> {
        match self {
            Raw::Small(members) => members.next_back(),
            Raw::Large(members) => members.next_back(),
        }
    }
}

type SmallRef<'a, K, V> = std::iter::Map<
    std::slice::Iter<'a, (K, Slot<V>)>,
    fn(&'a (K, Slot<V>)) -> (&'a K, &'a Slot<V>),
>;
type SmallMut<'a, K, V> = std::iter::Map<
    std::slice::IterMut<'a, (K, Slot<V>)>,
    fn(&'a mut (K, Slot<V>)) -> (&'a K, &'a mut Slot<V>),
>;
type RawRef<'a, K, V> = Raw<SmallRef<'a, K, V>, btree_map::Iter<'a, K, Slot<V>>>;
type RawMut<'a, K, V> = Raw<SmallMut<'a, K, V>, btree_map::IterMut<'a, K, Slot<V>>>;
type RawOwned<K, V> = Raw<std::vec::IntoIter<(K, Slot<V>)>, btree_map::IntoIter<K, Slot<V>>>;

fn pair_ref<K, V>(member: &(K, Slot<V>)) -> (&K, &Slot<V>) {
    (&member.0, &member.1)
}

fn pair_mut<K, V>(member: &mut (K, Slot<V>)) -> (&K, &mut Slot<V>) {
    (&member.0, &mut member.1)
}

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
    Iter<'a, K, V>(RawRef<'a, K, V>) -> (&'a K, &'a V), |(key, slot)| (key, &slot.value)
);
iterator!(
    IterMut<'a, K, V>(RawMut<'a, K, V>) -> (&'a K, &'a mut V), |(key, slot)| (key, &mut slot.value)
);
iterator!(
    /// The keys in key order.
    Keys<'a, K, V>(RawRef<'a, K, V>) -> &'a K, |(key, _)| key
);
iterator!(
    Values<'a, K, V>(RawRef<'a, K, V>) -> &'a V, |(_, slot)| &slot.value
);
iterator!(
    ValuesMut<'a, K, V>(RawMut<'a, K, V>) -> &'a mut V, |(_, slot)| &mut slot.value
);
iterator!(
    IntoIter<K, V>(RawOwned<K, V>) -> (K, V), |(key, slot)| (key, slot.value)
);
iterator!(
    IntoKeys<K, V>(RawOwned<K, V>) -> K, |(key, _)| key
);
iterator!(
    IntoValues<K, V>(RawOwned<K, V>) -> V, |(_, slot)| slot.value
);

impl<K, V> Default for Members<K, V> {
    fn default() -> Self {
        Members {
            members: Repr::Small(Vec::new()),
        }
    }
}

impl<K, V> Members<K, V> {
    pub fn len(&self) -> usize {
        match &self.members {
            Repr::Small(members) => members.len(),
            Repr::Large(members) => members.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn raw_iter(&self) -> RawRef<'_, K, V> {
        match &self.members {
            Repr::Small(members) => Raw::Small(members.iter().map(pair_ref as fn(_) -> _)),
            Repr::Large(members) => Raw::Large(members.iter()),
        }
    }

    fn raw_iter_mut(&mut self) -> RawMut<'_, K, V> {
        match &mut self.members {
            Repr::Small(members) => Raw::Small(members.iter_mut().map(pair_mut as fn(_) -> _)),
            Repr::Large(members) => Raw::Large(members.iter_mut()),
        }
    }

    fn raw_into_iter(self) -> RawOwned<K, V> {
        match self.members {
            Repr::Small(members) => Raw::Small(members.into_iter()),
            Repr::Large(members) => Raw::Large(members.into_iter()),
        }
    }

    /// The members in key order.
    pub fn iter(&self) -> Iter<'_, K, V> {
        Iter(self.raw_iter())
    }

    pub fn iter_mut(&mut self) -> IterMut<'_, K, V> {
        IterMut(self.raw_iter_mut())
    }

    pub fn keys(&self) -> Keys<'_, K, V> {
        Keys(self.raw_iter())
    }

    pub fn values(&self) -> Values<'_, K, V> {
        Values(self.raw_iter())
    }

    pub fn values_mut(&mut self) -> ValuesMut<'_, K, V> {
        ValuesMut(self.raw_iter_mut())
    }

    pub fn into_keys(self) -> IntoKeys<K, V> {
        IntoKeys(self.raw_into_iter())
    }

    pub fn into_values(self) -> IntoValues<K, V> {
        IntoValues(self.raw_into_iter())
    }

    pub fn first_key_value(&self) -> Option<(&K, &V)> {
        self.iter().next()
    }

    pub fn last_key_value(&self) -> Option<(&K, &V)> {
        self.iter().next_back()
    }

    /// The members in the order they were inserted in (a parsed object: the order its text
    /// writes them).
    pub fn iter_in_order(&self) -> Vec<(&K, &V)> {
        let mut members: Vec<(u32, &K, &V)> = self
            .raw_iter()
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
            .raw_into_iter()
            .map(|(key, slot)| (slot.order, key, slot.value))
            .collect();
        members.cold_sort_unstable_by_key(|member| member.0);
        members.into_iter().map(|(_, key, value)| (key, value))
    }
}

/// Where `key` is in a small object's members, or where it would go.
#[inline]
fn small_position<K, V, Q>(members: &[(K, Slot<V>)], key: &Q) -> Result<usize, usize>
where
    K: Borrow<Q>,
    Q: ?Sized + Ord,
{
    members.binary_search_by(|member| member.0.borrow().cmp(key))
}

impl<K: Ord, V> Members<K, V> {
    pub fn new() -> Self {
        Members::default()
    }

    pub fn clear(&mut self) {
        self.members = Repr::Small(Vec::new());
    }

    fn slot<Q>(&self, key: &Q) -> Option<(&K, &Slot<V>)>
    where
        K: Borrow<Q>,
        Q: ?Sized + Ord,
    {
        match &self.members {
            Repr::Small(members) => {
                let member = &members[small_position(members, key).ok()?];
                Some((&member.0, &member.1))
            }
            Repr::Large(members) => members.get_key_value(key),
        }
    }

    pub fn get<Q>(&self, key: &Q) -> Option<&V>
    where
        K: Borrow<Q>,
        Q: ?Sized + Ord,
    {
        self.slot(key).map(|(_, slot)| &slot.value)
    }

    pub fn get_key_value<Q>(&self, key: &Q) -> Option<(&K, &V)>
    where
        K: Borrow<Q>,
        Q: ?Sized + Ord,
    {
        self.slot(key).map(|(key, slot)| (key, &slot.value))
    }

    pub fn contains_key<Q>(&self, key: &Q) -> bool
    where
        K: Borrow<Q>,
        Q: ?Sized + Ord,
    {
        self.slot(key).is_some()
    }

    pub fn get_mut<Q>(&mut self, key: &Q) -> Option<&mut V>
    where
        K: Borrow<Q>,
        Q: ?Sized + Ord,
    {
        match &mut self.members {
            Repr::Small(members) => {
                let position = small_position(members, key).ok()?;
                Some(&mut members[position].1.value)
            }
            Repr::Large(members) => members.get_mut(key).map(|slot| &mut slot.value),
        }
    }

    /// Inserts a member and returns the value it replaced. A new key goes last in insertion
    /// order; replacing a key's value keeps its place.
    pub fn insert(&mut self, key: K, value: V) -> Option<V> {
        let next = self.len() as u32;
        if let Repr::Small(members) = &mut self.members {
            match small_position(members, &key) {
                Ok(position) => {
                    return Some(std::mem::replace(&mut members[position].1.value, value));
                }
                Err(position) if members.len() < SMALL_MEMBERS => {
                    if members.capacity() == 0 {
                        members.reserve_exact(FIRST_ROOM);
                    }
                    members.insert(position, (key, Slot { order: next, value }));
                    return None;
                }
                Err(_) => {
                    let grown = std::mem::take(members).into_iter().collect();
                    self.members = Repr::Large(Box::new(grown));
                }
            }
        }
        let Repr::Large(members) = &mut self.members else {
            unreachable!("a full small object was just made large");
        };
        match members.entry(key) {
            btree_map::Entry::Occupied(mut slot) => {
                Some(std::mem::replace(&mut slot.get_mut().value, value))
            }
            btree_map::Entry::Vacant(slot) => {
                slot.insert(Slot { order: next, value });
                None
            }
        }
    }

    /// Where a member with `key` would be added, for [`Members::insert_vacant`]; `None` when
    /// the key is already a member.
    pub fn vacancy<Q>(&self, key: &Q) -> Option<usize>
    where
        K: Borrow<Q>,
        Q: ?Sized + Ord,
    {
        match &self.members {
            Repr::Small(members) => small_position(members, key).err(),
            Repr::Large(members) => (!members.contains_key(key)).then_some(usize::MAX),
        }
    }

    /// Adds a member whose key [`Members::vacancy`] answered `place` for, with no member added
    /// or removed since: the key is not searched for a second time.
    pub fn insert_vacant(&mut self, place: usize, key: K, value: V) {
        if let Repr::Small(members) = &mut self.members {
            if members.len() < SMALL_MEMBERS && place <= members.len() {
                debug_assert!(small_position(members, &key) == Err(place));
                if members.capacity() == 0 {
                    members.reserve_exact(FIRST_ROOM);
                }
                let order = members.len() as u32;
                members.insert(place, (key, Slot { order, value }));
                return;
            }
        }
        self.insert(key, value);
    }

    pub fn remove<Q>(&mut self, key: &Q) -> Option<V>
    where
        K: Borrow<Q>,
        Q: ?Sized + Ord,
    {
        self.remove_entry(key).map(|(_, value)| value)
    }

    pub fn remove_entry<Q>(&mut self, key: &Q) -> Option<(K, V)>
    where
        K: Borrow<Q>,
        Q: ?Sized + Ord,
    {
        let (key, slot) = match &mut self.members {
            Repr::Small(members) => {
                let position = small_position(members, key).ok()?;
                members.remove(position)
            }
            Repr::Large(members) => members.remove_entry(key)?,
        };
        self.close_gap(slot.order);
        Some((key, slot.value))
    }

    /// Renumbers after the member that had order `gone` was removed.
    fn close_gap(&mut self, gone: u32) {
        for (_, slot) in self.raw_iter_mut() {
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

    pub fn retain<F>(&mut self, mut keep: F)
    where
        F: FnMut(&K, &mut V) -> bool,
    {
        match &mut self.members {
            Repr::Small(members) => {
                members.retain_mut(|(key, slot)| keep(key, &mut slot.value));
            }
            Repr::Large(members) => members.retain(|key, slot| keep(key, &mut slot.value)),
        }
        let mut orders: Vec<u32> = self.raw_iter().map(|(_, slot)| slot.order).collect();
        orders.cold_sort_unstable();
        for (_, slot) in self.raw_iter_mut() {
            slot.order = orders.partition_point(|&order| order < slot.order) as u32;
        }
    }
}

/// The result of [`Members::entry`].
pub struct Entry<'a, K, V> {
    map: &'a mut Members<K, V>,
    key: K,
}

impl<'a, K: Ord + Clone, V> Entry<'a, K, V> {
    pub fn or_insert(self, value: V) -> &'a mut V {
        if !self.map.contains_key(&self.key) {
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
        IntoIter(self.raw_into_iter())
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

#[cfg(test)]
mod tests {
    use super::*;

    /// The object a plain sorted map and a list of keys in insertion order describe.
    #[derive(Default)]
    struct Model {
        sorted: BTreeMap<String, i64>,
        inserted: Vec<String>,
    }

    fn check(object: &Members<String, i64>, model: &Model) {
        assert_eq!(object.len(), model.sorted.len());
        assert_eq!(object.is_empty(), model.sorted.is_empty());
        let listed: Vec<(String, i64)> = object.iter().map(|(k, v)| (k.clone(), *v)).collect();
        let expected: Vec<(String, i64)> =
            model.sorted.iter().map(|(k, v)| (k.clone(), *v)).collect();
        assert_eq!(listed, expected);
        let backwards: Vec<&String> = object.keys().rev().collect();
        assert_eq!(backwards, model.sorted.keys().rev().collect::<Vec<_>>());
        assert_eq!(
            object.values().copied().collect::<Vec<_>>(),
            model.sorted.values().copied().collect::<Vec<_>>()
        );
        assert_eq!(
            object.keys_in_order(),
            model.inserted.iter().collect::<Vec<_>>()
        );
        assert_eq!(object.first_key_value(), model.sorted.first_key_value());
        assert_eq!(object.last_key_value(), model.sorted.last_key_value());
        assert_eq!(object.iter().len(), model.sorted.len());
    }

    /// Small and large objects behave as one sorted map with an insertion order, through growth
    /// past the small form, replacement, removal and `retain`.
    #[test]
    fn both_forms_agree_with_a_sorted_map_and_an_insertion_order() {
        let mut state = 0x2545_f491_4f6c_dd1du64;
        let mut next = move |bound: u64| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state % bound
        };
        for round in 0..200 {
            let keys = [3, 9, 17, 18, 40, 200][round % 6];
            let mut object: Members<String, i64> = Members::new();
            let mut model = Model::default();
            for step in 0..(keys * 3) {
                let key = format!("k{}", next(keys));
                match next(10) {
                    0..=5 => {
                        let value = step as i64;
                        let old = object.insert(key.clone(), value);
                        assert_eq!(old, model.sorted.insert(key.clone(), value));
                        if old.is_none() {
                            model.inserted.push(key);
                        }
                    }
                    6 | 7 => {
                        let old = object.remove(&key);
                        assert_eq!(old, model.sorted.remove(&key));
                        model.inserted.retain(|known| *known != key);
                    }
                    8 => {
                        assert_eq!(object.get(&key), model.sorted.get(&key));
                        assert_eq!(object.contains_key(&key), model.sorted.contains_key(&key));
                        if let Some(value) = object.get_mut(&key) {
                            *value += 1;
                            *model.sorted.get_mut(&key).unwrap() += 1;
                        }
                        assert_eq!(object.get_key_value(&key), model.sorted.get_key_value(&key));
                    }
                    _ => {
                        let cut = next(keys) as i64;
                        object.retain(|_, value| *value % 7 != cut % 7);
                        model.sorted.retain(|_, value| *value % 7 != cut % 7);
                        let kept = &model.sorted;
                        model.inserted.retain(|known| kept.contains_key(known));
                    }
                }
                check(&object, &model);
            }
            let copy = object.clone();
            assert!(copy == object);
            let rebuilt: Members<String, i64> = object
                .iter_in_order()
                .into_iter()
                .rev()
                .map(|(key, value)| (key.clone(), *value))
                .collect();
            assert!(rebuilt == object, "equality ignores insertion order");
            let owned: Vec<(String, i64)> = copy.into_iter_in_order().collect();
            assert_eq!(
                owned.iter().map(|(key, _)| key).collect::<Vec<_>>(),
                model.inserted.iter().collect::<Vec<_>>()
            );
            assert_eq!(
                object.clone().into_keys().collect::<Vec<_>>(),
                model.sorted.keys().cloned().collect::<Vec<_>>()
            );
            assert_eq!(
                object.into_values().collect::<Vec<_>>(),
                model.sorted.values().copied().collect::<Vec<_>>()
            );
        }
    }

    /// The object is as large as the sorted tree it used to be, and a value as large as it was.
    #[test]
    fn an_object_is_the_size_of_a_sorted_tree() {
        assert_eq!(
            std::mem::size_of::<Map<String, Value>>(),
            std::mem::size_of::<BTreeMap<String, Slot<Value>>>()
        );
        assert_eq!(std::mem::size_of::<Map<String, Value>>(), 24);
        assert_eq!(std::mem::size_of::<Value>(), 32);
    }

    /// An object that outgrew the small form equals one of the same members that never did.
    #[test]
    fn a_large_object_that_shrank_equals_a_small_one() {
        let mut large: Members<String, i64> = (0..40).map(|n| (format!("k{n:02}"), n)).collect();
        large.retain(|_, value| *value < 5);
        let small: Members<String, i64> = (0..5).map(|n| (format!("k{n:02}"), n)).collect();
        assert!(large == small);
        assert_eq!(large.keys_in_order(), small.keys_in_order());
    }
}
