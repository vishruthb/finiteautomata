//! Runs a machine on one input and remembers every step.

use crate::machine::{Machine, Wire, EPSILON};

/// One step of a run: every current state moves at once.
#[derive(Clone, Debug, PartialEq)]
pub struct Move {
    /// Index of the input symbol this step reads; `None` for an ε-step.
    pub reads: Option<u32>,
    /// Indices of the wires that are taken, in ascending order.
    pub taken: Vec<u32>,
    /// The current states afterwards, in ascending order. For an ε-step
    /// that includes the states from before.
    pub states: Vec<u32>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Trace {
    /// The state set before anything happens: the start state, or nothing.
    pub start: Vec<u32>,
    pub moves: Vec<Move>,
    /// Number of symbols that were read. Less than the length of the input
    /// when no current state could read the next one.
    pub read: u32,
    pub accepted: bool,
}

impl Trace {
    /// The current states once the run is over.
    pub fn end(&self) -> &[u32] {
        self.moves.last().map_or(&self.start, |last| &last.states)
    }

    /// Runs `machine` on `input`, where `None` is a symbol that the machine
    /// does not know. `wires` must come from [`Machine::wires`].
    pub fn new(machine: &Machine, wires: &[Wire], input: &[Option<u32>]) -> Trace {
        let Some(start) = machine.start else { return Trace::default() };
        // Wires come sorted by the state they leave.
        debug_assert!(wires.is_sorted_by_key(|wire| wire.from));
        let count = machine.states.len();
        let mut first = vec![0u32; count + 1];
        wires.iter().for_each(|w| first[w.from as usize + 1] += 1);
        (0..count).for_each(|i| first[i + 1] += first[i]);
        let leaving = |s: u32| first[s as usize]..first[s as usize + 1];

        let mut trace = Trace { start: vec![start], ..Trace::default() };
        let mut states = vec![start];
        let mut member = vec![false; count];
        // Follows ε-wires one layer at a time until nothing new turns up.
        let settle = |states: &mut Vec<u32>, member: &mut Vec<bool>, moves: &mut Vec<Move>| {
            states.iter().for_each(|&s| member[s as usize] = true);
            let mut layer = states.clone();
            loop {
                let mut taken = Vec::new();
                let mut fresh = Vec::new();
                for &state in &layer {
                    for w in leaving(state) {
                        let wire = &wires[w as usize];
                        if wire.symbols.contains(&EPSILON) && !member[wire.to as usize] {
                            taken.push(w);
                            fresh.push(wire.to);
                        }
                    }
                }
                if fresh.is_empty() {
                    break;
                }
                fresh.sort_unstable();
                fresh.dedup();
                taken.sort_unstable();
                fresh.iter().for_each(|&s| member[s as usize] = true);
                states.extend(&fresh);
                states.sort_unstable();
                moves.push(Move { reads: None, taken, states: states.clone() });
                layer = fresh;
            }
            states.iter().for_each(|&s| member[s as usize] = false);
        };

        settle(&mut states, &mut member, &mut trace.moves);
        for (i, symbol) in input.iter().enumerate() {
            let mut taken = Vec::new();
            let mut next = Vec::new();
            if let Some(symbol) = symbol {
                for &state in &states {
                    for w in leaving(state) {
                        let wire = &wires[w as usize];
                        if wire.symbols.contains(symbol) {
                            taken.push(w);
                            next.push(wire.to);
                        }
                    }
                }
            }
            if next.is_empty() {
                return trace;
            }
            next.sort_unstable();
            next.dedup();
            taken.sort_unstable();
            states = next;
            trace.moves.push(Move { reads: Some(i as u32), taken, states: states.clone() });
            trace.read += 1;
            settle(&mut states, &mut member, &mut trace.moves);
        }
        trace.accepted = states.iter().any(|&s| machine.accepting[s as usize]);
        trace
    }
}
