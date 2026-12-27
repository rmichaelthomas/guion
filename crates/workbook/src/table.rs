//! The one hash table and the one way of putting numbered things in order that this module uses:
//! each type given to a `HashMap`, a `BTreeMap` or a sort adds kilobytes to the browser VM.

use std::collections::HashMap;

use guion_sort::ColdSort as _;

use super::Cell;

/// Texts, each with the place it was first added at.
#[derive(Default)]
pub(crate) struct Names(HashMap<String, u32>);

impl Names {
    pub fn find(&self, name: &str) -> Option<usize> {
        self.0.get(name).map(|&at| at as usize)
    }

    /// The name's place, and whether this added it.
    pub fn add(&mut self, name: &str) -> (usize, bool) {
        if let Some(at) = self.find(name) {
            return (at, false);
        }
        let at = self.0.len();
        self.0.insert(name.to_owned(), at as u32);
        (at, true)
    }
}

/// Values by name.
pub(crate) struct Table<T> {
    names: Names,
    values: Vec<T>,
}

impl<T> Default for Table<T> {
    fn default() -> Table<T> {
        Table {
            names: Names::default(),
            values: Vec::new(),
        }
    }
}

impl<T> Table<T> {
    pub fn get(&self, name: &str) -> Option<&T> {
        self.names.find(name).map(|at| &self.values[at])
    }

    pub fn insert(&mut self, name: &str, value: T) {
        let (at, added) = self.names.add(name);
        if added {
            self.values.push(value);
        } else {
            self.values[at] = value;
        }
    }

    /// The values, in the order their names were first given.
    pub fn values(&self) -> &[T] {
        &self.values
    }

    /// The place of the name's value, made from that place if the name is new.
    pub fn place(&mut self, name: &str, make: impl FnOnce(usize) -> T) -> usize {
        let (at, added) = self.names.add(name);
        if added {
            self.values.push(make(at));
        }
        at
    }

    pub fn at_mut(&mut self, at: usize) -> &mut T {
        &mut self.values[at]
    }

    pub fn len(&self) -> usize {
        self.values.len()
    }
}

/// The pairs in the order of their numbers, the last given of each number.
pub(crate) fn by_number(mut pairs: Vec<(u32, f64)>) -> Vec<(u32, f64)> {
    pairs.cold_sort_by_key(|pair| pair.0);
    let mut kept = 0;
    for at in 0..pairs.len() {
        if at + 1 == pairs.len() || pairs[at + 1].0 != pairs[at].0 {
            pairs[kept] = pairs[at];
            kept += 1;
        }
    }
    pairs.truncate(kept);
    pairs
}

/// The value of `number` in pairs that `by_number` ordered.
pub(crate) fn numbered(pairs: &[(u32, f64)], number: u32) -> Option<f64> {
    let at = pairs.partition_point(|pair| pair.0 < number);
    pairs.get(at).filter(|pair| pair.0 == number).map(|p| p.1)
}

/// Which rows a sheet writes, in order, each with where its cells are in `cells` (which are in row
/// order): the rows of `cells` and the `others`.
pub(crate) fn rows_to_write(cells: &[&Cell], mut others: Vec<u32>) -> Vec<(u32, usize, usize)> {
    others.cold_sort_unstable();
    others.dedup();
    let mut out = Vec::with_capacity(others.len());
    let mut others = others.into_iter().peekable();
    let mut start = 0;
    while start < cells.len() {
        let row = cells[start].row;
        while let Some(&other) = others.peek() {
            if other > row {
                break;
            }
            others.next();
            if other < row {
                out.push((other, 0, 0));
            }
        }
        let mut end = start + 1;
        while end < cells.len() && cells[end].row == row {
            end += 1;
        }
        out.push((row, start, end));
        start = end;
    }
    out.extend(others.map(|row| (row, 0, 0)));
    out
}
