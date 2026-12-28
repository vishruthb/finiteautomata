//! The automaton itself: states, symbols and arrows.

use std::borrow::Cow;
use std::hash::BuildHasher;

use rustc_hash::{FxBuildHasher, FxHashMap, FxHashSet};

/// The symbol id of an arrow that is taken without reading input.
pub const EPSILON: u32 = u32::MAX;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Arrow {
    pub from: u32,
    pub symbol: u32,
    pub to: u32,
}

/// From this many symbols on, a wire counts as long.
const LONG: usize = 32;

/// Every arrow between one pair of states, drawn as a single line.
#[derive(Clone, Debug, PartialEq)]
pub struct Wire {
    pub from: u32,
    pub to: u32,
    pub symbols: Symbols,
}

/// A short list of symbol ids. Most wires carry a few symbols, so those are
/// stored in place.
#[derive(Clone, Debug, PartialEq)]
pub enum Symbols {
    Few(u8, [u32; 4]),
    Many(Vec<u32>),
}

impl Symbols {
    fn push(&mut self, symbol: u32) {
        match self {
            Symbols::Few(count, list) if (*count as usize) < list.len() => {
                list[*count as usize] = symbol;
                *count += 1;
            }
            Symbols::Few(_, list) => {
                let mut many = list.to_vec();
                many.push(symbol);
                *self = Symbols::Many(many);
            }
            Symbols::Many(list) => list.push(symbol),
        }
    }
}

impl std::ops::Deref for Symbols {
    type Target = [u32];
    fn deref(&self) -> &[u32] {
        match self {
            Symbols::Few(count, list) => &list[..*count as usize],
            Symbols::Many(list) => list,
        }
    }
}

/// Strings numbered in order of first appearance.
#[derive(Clone, Debug, Default)]
pub struct Names {
    /// All strings, one after the other, and where each of them ends.
    text: String,
    ends: Vec<usize>,
    /// The number of each string by its hash value. If another string has the
    /// same value, the next free one counts.
    index: FxHashMap<u64, u32>,
}

impl Names {
    pub fn intern(&mut self, name: &str) -> u32 {
        self.find(name).unwrap_or_else(|hash| {
            let id = self.ends.len() as u32;
            self.text.push_str(name);
            self.ends.push(self.text.len());
            self.index.insert(hash, id);
            id
        })
    }

    pub fn get(&self, name: &str) -> Option<u32> {
        self.find(name).ok()
    }

    /// The number of a string, or the hash value that it would get.
    fn find(&self, name: &str) -> Result<u32, u64> {
        let mut hash = FxBuildHasher.hash_one(name);
        while let Some(&id) = self.index.get(&hash) {
            if &self[id] == name {
                return Ok(id);
            }
            hash = hash.wrapping_add(1);
        }
        Err(hash)
    }

    pub fn len(&self) -> usize {
        self.ends.len()
    }

    pub fn is_empty(&self) -> bool {
        self.ends.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = &str> {
        (0..self.ends.len() as u32).map(|id| &self[id])
    }
}

impl std::ops::Index<u32> for Names {
    type Output = str;
    fn index(&self, id: u32) -> &str {
        let id = id as usize;
        let start = if id == 0 { 0 } else { self.ends[id - 1] };
        &self.text[start..self.ends[id]]
    }
}

#[derive(Clone, Debug, Default)]
pub struct Machine {
    pub states: Names,
    pub symbols: Names,
    pub arrows: Vec<Arrow>,
    pub start: Option<u32>,
    pub accepting: Vec<bool>,
}

impl Machine {
    pub fn state(&mut self, name: &str) -> u32 {
        let id = self.states.intern(name);
        if id as usize == self.accepting.len() {
            self.accepting.push(false);
        }
        id
    }

    pub fn set_start(&mut self, name: &str) {
        self.start = Some(self.state(name));
    }

    pub fn set_accepting(&mut self, name: &str) {
        let id = self.state(name);
        self.accepting[id as usize] = true;
    }

    /// The number of a symbol. An empty symbol or `ε` reads no input.
    pub fn symbol(&mut self, name: &str) -> u32 {
        match name {
            "" | "ε" => EPSILON,
            _ => self.symbols.intern(name),
        }
    }

    pub fn arrow(&mut self, from: &str, symbol: &str, to: &str) {
        let from = self.state(from);
        let to = self.state(to);
        let symbol = self.symbol(symbol);
        self.arrows.push(Arrow { from, symbol, to });
    }

    /// Groups arrows by the pair of states they join. Wires come sorted by
    /// the state they leave.
    pub fn wires(&self) -> Vec<Wire> {
        let sorted = self.sorted();
        let mut wires: Vec<Wire> = Vec::with_capacity(sorted.len());
        // How many wires there were after the latest one into each state. It
        // leaves the same state as the arrow at hand if that is more than
        // there were before the first wire of that state.
        let mut latest = vec![0; self.states.len()];
        let mut before = 0;
        // Long wires look for repeated symbols in a set, short ones by eye.
        let mut seen = FxHashSet::default();
        for &Arrow { from, symbol, to } in sorted.iter() {
            if wires.last().is_some_and(|wire| wire.from != from) {
                before = wires.len();
            }
            let known = latest[to as usize];
            if known <= before {
                wires.push(Wire { from, to, symbols: Symbols::Few(1, [symbol, 0, 0, 0]) });
                latest[to as usize] = wires.len();
                continue;
            }
            let symbols = &mut wires[known - 1].symbols;
            if symbols.len() < LONG {
                if !symbols.contains(&symbol) {
                    symbols.push(symbol);
                }
            } else {
                if symbols.len() == LONG {
                    seen.extend(symbols.iter().map(|&s| (from, to, s)));
                }
                if seen.insert((from, to, symbol)) {
                    symbols.push(symbol);
                }
            }
        }
        wires
    }

    /// The arrows by the state they leave, otherwise in order of appearance.
    fn sorted(&self) -> Cow<'_, [Arrow]> {
        // Machines tend to be written down state by state.
        if self.arrows.is_sorted_by_key(|arrow| arrow.from) {
            return Cow::Borrowed(&self.arrows);
        }
        let count = self.states.len();
        let mut next = vec![0u32; count + 1];
        self.arrows.iter().for_each(|a| next[a.from as usize + 1] += 1);
        (0..count).for_each(|i| next[i + 1] += next[i]);
        let mut sorted = vec![Arrow { from: 0, symbol: 0, to: 0 }; self.arrows.len()];
        for &arrow in &self.arrows {
            let slot = &mut next[arrow.from as usize];
            sorted[*slot as usize] = arrow;
            *slot += 1;
        }
        Cow::Owned(sorted)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_with_the_same_hash_stay_apart() {
        let mut names = Names::default();
        assert_eq!(names.intern("a"), 0);
        // Two such strings are hard to find, so the index gets a wrong entry.
        names.index.insert(FxBuildHasher.hash_one("b"), 0);
        assert_eq!(names.get("b"), None);
        assert_eq!((names.intern("b"), names.intern(""), names.intern("b")), (1, 2, 1));
        assert_eq!((names.get("a"), names.get("b"), names.get("c")), (Some(0), Some(1), None));
        assert_eq!(names.iter().collect::<Vec<_>>(), ["a", "b", ""]);
    }
}
