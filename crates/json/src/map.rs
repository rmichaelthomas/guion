//! The object type: members kept in sorted key order.

use crate::value::Value;
use std::collections::btree_map::{self, BTreeMap};
use std::fmt::{self, Debug};
use std::ops::Index;

/// A JSON object. Members are kept sorted by key, so iteration and output are in key order.
#[derive(Clone, PartialEq, Eq, Default)]
pub struct Map<K = String, V = Value> {
    members: BTreeMap<K, V>,
}

impl Map<String, Value> {
    pub fn new() -> Self {
        Map {
            members: BTreeMap::new(),
        }
    }

    pub fn clear(&mut self) {
        self.members.clear();
    }

    pub fn get<Q>(&self, key: &Q) -> Option<&Value>
    where
        String: std::borrow::Borrow<Q>,
        Q: ?Sized + Ord,
    {
        self.members.get(key)
    }

    pub fn get_key_value<Q>(&self, key: &Q) -> Option<(&String, &Value)>
    where
        String: std::borrow::Borrow<Q>,
        Q: ?Sized + Ord,
    {
        self.members.get_key_value(key)
    }

    pub fn contains_key<Q>(&self, key: &Q) -> bool
    where
        String: std::borrow::Borrow<Q>,
        Q: ?Sized + Ord,
    {
        self.members.contains_key(key)
    }

    pub fn get_mut<Q>(&mut self, key: &Q) -> Option<&mut Value>
    where
        String: std::borrow::Borrow<Q>,
        Q: ?Sized + Ord,
    {
        self.members.get_mut(key)
    }

    /// Inserts a member and returns the value it replaced.
    pub fn insert(&mut self, key: String, value: Value) -> Option<Value> {
        self.members.insert(key, value)
    }

    pub fn remove<Q>(&mut self, key: &Q) -> Option<Value>
    where
        String: std::borrow::Borrow<Q>,
        Q: ?Sized + Ord,
    {
        self.members.remove(key)
    }

    pub fn remove_entry<Q>(&mut self, key: &Q) -> Option<(String, Value)>
    where
        String: std::borrow::Borrow<Q>,
        Q: ?Sized + Ord,
    {
        self.members.remove_entry(key)
    }

    pub fn append(&mut self, other: &mut Self) {
        self.members.append(&mut other.members);
    }

    pub fn entry<S: Into<String>>(&mut self, key: S) -> btree_map::Entry<'_, String, Value> {
        self.members.entry(key.into())
    }

    pub fn len(&self) -> usize {
        self.members.len()
    }

    pub fn is_empty(&self) -> bool {
        self.members.is_empty()
    }

    pub fn iter(&self) -> btree_map::Iter<'_, String, Value> {
        self.members.iter()
    }

    pub fn iter_mut(&mut self) -> btree_map::IterMut<'_, String, Value> {
        self.members.iter_mut()
    }

    pub fn keys(&self) -> btree_map::Keys<'_, String, Value> {
        self.members.keys()
    }

    pub fn values(&self) -> btree_map::Values<'_, String, Value> {
        self.members.values()
    }

    pub fn values_mut(&mut self) -> btree_map::ValuesMut<'_, String, Value> {
        self.members.values_mut()
    }

    pub fn into_keys(self) -> btree_map::IntoKeys<String, Value> {
        self.members.into_keys()
    }

    pub fn into_values(self) -> btree_map::IntoValues<String, Value> {
        self.members.into_values()
    }

    pub fn retain<F>(&mut self, keep: F)
    where
        F: FnMut(&String, &mut Value) -> bool,
    {
        self.members.retain(keep);
    }

    pub fn first_key_value(&self) -> Option<(&String, &Value)> {
        self.members.first_key_value()
    }

    pub fn last_key_value(&self) -> Option<(&String, &Value)> {
        self.members.last_key_value()
    }
}

impl Debug for Map<String, Value> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        Debug::fmt(&self.members, formatter)
    }
}

impl Index<&str> for Map<String, Value> {
    type Output = Value;

    fn index(&self, key: &str) -> &Value {
        self.members.get(key).expect("no entry found for key")
    }
}

impl FromIterator<(String, Value)> for Map<String, Value> {
    fn from_iter<I: IntoIterator<Item = (String, Value)>>(iter: I) -> Self {
        Map {
            members: iter.into_iter().collect(),
        }
    }
}

impl Extend<(String, Value)> for Map<String, Value> {
    fn extend<I: IntoIterator<Item = (String, Value)>>(&mut self, iter: I) {
        self.members.extend(iter);
    }
}

impl IntoIterator for Map<String, Value> {
    type Item = (String, Value);
    type IntoIter = btree_map::IntoIter<String, Value>;

    fn into_iter(self) -> Self::IntoIter {
        self.members.into_iter()
    }
}

impl<'a> IntoIterator for &'a Map<String, Value> {
    type Item = (&'a String, &'a Value);
    type IntoIter = btree_map::Iter<'a, String, Value>;

    fn into_iter(self) -> Self::IntoIter {
        self.members.iter()
    }
}

impl<'a> IntoIterator for &'a mut Map<String, Value> {
    type Item = (&'a String, &'a mut Value);
    type IntoIter = btree_map::IterMut<'a, String, Value>;

    fn into_iter(self) -> Self::IntoIter {
        self.members.iter_mut()
    }
}
