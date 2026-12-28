//! Answers one question as fast as possible: does a machine accept an input?
//!
//! Most machines turn into a [`Table`], which costs one load per symbol. The
//! table of a nondeterministic machine can grow without a sensible limit, so
//! its construction stops at a budget, and the machine then runs on sets of
//! states instead: [`Masks`] for up to 64 states, a [`Net`] for more.

use std::hash::{BuildHasher, Hash};
use std::mem::swap;
use std::sync::Mutex;
use std::thread;

use rustc_hash::{FxBuildHasher, FxHashMap};

use crate::machine::{Arrow, Machine, Names, EPSILON};

/// The column of an input symbol that the machine does not know. No arrow has
/// this column, so it ends every run.
const UNKNOWN: u32 = 0;

/// The column of whatever reads no input: ε-arrows in a [`Net`], and the end
/// of the input in a [`Table`].
const QUIET: u32 = 1;

/// The column of a symbol. `EPSILON` wraps around to [`QUIET`].
fn column(symbol: u32) -> u32 {
    symbol.wrapping_add(2)
}

/// A machine that is ready to run.
pub struct Matcher {
    alphabet: Alphabet,
    engine: Engine,
}

enum Engine {
    Table(Table),
    Masks(Masks),
    Net(Net),
}

impl Matcher {
    pub fn new(machine: &Machine) -> Matcher {
        let width = machine.symbols.len() + 2;
        let engine = Table::direct(machine, width).map(Engine::Table).unwrap_or_else(|| {
            // The budgets are a compromise between the time that a table takes
            // to build and the time that it saves later on.
            if Masks::fit(machine, width) {
                let mut masks = Masks::new(machine, width);
                let table = Table::subsets(&mut masks, width, 1 << 16);
                return table.map_or(Engine::Masks(masks), Engine::Table);
            }
            let net = Net::new(machine);
            let size = machine.states.len() + machine.arrows.len();
            let table = Table::subsets(&mut net.walk(), width, (1 << 17) + 8 * size);
            table.map_or(Engine::Net(net), Engine::Table)
        });
        Matcher { alphabet: Alphabet::new(&machine.symbols), engine }
    }

    /// Whether the machine accepts `input`. Each character is one symbol,
    /// unless the machine has a symbol that is longer than one character: then
    /// whitespace separates the symbols. See [`words`].
    pub fn accepts(&self, input: &str) -> bool {
        match &self.alphabet {
            Alphabet::Chars { ascii, others } if others.is_empty() || input.is_ascii() => {
                self.run(input.bytes().map(|byte| ascii[byte as usize]))
            }
            Alphabet::Chars { .. } => self.run(input.chars().map(|c| self.alphabet.char(c))),
            Alphabet::Words { phrases, .. } => self.accepts_symbols(words(input, phrases)),
        }
    }

    /// Whether the machine accepts an input that is already split up.
    pub fn accepts_symbols<'a>(&self, input: impl IntoIterator<Item = &'a str>) -> bool {
        self.run(input.into_iter().map(|symbol| self.alphabet.column(symbol)))
    }

    /// Whether the machine accepts each input. Large batches are shared
    /// between threads.
    pub fn accepts_all(&self, inputs: &[&str]) -> Vec<bool> {
        // Rough costs in nanoseconds, the least work that pays for starting
        // one more thread, and the number of parts that threads pick from.
        const INPUT: usize = 8;
        const THREAD: usize = 100_000;
        const PARTS: usize = 128;
        let step = match self.engine {
            Engine::Table(_) => 1,
            Engine::Masks(_) => 4,
            Engine::Net(_) => 512,
        };
        let weigh = |inputs: &[&str]| -> usize {
            inputs.iter().map(|input| INPUT + step * input.len()).sum()
        };
        let share = inputs.len().div_ceil(PARTS).max(1);
        let weights: Vec<usize> = inputs.chunks(share).map(weigh).collect();
        let cost: usize = weights.iter().sum();
        let mut threads = inputs.len().min(cost / THREAD);
        if threads > 1 {
            threads = threads.min(thread::available_parallelism().map_or(1, |n| n.get()));
        }
        if threads <= 1 {
            return inputs.iter().map(|input| self.accepts(input)).collect();
        }

        let mut results = vec![false; inputs.len()];
        let parts = inputs.chunks(share).zip(results.chunks_mut(share));
        let mut parts: Vec<_> = weights.into_iter().zip(parts).collect();
        // Long inputs may stand next to each other, so heavy parts are halved.
        let mut jobs = Vec::with_capacity(PARTS);
        while let Some((weight, (inputs, results))) = parts.pop() {
            if inputs.len() == 1 || weight <= cost / PARTS * 2 {
                jobs.push((inputs, results));
                continue;
            }
            let (inputs, more) = inputs.split_at(inputs.len() / 2);
            let (results, others) = results.split_at_mut(inputs.len());
            parts.push((weigh(inputs), (inputs, results)));
            parts.push((weigh(more), (more, others)));
        }
        let jobs = Mutex::new(jobs);
        let work = || loop {
            let job = jobs.lock().unwrap().pop();
            let Some((inputs, results)) = job else { break };
            for (input, result) in inputs.iter().zip(results) {
                *result = self.accepts(input);
            }
        };
        thread::scope(|scope| {
            (1..threads).for_each(|_| drop(scope.spawn(work)));
            work();
        });
        drop(jobs);
        results
    }

    /// Splits `input` into symbols, with `None` for each one that the machine
    /// does not know.
    pub fn read<'a>(&self, input: &'a str) -> Vec<(&'a str, Option<u32>)> {
        let known = |symbol| (symbol, self.alphabet.column(symbol).checked_sub(2));
        match &self.alphabet {
            Alphabet::Chars { .. } => {
                input.char_indices().map(|(i, c)| known(&input[i..i + c.len_utf8()])).collect()
            }
            Alphabet::Words { phrases, .. } => words(input, phrases).map(known).collect(),
        }
    }

    fn run(&self, columns: impl Iterator<Item = u32>) -> bool {
        match &self.engine {
            Engine::Table(table) => table.run(columns),
            Engine::Masks(masks) => masks.run(columns),
            Engine::Net(net) => net.walk().run(columns),
        }
    }
}

/// Finds the column of an input symbol.
enum Alphabet {
    /// Every symbol is one character.
    Chars { ascii: Box<[u32; 256]>, others: FxHashMap<char, u32> },
    Words {
        names: Names,
        /// The symbols with a space inside, the longest first.
        phrases: Vec<String>,
    },
}

/// Splits text at its spaces. A phrase stays whole.
fn words<'a: 'p, 'p>(text: &'a str, phrases: &'p [String]) -> impl Iterator<Item = &'a str> + 'p {
    let mut rest = text.trim_start();
    std::iter::from_fn(move || {
        let ends = |end: usize| rest[end..].chars().next().is_none_or(char::is_whitespace);
        let phrase = phrases.iter().find(|p| rest.starts_with(p.as_str()) && ends(p.len()));
        let end = phrase
            .map(String::len)
            .or_else(|| rest.find(char::is_whitespace))
            .unwrap_or(rest.len());
        let word = &rest[..end];
        rest = rest[end..].trim_start();
        (!word.is_empty()).then_some(word)
    })
}

impl Alphabet {
    fn new(symbols: &Names) -> Alphabet {
        let mut ascii = Box::new([UNKNOWN; 256]);
        let mut others = FxHashMap::default();
        for (id, symbol) in symbols.iter().enumerate() {
            let column = column(id as u32);
            let mut chars = symbol.chars();
            match (chars.next(), chars.next()) {
                (Some(c), None) if c.is_ascii() => ascii[c as usize] = column,
                (Some(c), None) => drop(others.insert(c, column)),
                (None, _) => {}
                _ => return Alphabet::words(symbols),
            }
        }
        Alphabet::Chars { ascii, others }
    }

    fn words(symbols: &Names) -> Alphabet {
        let is_phrase = |s: &&str| s.trim() == *s && s.contains(char::is_whitespace);
        let mut phrases: Vec<String> =
            symbols.iter().filter(is_phrase).map(str::to_owned).collect();
        phrases.sort_by_key(|phrase| std::cmp::Reverse(phrase.len()));
        Alphabet::Words { names: symbols.clone(), phrases }
    }

    fn column(&self, symbol: &str) -> u32 {
        if let Alphabet::Words { names, .. } = self {
            return names.get(symbol).map_or(UNKNOWN, column);
        }
        let mut chars = symbol.chars();
        match (chars.next(), chars.next()) {
            (Some(c), None) => self.char(c),
            _ => UNKNOWN,
        }
    }

    fn char(&self, c: char) -> u32 {
        match self {
            Alphabet::Chars { ascii, .. } if c.is_ascii() => ascii[c as usize],
            Alphabet::Chars { others, .. } => others.get(&c).copied().unwrap_or(UNKNOWN),
            Alphabet::Words { .. } => UNKNOWN,
        }
    }
}

/// A deterministic machine as one flat table. A state is the index of its
/// row, and row 0 is the dead state: all of its cells lead back to it.
struct Table {
    cells: Vec<u32>,
    start: u32,
}

impl Table {
    /// The table of a machine that is deterministic already.
    fn direct(machine: &Machine, width: usize) -> Option<Table> {
        let size = (machine.states.len() + 1).checked_mul(width)?;
        let limit = (1 << 20) + 64 * machine.arrows.len();
        if size > limit.min(u32::MAX as usize) {
            return None;
        }
        let row = |state: u32| (state as usize + 1) * width;
        let mut cells = vec![0; size];
        for arrow in &machine.arrows {
            let column = column(arrow.symbol);
            let cell = &mut cells[row(arrow.from) + column as usize];
            let to = row(arrow.to) as u32;
            if column == QUIET || (*cell != 0 && *cell != to) {
                return None;
            }
            *cell = to;
        }
        for (state, &accepting) in machine.accepting.iter().enumerate() {
            cells[row(state as u32) + QUIET as usize] = accepting as u32;
        }
        Some(Table { cells, start: machine.start.map_or(0, |start| row(start) as u32) })
    }

    /// The table whose rows are the sets of states that a run can reach, or
    /// nothing if that takes more than `budget` units of time and memory.
    fn subsets<S: Sets>(sets: &mut S, width: usize, mut budget: usize) -> Option<Table> {
        let mut rows = Rows::new();
        let mut set = Vec::new();
        // The empty set comes first, which makes row 0 the dead state.
        rows.find(&set);
        sets.start(&mut set);
        let start = (rows.find(&set) * width) as u32;

        let mut cells = Vec::with_capacity(16 * width);
        let mut columns = Vec::new();
        let mut done = 0;
        while done < rows.ends.len() {
            budget = budget.checked_sub(16 + width)?;
            let row = cells.len();
            cells.resize(row + width, 0);
            cells[row + QUIET as usize] = sets.accepts(rows.get(done)) as u32;
            budget = budget.checked_sub(sets.columns(rows.get(done), &mut columns))?;
            for &column in &columns {
                budget = budget.checked_sub(sets.step(rows.get(done), column, &mut set))?;
                cells[row + column as usize] = (rows.find(&set) * width) as u32;
            }
            done += 1;
        }
        Some(Table { cells, start })
    }

    fn run(&self, columns: impl Iterator<Item = u32>) -> bool {
        let mut state = self.start;
        for column in columns {
            state = self.cells[(state + column) as usize];
            if state == 0 {
                return false;
            }
        }
        self.cells[(state + QUIET) as usize] != 0
    }
}

/// Sets that are numbered in order of first appearance.
struct Rows<T> {
    /// The members of every set, one set after the other.
    members: Vec<T>,
    /// Where each set ends in `members`.
    ends: Vec<usize>,
    /// The number of the set with a given hash. Of two sets with the same
    /// hash, the second one is filed under the next free hash.
    index: FxHashMap<u64, usize>,
}

impl<T: Copy + Eq + Hash> Rows<T> {
    fn new() -> Rows<T> {
        // Room for a small machine, which spares it most of the allocations.
        let index = FxHashMap::with_capacity_and_hasher(16, FxBuildHasher);
        Rows { members: Vec::with_capacity(16), ends: Vec::with_capacity(16), index }
    }

    fn get(&self, row: usize) -> &[T] {
        let start = row.checked_sub(1).map_or(0, |before| self.ends[before]);
        &self.members[start..self.ends[row]]
    }

    /// The number of a set, which is a new one if the set is new.
    fn find(&mut self, set: &[T]) -> usize {
        let mut hash = FxBuildHasher.hash_one(set);
        while let Some(&row) = self.index.get(&hash) {
            if self.get(row) == set {
                return row;
            }
            hash = hash.wrapping_add(1);
        }
        self.index.insert(hash, self.ends.len());
        self.members.extend_from_slice(set);
        self.ends.push(self.members.len());
        self.ends.len() - 1
    }
}

/// Moves whole sets of states through a machine. Equal sets are equal lists,
/// and the empty set is the empty list. `step` and `columns` return the work
/// they did, as a rough count of the states and arrows that they looked at.
trait Sets {
    type Member: Copy + Eq + Hash;

    /// Fills `to` with the states that a run begins in.
    fn start(&mut self, to: &mut Vec<Self::Member>);
    /// Fills `to` with the states that `from` leads to.
    fn step(&mut self, from: &[Self::Member], column: u32, to: &mut Vec<Self::Member>) -> usize;
    /// Fills `found` with every column that may lead somewhere from `from`.
    fn columns(&self, from: &[Self::Member], found: &mut Vec<u32>) -> usize;
    fn accepts(&self, set: &[Self::Member]) -> bool;
}

/// A machine of up to 64 states, with a set of states in the bits of a `u64`.
struct Masks {
    /// The states that each subset of eight neighbors leads to. A column has
    /// one entry for each group of eight.
    steps: Vec<[u64; 256]>,
    groups: usize,
    start: u64,
    accepting: u64,
}

impl Masks {
    /// Whether the machine is small enough for this.
    fn fit(machine: &Machine, width: usize) -> bool {
        machine.states.len() <= 64 && machine.states.len().div_ceil(8) * width <= 1024
    }

    fn new(machine: &Machine, width: usize) -> Masks {
        // Each state itself, and the states that ε-arrows lead to from it.
        let mut reach: [u64; 64] = std::array::from_fn(|state| 1 << state);
        let quiet = |arrow: &&Arrow| arrow.symbol == EPSILON;
        for arrow in machine.arrows.iter().filter(quiet) {
            reach[arrow.from as usize] |= 1 << arrow.to;
        }
        if machine.arrows.iter().any(|arrow| quiet(&arrow)) {
            for middle in 0..64 {
                let beyond = reach[middle];
                reach.iter_mut().filter(|r| **r >> middle & 1 == 1).for_each(|r| *r |= beyond);
            }
        }

        let groups = machine.states.len().div_ceil(8).max(1);
        let mut steps = vec![[0; 256]; width * groups];
        for arrow in machine.arrows.iter().filter(|arrow| !quiet(arrow)) {
            let group = column(arrow.symbol) as usize * groups + arrow.from as usize / 8;
            steps[group][1 << (arrow.from % 8)] |= reach[arrow.to as usize];
        }
        // Every subset is a smaller one plus its lowest member.
        for group in &mut steps {
            for subset in 1..256usize {
                group[subset] =
                    group[subset & (subset - 1)] | group[subset & subset.wrapping_neg()];
            }
        }
        let accepting = machine.accepting.iter().rev().fold(0, |mask, &yes| mask << 1 | yes as u64);
        let start = machine.start.map_or(0, |start| reach[start as usize]);
        Masks { steps, groups, start, accepting }
    }

    fn next(&self, mut set: u64, column: u32) -> u64 {
        let groups = &self.steps[column as usize * self.groups..][..self.groups];
        let mut next = 0;
        for group in groups {
            next |= group[set as usize & 255];
            set >>= 8;
        }
        next
    }

    fn run(&self, columns: impl Iterator<Item = u32>) -> bool {
        let mut set = self.start;
        for column in columns {
            set = self.next(set, column);
            if set == 0 {
                return false;
            }
        }
        set & self.accepting != 0
    }
}

/// A set is one mask here, or no mask when it is empty.
impl Sets for Masks {
    type Member = u64;

    fn start(&mut self, to: &mut Vec<u64>) {
        to.clear();
        to.extend(Some(self.start).filter(|&set| set != 0));
    }

    fn step(&mut self, from: &[u64], column: u32, to: &mut Vec<u64>) -> usize {
        to.clear();
        to.extend(from.iter().map(|&set| self.next(set, column)).filter(|&set| set != 0));
        1
    }

    fn columns(&self, _: &[u64], found: &mut Vec<u32>) -> usize {
        found.clear();
        found.extend(QUIET + 1..(self.steps.len() / self.groups) as u32);
        found.len()
    }

    fn accepts(&self, set: &[u64]) -> bool {
        set.iter().any(|set| set & self.accepting != 0)
    }
}

/// The arrows of any machine, grouped by the state they leave.
struct Net {
    /// Where the arrows of each state begin, and where the last ones end.
    first: Vec<u32>,
    /// The column and the target of each arrow, in order of column.
    arrows: Vec<(u32, u32)>,
    /// Whether an ε-arrow leaves each state.
    quiet: Vec<bool>,
    accepting: Vec<bool>,
    start: Option<u32>,
}

impl Net {
    fn new(machine: &Machine) -> Net {
        let count = machine.states.len();
        // Counting sort: `first[s + 1]` moves from the first arrow of `s` to
        // the first arrow of the next state as the arrows go in.
        let mut first = vec![0; count + 2];
        machine.arrows.iter().for_each(|arrow| first[arrow.from as usize + 2] += 1);
        (2..count + 2).for_each(|i| first[i] += first[i - 1]);
        let mut arrows = vec![(0, 0); machine.arrows.len()];
        for arrow in &machine.arrows {
            let slot = &mut first[arrow.from as usize + 1];
            arrows[*slot as usize] = (column(arrow.symbol), arrow.to);
            *slot += 1;
        }
        first.pop();
        let mut quiet = vec![false; count];
        for (state, ends) in first.windows(2).enumerate() {
            let arrows = &mut arrows[ends[0] as usize..ends[1] as usize];
            arrows.sort_unstable();
            quiet[state] = arrows.first().is_some_and(|arrow| arrow.0 == QUIET);
        }
        Net { first, arrows, quiet, accepting: machine.accepting.clone(), start: machine.start }
    }

    fn arrows(&self, state: u32) -> &[(u32, u32)] {
        let state = state as usize;
        &self.arrows[self.first[state] as usize..self.first[state + 1] as usize]
    }

    /// The states that one state leads to in one step.
    fn targets(&self, state: u32, column: u32) -> impl Iterator<Item = u32> + '_ {
        let arrows = self.arrows(state);
        let from = arrows.partition_point(|arrow| arrow.0 < column);
        arrows[from..].iter().take_while(move |arrow| arrow.0 == column).map(|arrow| arrow.1)
    }

    fn walk(&self) -> Walk<'_> {
        Walk { net: self, seen: vec![0; self.accepting.len().div_ceil(64)] }
    }
}

/// A run over a [`Net`], with a set of states as an ascending list.
struct Walk<'a> {
    net: &'a Net,
    /// One bit per state: the members of the list that is being built. All
    /// zero between steps.
    seen: Vec<u64>,
}

impl Walk<'_> {
    fn add(&mut self, state: u32, set: &mut Vec<u32>) {
        let (word, bit) = (&mut self.seen[state as usize / 64], 1 << (state % 64));
        if *word & bit == 0 {
            *word |= bit;
            set.push(state);
        }
    }

    fn run(mut self, columns: impl Iterator<Item = u32>) -> bool {
        let (mut set, mut next) = (Vec::new(), Vec::new());
        self.start(&mut set);
        for column in columns {
            self.step(&set, column, &mut next);
            swap(&mut set, &mut next);
            if set.is_empty() {
                return false;
            }
        }
        self.accepts(&set)
    }

    /// Adds every state that ε-arrows lead to, then sorts the set. Returns
    /// the number of states and ε-arrows.
    fn finish(&mut self, set: &mut Vec<u32>) -> usize {
        let (mut done, mut arrows) = (0, 0);
        while let Some(&state) = set.get(done) {
            if self.net.quiet[state as usize] {
                for target in self.net.targets(state, QUIET) {
                    self.add(target, set);
                    arrows += 1;
                }
            }
            done += 1;
        }
        if done * 8 < self.seen.len() {
            set.sort_unstable();
            set.iter().for_each(|&state| self.seen[state as usize / 64] = 0);
            return done + arrows;
        }
        // Reading the bits back in order beats sorting a longer list.
        set.clear();
        for (i, word) in self.seen.iter_mut().enumerate() {
            while *word != 0 {
                set.push(i as u32 * 64 + word.trailing_zeros());
                *word &= *word - 1;
            }
        }
        done + arrows
    }
}

impl Sets for Walk<'_> {
    type Member = u32;

    fn start(&mut self, to: &mut Vec<u32>) {
        to.clear();
        self.net.start.into_iter().for_each(|start| self.add(start, to));
        self.finish(to);
    }

    fn step(&mut self, from: &[u32], column: u32, to: &mut Vec<u32>) -> usize {
        to.clear();
        for &state in from {
            self.net.targets(state, column).for_each(|target| self.add(target, to));
        }
        from.len() + self.finish(to)
    }

    /// The work includes every arrow that the steps from `from` will follow.
    fn columns(&self, from: &[u32], found: &mut Vec<u32>) -> usize {
        let columns = from.iter().flat_map(|&state| self.net.arrows(state)).map(|arrow| arrow.0);
        found.clear();
        found.extend(columns.filter(|&column| column != QUIET));
        let arrows = found.len();
        found.sort_unstable();
        found.dedup();
        arrows
    }

    fn accepts(&self, set: &[u32]) -> bool {
        set.iter().any(|&state| self.net.accepting[state as usize])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::trace::Trace;

    /// Builds a machine from `start`, the accepting states, and arrows such
    /// as `a 0 b`, with a symbol of `ε` for an ε-arrow.
    fn machine(start: &str, accepting: &str, arrows: &[&str]) -> Machine {
        let mut m = Machine::default();
        m.set_start(start);
        accepting.split(' ').filter(|name| !name.is_empty()).for_each(|name| m.set_accepting(name));
        for arrow in arrows {
            let words: Vec<&str> = arrow.split(' ').collect();
            m.arrow(words[0], words[1], words[2]);
        }
        m
    }

    /// Runs one machine on every engine that can take it.
    fn engines(m: &Machine) -> Vec<Matcher> {
        let width = m.symbols.len() + 2;
        let net = Net::new(m);
        let mut engines = vec![
            Matcher::new(m).engine,
            Engine::Table(Table::subsets(&mut net.walk(), width, usize::MAX).unwrap()),
        ];
        engines.extend(Table::direct(m, width).map(Engine::Table));
        if m.states.len() <= 64 {
            let mut masks = Masks::new(m, width);
            let table = Table::subsets(&mut masks, width, usize::MAX).unwrap();
            engines.extend([Engine::Table(table), Engine::Masks(masks)]);
        }
        engines.push(Engine::Net(net));
        let matcher = |engine| Matcher { alphabet: Alphabet::new(&m.symbols), engine };
        engines.into_iter().map(matcher).collect()
    }

    fn check(m: &Machine, yes: &[&str], no: &[&str]) {
        for matcher in engines(m) {
            yes.iter().for_each(|input| assert!(matcher.accepts(input), "{input:?}"));
            no.iter().for_each(|input| assert!(!matcher.accepts(input), "{input:?}"));
        }
    }

    /// A tiny xorshift.
    struct Random(u64);

    impl Random {
        fn below(&mut self, limit: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 24) as usize % limit
        }
    }

    /// Accepts inputs whose `n`-th symbol from the end is a one.
    fn from_the_end(n: usize) -> Machine {
        let mut m = machine("0", &n.to_string(), &["0 0 0", "0 1 0", "0 1 1"]);
        for i in 1..n {
            m.arrow(&i.to_string(), "0", &(i + 1).to_string());
            m.arrow(&i.to_string(), "1", &(i + 1).to_string());
        }
        m
    }

    #[test]
    fn deterministic() {
        let m = machine("even", "even", &["even 0 even", "even 1 odd", "odd 0 odd", "odd 1 even"]);
        check(&m, &["", "0", "11", "0110", "10001"], &["1", "01", "111", "2", "112", "1 1"]);
        assert!(matches!(Matcher::new(&m).engine, Engine::Table(_)));
    }

    #[test]
    fn missing_arrows_end_the_run() {
        check(&machine("a", "b", &["a 0 b"]), &["0"], &["", "00", "1", "01"]);
        check(&machine("a", "a", &[]), &[""], &["0", " "]);
    }

    #[test]
    fn no_start_rejects_everything() {
        let mut m = Machine::default();
        check(&m, &[], &["", "0"]);
        m.arrow("a", "0", "a");
        m.set_accepting("a");
        check(&m, &[], &["", "0"]);
    }

    #[test]
    fn epsilon_cycles() {
        let m = machine("a", "c", &["a ε b", "b ε a", "b ε b", "b 0 c", "c ε a"]);
        check(&m, &["0", "00", "000"], &["", "1", "01"]);
        check(&machine("a", "c", &["a ε b", "b ε c"]), &[""], &["ε", "0"]);
    }

    #[test]
    fn nondeterministic() {
        check(&from_the_end(3), &["100", "0111", "110"], &["", "10", "000", "1011"]);
    }

    #[test]
    fn long_symbols_are_split_at_whitespace() {
        let m = machine("locked", "open", &["locked coin open", "open coin open", "open x locked"]);
        check(&m, &["coin", " coin\tcoin\n", "coin x coin"], &["", "coin x", "coincoin", "co"]);
        let matcher = Matcher::new(&m);
        assert!(matcher.accepts_symbols(["coin", "x", "coin"]));
        assert_eq!(
            matcher.read(" coin  slug x"),
            [("coin", Some(0)), ("slug", None), ("x", Some(1))]
        );
    }

    #[test]
    fn symbols_with_a_space_stay_whole() {
        let mut m = Machine::default();
        m.set_start("a");
        m.set_accepting("a");
        for symbol in ["insert", "insert coin", "insert coin now", "x"] {
            m.arrow("a", symbol, "a");
        }
        let matcher = Matcher::new(&m);
        let split = |text| matcher.read(text).into_iter().map(|(s, _)| s).collect::<Vec<_>>();
        assert_eq!(split(" insert coin  x insert"), ["insert coin", "x", "insert"]);
        assert_eq!(split("insert coin now"), ["insert coin now"]);
        assert_eq!(split("insert coins x"), ["insert", "coins", "x"]);
        assert!(matcher.accepts("insert coin insert x"));
        assert!(!matcher.accepts("insert coins"));
    }

    #[test]
    fn symbols_beyond_ascii() {
        let m = machine("a", "b", &["a α b", "b β b", "b 0 b", "b 🦀 a"]);
        check(&m, &["α", "αβ0", "α🦀α"], &["", "0", "β", "αγ", "αα", "α🦀"]);
        let matcher = Matcher::new(&m);
        let known = [("α", Some(0)), ("0", Some(2)), ("é", None), ("🦀", Some(3)), ("x", None)];
        assert_eq!(matcher.read("α0é🦀x"), known);
        // A machine that knows ASCII only still has to refuse the rest.
        check(&machine("a", "a", &["a a a"]), &["aa"], &["aé", "é", "\u{80}"]);
    }

    #[test]
    fn symbols_that_are_already_split() {
        let matcher = Matcher::new(&machine("a", "a", &["a 0 a", "a , a"]));
        assert!(matcher.accepts_symbols(["0", ",", "0"]));
        assert!(!matcher.accepts_symbols(["00"]));
        assert!(!matcher.accepts_symbols([""]));
    }

    #[test]
    fn a_blowup_falls_back_to_sets() {
        for (n, masks) in [(40, true), (63, true), (64, false), (90, false)] {
            let matcher = Matcher::new(&from_the_end(n));
            assert_eq!(matches!(matcher.engine, Engine::Masks(_)), masks);
            assert_eq!(matches!(matcher.engine, Engine::Net(_)), !masks);
            let mut random = Random(n as u64);
            for _ in 0..200 {
                let length = random.below(2 * n);
                let input: String = (0..length).map(|_| ['0', '1'][random.below(2)]).collect();
                let one = length >= n && input.as_bytes()[length - n] == b'1';
                assert_eq!(matcher.accepts(&input), one, "{n} {input}");
            }
        }
    }

    #[test]
    fn the_budget_covers_every_arrow() {
        // Both machines have one set to find, but many arrows to follow.
        for symbol in ["", "0"] {
            let mut m = machine("0", "0", &["0 0 0"]);
            for i in 0..100 * 100 {
                m.arrow(&(i / 100).to_string(), symbol, &(i % 100).to_string());
            }
            let net = Net::new(&m);
            assert!(Table::subsets(&mut net.walk(), 3, 10_000).is_none());
            assert!(Table::subsets(&mut net.walk(), 3, 50_000).is_some());
        }
    }

    #[test]
    fn many_symbols_do_not_need_a_large_table() {
        let mut m = Machine::default();
        m.set_start("0");
        for i in 0..3000 {
            m.arrow(&i.to_string(), &format!("s{i}"), &(i + 1).to_string());
        }
        m.set_accepting("3000");
        let matcher = Matcher::new(&m);
        assert!(matches!(matcher.engine, Engine::Net(_)));
        let input: Vec<String> = (0..3000).map(|i| format!("s{i}")).collect();
        assert!(matcher.accepts(&input.join(" ")));
        assert!(!matcher.accepts(&input[1..].join(" ")));
    }

    #[test]
    fn batches_agree_with_single_inputs() {
        fn shared<T: Send + Sync>(_: &T) {}
        let mut random = Random(7);
        for m in [from_the_end(3), from_the_end(40)] {
            let matcher = Matcher::new(&m);
            shared(&matcher);
            for count in [0, 1, 10, 30_000] {
                let input =
                    |_| (0..random.below(60)).map(|_| ['0', '1'][random.below(2)]).collect();
                let inputs: Vec<String> = (0..count).map(input).collect();
                let inputs: Vec<&str> = inputs.iter().map(String::as_str).collect();
                let single: Vec<bool> = inputs.iter().map(|input| matcher.accepts(input)).collect();
                assert_eq!(matcher.accepts_all(&inputs), single);
            }
        }
    }

    #[test]
    fn long_inputs_may_stand_together_in_a_batch() {
        let matcher = Matcher::new(&from_the_end(3));
        let long = ["01".repeat(20_000), "10".repeat(20_000), "1100".repeat(10_000)];
        let mut inputs = vec!["100"; 5000];
        inputs.extend(long.iter().cycle().take(50).map(String::as_str));
        let single: Vec<bool> = inputs.iter().map(|input| matcher.accepts(input)).collect();
        assert_eq!(matcher.accepts_all(&inputs), single);
    }

    #[test]
    fn random_machines_agree_with_the_trace() {
        let mut random = Random(2024);
        let alphabets: [&[&str]; 3] = [&["a", "b", "c"], &["a", "é", "🦀"], &["a", "bc", "é"]];
        let mut accepted = 0;
        for round in 0..3000 {
            let alphabet = alphabets[round % 3];
            // Every tenth machine is too large for masks.
            let states = 1 + random.below(if round % 10 == 0 { 90 } else { 9 });
            let mut m = Machine::default();
            for _ in 0..random.below(3 * states + 2) {
                let (from, to) = (random.below(states), random.below(states));
                let symbol = if random.below(4) == 0 { "" } else { alphabet[random.below(3)] };
                m.arrow(&from.to_string(), symbol, &to.to_string());
            }
            if random.below(20) > 0 {
                m.set_start(&random.below(states).to_string());
            }
            for _ in 0..1 + random.below(states) {
                m.set_accepting(&random.below(states).to_string());
            }

            let wires = m.wires();
            let engines = engines(&m);
            for _ in 0..12 {
                let symbols: Vec<&str> = (0..random.below(9))
                    .map(|_| if random.below(40) == 0 { "x" } else { alphabet[random.below(3)] })
                    .collect();
                let input = symbols.join(if round % 3 == 2 { " " } else { "" });
                let ids: Vec<Option<u32>> = symbols.iter().map(|s| m.symbols.get(s)).collect();
                let expected = Trace::new(&m, &wires, &ids).accepted;
                accepted += expected as u32;
                for matcher in &engines {
                    assert_eq!(matcher.accepts_symbols(symbols.iter().copied()), expected);
                    // An alphabet without its long symbol reads characters.
                    if round % 3 < 2 || m.symbols.get("bc").is_some() {
                        assert_eq!(matcher.accepts(&input), expected, "{m:?} {input:?}");
                        let read: Vec<_> = matcher.read(&input).iter().map(|read| read.1).collect();
                        assert_eq!(read, ids);
                    }
                }
            }
        }
        assert!(accepted > 3000, "{accepted}");
    }
}
