//! An operand stack and a set of local slots that share what they have in common.
//!
//! The verifier and native type inference keep one state for every instruction. Copies of `Vec`s
//! made that cost the square of a function's length; here a copy takes constant space, and a
//! change to one copy makes new nodes only along the path to what changed.

use std::fmt;
use std::rc::Rc;

/// A stack whose copies share everything below the point where they part.
pub struct SharedStack<T> {
    top: Option<Rc<StackNode<T>>>,
    len: usize,
}

struct StackNode<T> {
    value: T,
    below: Option<Rc<StackNode<T>>>,
}

impl<T: Clone> SharedStack<T> {
    pub fn new() -> Self {
        Self { top: None, len: 0 }
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn push(&mut self, value: T) {
        let below = self.top.take();
        self.top = Some(Rc::new(StackNode { value, below }));
        self.len += 1;
    }

    pub fn pop(&mut self) -> Option<T> {
        let node = self.top.take()?;
        self.len -= 1;
        match Rc::try_unwrap(node) {
            Ok(node) => {
                self.top = node.below;
                Some(node.value)
            }
            Err(shared) => {
                self.top.clone_from(&shared.below);
                Some(shared.value.clone())
            }
        }
    }

    /// Drops values from the top until at most `len` are left.
    pub fn truncate(&mut self, len: usize) {
        while self.len > len {
            self.pop();
        }
    }

    /// Replaces each value by `join(mine, theirs)`, pairing the two from the top, where that
    /// answers a new value, and says whether any changed. `join` must answer `None` for two
    /// equal values: what the two stacks share is not visited. Both have the same length.
    pub fn join(&mut self, other: &Self, join: &impl Fn(&T, &T) -> Option<T>) -> bool {
        let mut visited = Vec::new();
        let (mut mine, mut theirs) = (self.top.clone(), other.top.clone());
        while let (Some(a), Some(b)) = (&mine, &theirs) {
            if Rc::ptr_eq(a, b) {
                break;
            }
            visited.push((a.value.clone(), join(&a.value, &b.value)));
            (mine, theirs) = (a.below.clone(), b.below.clone());
        }
        let Some(lowest) = visited.iter().rposition(|(_, new)| new.is_some()) else {
            return false;
        };
        visited.truncate(lowest + 1);
        for _ in 0..visited.len() {
            self.pop();
        }
        for (old, new) in visited.into_iter().rev() {
            self.push(new.unwrap_or(old));
        }
        true
    }

    /// The values from the top down.
    pub fn from_top(&self) -> impl Iterator<Item = &T> {
        std::iter::successors(self.top.as_deref(), |node| node.below.as_deref())
            .map(|node| &node.value)
    }

    pub fn last(&self) -> Option<&T> {
        self.top.as_ref().map(|node| &node.value)
    }

    /// The value at `index` counted from the bottom. Its cost is its distance from the top.
    pub fn get(&self, index: usize) -> Option<&T> {
        let depth = self.len.checked_sub(index)?.checked_sub(1)?;
        self.from_top().nth(depth)
    }

    /// The values from `start` to the top, bottom first: empty when `start` is the length, and
    /// `None` beyond it.
    pub fn suffix(&self, start: usize) -> Option<Vec<T>> {
        let count = self.len.checked_sub(start)?;
        let mut values: Vec<T> = self.from_top().take(count).cloned().collect();
        values.reverse();
        Some(values)
    }

    /// Every value, bottom first.
    pub fn to_vec(&self) -> Vec<T> {
        self.suffix(0).unwrap_or_default()
    }

    /// Whether the topmost values are `expected`, given bottom first.
    pub fn ends_with(&self, expected: &[T]) -> bool
    where
        T: PartialEq,
    {
        expected.len() <= self.len
            && self
                .from_top()
                .zip(expected.iter().rev())
                .all(|(a, b)| a == b)
    }
}

impl<T: Clone> Default for SharedStack<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> Clone for SharedStack<T> {
    fn clone(&self) -> Self {
        Self {
            top: self.top.clone(),
            len: self.len,
        }
    }
}

impl<T: PartialEq> PartialEq for SharedStack<T> {
    fn eq(&self, other: &Self) -> bool {
        if self.len != other.len {
            return false;
        }
        let (mut left, mut right) = (&self.top, &other.top);
        while let (Some(a), Some(b)) = (left, right) {
            if Rc::ptr_eq(a, b) {
                return true;
            }
            if a.value != b.value {
                return false;
            }
            (left, right) = (&a.below, &b.below);
        }
        true
    }
}

impl<T: Clone + fmt::Debug> fmt::Debug for SharedStack<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.to_vec().fmt(f)
    }
}

impl<T> Drop for SharedStack<T> {
    // One node at a time: dropping a long chain from its head would recurse once per value.
    fn drop(&mut self) {
        let mut next = self.top.take();
        while let Some(node) = next {
            next = Rc::into_inner(node).and_then(|mut node| node.below.take());
        }
    }
}

/// Children of a node of `SharedSlots`, as a power of two.
const BITS: u32 = 3;
const WIDTH: usize = 1 << BITS;

/// A fixed number of slots, kept as a tree so that copies share the parts they do not change.
#[derive(Clone)]
pub struct SharedSlots<T> {
    root: Rc<SlotNode<T>>,
    len: usize,
    /// Levels of branches above the leaves.
    height: u32,
}

#[derive(Clone)]
enum SlotNode<T> {
    Leaf(Vec<T>),
    Branch(Vec<Rc<SlotNode<T>>>),
}

impl<T: Clone + PartialEq> SharedSlots<T> {
    pub fn new(len: usize, fill: T) -> Self {
        let mut height = 0;
        while len > (WIDTH << (BITS * height)) {
            height += 1;
        }
        Self {
            root: Self::filled(len, height, &fill),
            len,
            height,
        }
    }

    fn filled(len: usize, height: u32, fill: &T) -> Rc<SlotNode<T>> {
        if height == 0 {
            return Rc::new(SlotNode::Leaf(vec![fill.clone(); len]));
        }
        let span = 1_usize << (BITS * height);
        let full = (len >= span).then(|| Self::filled(span, height - 1, fill));
        let mut children = Vec::with_capacity(len.div_ceil(span));
        let mut left = len;
        while left > 0 {
            match &full {
                Some(full) if left >= span => children.push(Rc::clone(full)),
                _ => children.push(Self::filled(left, height - 1, fill)),
            }
            left = left.saturating_sub(span);
        }
        Rc::new(SlotNode::Branch(children))
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn get(&self, index: usize) -> Option<&T> {
        if index >= self.len {
            return None;
        }
        let mut node = &*self.root;
        let mut shift = BITS * self.height;
        loop {
            match node {
                SlotNode::Leaf(values) => return values.get(index & (WIDTH - 1)),
                SlotNode::Branch(children) => {
                    node = children.get((index >> shift) & (WIDTH - 1))?;
                    shift -= BITS;
                }
            }
        }
    }

    /// Puts `value` in slot `index`; nothing is copied when the slot already holds it.
    /// `None` when there is no such slot.
    pub fn set(&mut self, index: usize, value: T) -> Option<()> {
        if *self.get(index)? == value {
            return Some(());
        }
        let mut node = Rc::make_mut(&mut self.root);
        let mut shift = BITS * self.height;
        loop {
            match node {
                SlotNode::Leaf(values) => {
                    *values.get_mut(index & (WIDTH - 1))? = value;
                    return Some(());
                }
                SlotNode::Branch(children) => {
                    node = Rc::make_mut(children.get_mut((index >> shift) & (WIDTH - 1))?);
                    shift -= BITS;
                }
            }
        }
    }

    /// Replaces each slot by `join(mine, theirs)` where that answers a new value, and says
    /// whether any slot changed. `join` must answer `None` for two equal values: parts the two
    /// sets share are not visited. Both sets have the same number of slots.
    pub fn join(&mut self, other: &Self, join: &impl Fn(&T, &T) -> Option<T>) -> bool {
        debug_assert_eq!(self.len, other.len);
        Self::join_nodes(&mut self.root, &other.root, join)
    }

    fn join_nodes(
        mine: &mut Rc<SlotNode<T>>,
        theirs: &Rc<SlotNode<T>>,
        join: &impl Fn(&T, &T) -> Option<T>,
    ) -> bool {
        if Rc::ptr_eq(mine, theirs) {
            return false;
        }
        let mut changed = false;
        match (&**mine, &**theirs) {
            (SlotNode::Leaf(a), SlotNode::Leaf(b)) => {
                let updates: Vec<(usize, T)> = a
                    .iter()
                    .zip(b)
                    .enumerate()
                    .filter_map(|(at, (a, b))| join(a, b).map(|value| (at, value)))
                    .collect();
                if !updates.is_empty() {
                    if let SlotNode::Leaf(values) = Rc::make_mut(mine) {
                        for (at, value) in updates {
                            values[at] = value;
                        }
                        changed = true;
                    }
                }
            }
            (SlotNode::Branch(a), SlotNode::Branch(b)) => {
                for (at, their_child) in b.iter().enumerate().take(a.len()) {
                    let SlotNode::Branch(children) = &**mine else {
                        break;
                    };
                    let mut child = Rc::clone(&children[at]);
                    if Self::join_nodes(&mut child, their_child, join) {
                        if let SlotNode::Branch(children) = Rc::make_mut(mine) {
                            children[at] = child;
                            changed = true;
                        }
                    }
                }
            }
            _ => {}
        }
        changed
    }

    /// Every slot in order.
    pub fn to_vec(&self) -> Vec<T> {
        fn walk<T: Clone>(node: &SlotNode<T>, out: &mut Vec<T>) {
            match node {
                SlotNode::Leaf(values) => out.extend_from_slice(values),
                SlotNode::Branch(children) => {
                    for child in children {
                        walk(child, out);
                    }
                }
            }
        }
        let mut out = Vec::with_capacity(self.len);
        walk(&self.root, &mut out);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stack_behaves_as_a_vector_and_its_copies_are_their_own() {
        let mut stack = SharedStack::new();
        let mut model = Vec::new();
        for value in 0..20 {
            stack.push(value);
            model.push(value);
        }
        let copy = stack.clone();
        stack.truncate(5);
        stack.push(99);
        assert_eq!(stack.to_vec(), [0, 1, 2, 3, 4, 99]);
        assert_eq!(copy.to_vec(), model);
        assert_eq!(copy.get(0), Some(&0));
        assert_eq!(copy.get(19), Some(&19));
        assert_eq!(copy.get(20), None);
        assert_eq!(copy.suffix(18), Some(vec![18, 19]));
        assert_eq!(copy.suffix(20), Some(vec![]));
        assert_eq!(copy.suffix(21), None);
        assert!(copy.ends_with(&[18, 19]));
        assert!(!copy.ends_with(&[19, 18]));
        assert_eq!(format!("{stack:?}"), "[0, 1, 2, 3, 4, 99]");
        let mut same = copy.clone();
        let top = same.pop().unwrap();
        same.push(top);
        assert!(same == copy);
        same.pop();
        same.push(-1);
        assert!(same != copy);
        let largest = |a: &i32, b: &i32| (b > a).then_some(*b);
        let mut joined = copy.clone();
        assert!(!joined.join(&copy, &largest));
        assert!(!joined.join(&same, &largest));
        assert!(same.join(&copy, &largest));
        assert!(same == copy);
        // A chain this long is dropped without recursing.
        let mut long = SharedStack::new();
        for value in 0..1_000_000 {
            long.push(value);
        }
        drop(long);
    }

    #[test]
    fn slots_behave_as_a_vector_at_every_size() {
        for len in [0, 1, 7, 8, 9, 63, 64, 65, 513, 5000] {
            let mut slots = SharedSlots::new(len, 0);
            let empty = slots.clone();
            let mut model = vec![0; len];
            for at in (0..len).step_by(3) {
                assert_eq!(slots.set(at, at + 1), Some(()));
                model[at] = at + 1;
            }
            assert_eq!(slots.to_vec(), model, "{len}");
            assert_eq!(empty.to_vec(), vec![0; len], "{len}");
            assert!(
                (0..len).all(|at| slots.get(at) == Some(&model[at])),
                "{len}"
            );
            assert_eq!(slots.get(len), None);
            assert_eq!(slots.set(len, 1), None);
            let meet = |a: &usize, b: &usize| (a != b && *a != 0).then_some(0);
            let mut met = slots.clone();
            assert!(!met.join(&slots, &meet));
            assert_eq!(met.join(&empty, &meet), len > 0);
            assert_eq!(met.to_vec(), vec![0; len], "{len}");
            assert_eq!(slots.to_vec(), model, "{len}");
        }
    }
}
