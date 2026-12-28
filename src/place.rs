//! Where states go: columns by distance from the start state, then an order
//! within each column that keeps arrows short and uncrossed.

use crate::diagram::Node;
use crate::geom::{pt, Point};
use crate::machine::Wire;
use crate::route::is_searched;
use crate::style::RADIUS;
use crate::text::Text;

/// Clear space between neighbouring columns and rows.
const GAP_X: f32 = 92.0;
const GAP_Y: f32 = 86.0;
const PITCH: f32 = RADIUS * 2.0 + GAP_Y;

pub fn place(nodes: &mut [Node], wires: &[Wire], labels: &[Text], start: Option<u32>) {
    if nodes.is_empty() {
        return;
    }
    let ways = Ways::new(nodes.len(), wires);
    let ranks = rank(&ways, start.unwrap_or(0));
    let columns = ranks.iter().max().map_or(0, |&r| r as usize + 1);
    let mut order: Vec<Vec<u32>> = vec![Vec::new(); columns];
    // Breadth-first numbering keeps siblings together.
    for (state, &rank) in ranks.iter().enumerate() {
        order[rank as usize].push(state as u32);
    }

    // Column centres, wide enough for the labels that cross each gap.
    let mut gaps = vec![GAP_X; columns];
    for (wire, label) in wires.iter().zip(labels) {
        let width = label.width + 48.0;
        // Most labels fit, which spares a look at both states.
        if width > GAP_X {
            let (a, b) = (ranks[wire.from as usize], ranks[wire.to as usize]);
            if a.abs_diff(b) == 1 {
                let gap = &mut gaps[a.min(b) as usize];
                *gap = gap.max(width);
            }
        }
    }
    let mut x = 0.0;
    for (column, states) in order.iter().enumerate() {
        let half = states.iter().map(|&s| nodes[s as usize].half).fold(RADIUS, f32::max);
        x += half;
        for (i, &state) in states.iter().enumerate() {
            nodes[state as usize].at = pt(x, slot(states.len(), i));
        }
        x += half + gaps[column];
    }

    if is_searched(nodes.len(), wires.len()) {
        untangle(nodes, wires, &mut order);
    } else {
        average(nodes, &ways, &mut order);
    }
}

/// Where the arrows of each state lead, loops aside.
struct Ways {
    /// Where the targets of each state begin, and the end of the last ones.
    first: Vec<u32>,
    targets: Vec<u32>,
}

impl Ways {
    /// Takes wires that are sorted by the state they leave.
    fn new(count: usize, wires: &[Wire]) -> Ways {
        let mut first = vec![0; count + 1];
        let mut targets = Vec::with_capacity(wires.len());
        for wire in wires.iter().filter(|wire| wire.from != wire.to) {
            targets.push(wire.to);
            first[wire.from as usize + 1] = targets.len() as u32;
        }
        for i in 0..count {
            first[i + 1] = first[i + 1].max(first[i]);
        }
        Ways { first, targets }
    }

    fn count(&self) -> usize {
        self.first.len() - 1
    }

    fn from(&self, state: usize) -> &[u32] {
        &self.targets[self.first[state] as usize..self.first[state + 1] as usize]
    }
}

/// Distance of each state from the start, following arrows. States that the
/// start cannot reach sit one column before whatever they lead to.
fn rank(ways: &Ways, start: u32) -> Vec<u32> {
    const NONE: u32 = u32::MAX;
    let count = ways.count();
    let mut ranks = vec![NONE; count];
    let mut queue = vec![0; count + 1];
    let mut search = |ranks: &mut [u32], root: u32, rank: u32| {
        ranks[root as usize] = rank;
        queue[0] = root;
        let (mut head, mut tail) = (0, 1);
        while head < tail {
            let state = queue[head] as usize;
            head += 1;
            let next = ranks[state] + 1;
            for &to in ways.from(state) {
                // Which states are new is hard to guess, so every state joins
                // the queue and the known ones are overwritten.
                let rank = &mut ranks[to as usize];
                queue[tail] = to;
                tail += usize::from(*rank == NONE);
                *rank = if *rank == NONE { next } else { *rank };
            }
        }
    };
    search(&mut ranks, start, 0);
    for state in 0..count {
        if ranks[state] == NONE {
            let near = ways.from(state).iter().map(|&to| ranks[to as usize]);
            let near = near.filter(|&rank| rank != NONE).min();
            search(&mut ranks, state as u32, near.map_or(0, |rank| rank.saturating_sub(1)));
        }
    }
    ranks
}

/// Orders the states of each column so that arrows stay short and
/// uncrossed: first by the average height of their neighbours, then by
/// swapping one state with the next for as long as that helps.
fn untangle(nodes: &mut [Node], wires: &[Wire], order: &mut [Vec<u32>]) {
    if order.iter().all(|column| column.len() < 2) {
        return;
    }
    let links = Links::new(nodes, wires, order);
    let mut keyed = Vec::with_capacity(nodes.len());
    for _ in 0..4 {
        for column in order.iter_mut().filter(|column| column.len() > 1) {
            keyed.clear();
            keyed.extend(column.iter().map(|&state| (links.pull(nodes, state), state)));
            keyed.sort_by(|a, b| a.0.total_cmp(&b.0));
            for (i, &(_, state)) in keyed.iter().enumerate() {
                nodes[state as usize].at.y = slot(keyed.len(), i);
                column[i] = state;
            }
        }
    }
    // The round in which each state or one of its neighbours last moved. If
    // that is long ago, there is nothing new to try.
    let mut moved = vec![0; nodes.len()];
    for round in 1..=5u32 {
        for c in 0..order.len() {
            for i in 1..order[c].len() {
                let (a, b) = (order[c][i - 1], order[c][i]);
                if moved[a as usize].max(moved[b as usize]) + 1 < round {
                    continue;
                }
                if links.gain(nodes, order, a, b) > 1e-3 {
                    order[c].swap(i - 1, i);
                    let y = nodes[a as usize].at.y;
                    nodes[a as usize].at.y = nodes[b as usize].at.y;
                    nodes[b as usize].at.y = y;
                    for state in [a, b] {
                        moved[state as usize] = round;
                        links.of(state).iter().for_each(|&end| moved[end as usize] = round);
                    }
                }
            }
        }
    }
}

/// The height of a state in a column, when `i` of `count` come before it.
fn slot(count: usize, i: usize) -> f32 {
    (i as f32 - (count as f32 - 1.0) / 2.0) * PITCH
}

/// Which states are joined by an arrow.
struct Links {
    /// The states at the other end of the arrows that touch a state, for one
    /// state after the other, and where each begins.
    ends: Vec<u32>,
    first: Vec<u32>,
    /// The column of each state.
    column: Vec<u32>,
}

impl Links {
    fn new(nodes: &[Node], wires: &[Wire], order: &[Vec<u32>]) -> Links {
        let mut column = vec![0; nodes.len()];
        for (c, states) in (0..).zip(order) {
            states.iter().for_each(|&state| column[state as usize] = c);
        }
        // Counted two places ahead, `first` is right once `ends` is full.
        let mut first = vec![0u32; nodes.len() + 2];
        let wires = || wires.iter().filter(|wire| wire.from != wire.to);
        for wire in wires() {
            first[wire.from as usize + 2] += 1;
            first[wire.to as usize + 2] += 1;
        }
        for i in 2..first.len() {
            first[i] += first[i - 1];
        }
        let mut ends = vec![0; first[nodes.len() + 1] as usize];
        for wire in wires() {
            for (state, end) in [(wire.from, wire.to), (wire.to, wire.from)] {
                let slot = &mut first[state as usize + 1];
                ends[*slot as usize] = end;
                *slot += 1;
            }
        }
        Links { ends, first, column }
    }

    fn of(&self, state: u32) -> &[u32] {
        let state = state as usize;
        &self.ends[self.first[state] as usize..self.first[state + 1] as usize]
    }

    /// The average height of the neighbours of a state in other columns.
    fn pull(&self, nodes: &[Node], state: u32) -> f32 {
        let at = nodes[state as usize].at;
        let (mut sum, mut count) = (0.0, 0.0);
        for &end in self.of(state) {
            let end = nodes[end as usize].at;
            if end.x != at.x {
                sum += end.y;
                count += 1.0;
            }
        }
        if count > 0.0 {
            sum / count
        } else {
            at.y
        }
    }

    /// How much less busy the drawing would be, were state `a` to trade
    /// places with `b`, the next one below it. Straight arrows should be
    /// short, not run over other states and not cross each other.
    fn gain(&self, nodes: &[Node], order: &[Vec<u32>], a: u32, b: u32) -> f32 {
        let (p, q) = (nodes[a as usize].at, nodes[b as usize].at);
        let mut gain = 0.0;
        for (state, other, here, there) in [(a, b, p, q), (b, a, q, p)] {
            for &end in self.of(state).iter().filter(|&&end| end != other) {
                gain += self.strain(nodes, order, state, here, end);
                gain -= self.strain(nodes, order, state, there, end);
            }
        }
        let gap = q.y - p.y;
        for &end in self.of(a) {
            let one = nodes[end as usize].at - p;
            let slope = one.y / one.x.abs();
            for &end in self.of(b) {
                let two = nodes[end as usize].at - q;
                if one.x * two.x <= 0.0 {
                    continue;
                }
                // How much closer the two arrows are where the shorter one
                // ends. They cross if that is more than the gap.
                let near = one.x.abs().min(two.x.abs());
                let far = one.x.abs().max(two.x.abs());
                let closer = near * (slope - two.y / two.x.abs());
                // A long arrow may still find a way around a short one.
                let price = 5.0 + near / far;
                gain += if closer > gap + 1.0 { price } else { 0.0 };
                gain -= if closer < gap * near / far - 1.0 { price } else { 0.0 };
            }
        }
        gain
    }

    /// The length of an arrow between two states in rows, were the first one
    /// at `p`, and a penalty for every state in its way.
    fn strain(&self, nodes: &[Node], order: &[Vec<u32>], a: u32, p: Point, b: u32) -> f32 {
        const REACH: f32 = RADIUS + 8.0;
        let way = nodes[b as usize].at - p;
        let square = way.dot(way);
        let length = square.sqrt() / PITCH;
        let (a, b) = (self.column[a as usize] as usize, self.column[b as usize] as usize);
        if a == b {
            return length + 5.0 * (length - 1.0);
        }
        let mut cost = length;
        let slope = way.y / way.x;
        for column in &order[a.min(b) + 1..a.max(b)] {
            let y = p.y + (nodes[column[0] as usize].at.x - p.x) * slope;
            let row = y / PITCH + column.len() as f32 / 2.0;
            if row > 0.0 && row < column.len() as f32 {
                let gap = (y - slot(column.len(), row as usize)) * way.x;
                if gap * gap < REACH * REACH * square {
                    cost += 5.0;
                }
            }
        }
        cost
    }
}

/// Pulls each state towards the average height of its neighbours.
fn average(nodes: &mut [Node], ways: &Ways, order: &mut [Vec<u32>]) {
    let count = nodes.len();
    let rounds = (12_000 / (count + ways.targets.len())).clamp(2, 8);
    let mut neighbours = vec![0.0f32; count];
    for state in 0..count {
        neighbours[state] += ways.from(state).len() as f32;
        ways.from(state).iter().for_each(|&to| neighbours[to as usize] += 1.0);
    }
    let mut heights: Vec<f32> = nodes.iter().map(|node| node.at.y).collect();
    let mut keys = Vec::new();
    let mut wanted = Vec::new();
    let mut blocks = Vec::new();
    for _ in 0..rounds {
        let mut sums = vec![0.0; count];
        for state in 0..count {
            let mut sum = 0.0;
            for &to in ways.from(state) {
                sum += heights[to as usize];
                sums[to as usize] += heights[state];
            }
            sums[state] += sum;
        }
        for column in order.iter_mut() {
            // Numbers sort faster than pairs: the height, then the state.
            keys.clear();
            keys.extend(column.iter().map(|&state| {
                let s = state as usize;
                let want = if neighbours[s] > 0.0 { sums[s] / neighbours[s] } else { heights[s] };
                i64::from(sortable(want.to_bits() as i32)) << 32 | i64::from(state)
            }));
            keys.sort_unstable();
            wanted.clear();
            wanted
                .extend(keys.iter().map(|key| f32::from_bits(sortable((key >> 32) as i32) as u32)));
            spread(&mut wanted, &mut blocks);
            for ((slot, key), &y) in column.iter_mut().zip(&keys).zip(&wanted) {
                *slot = *key as u32;
                heights[*slot as usize] = y;
            }
        }
    }
    for (node, y) in nodes.iter_mut().zip(heights) {
        node.at.y = y;
    }
}

/// Turns the bits of a float into an integer of the same order, and back.
fn sortable(bits: i32) -> i32 {
    bits ^ ((bits >> 31) as u32 >> 1) as i32
}

/// Replaces the wanted heights with the closest ones that keep states a row
/// apart. `blocks` is scratch space.
fn spread(wanted: &mut [f32], blocks: &mut Vec<(f32, f32)>) {
    // Pool adjacent violators: merge neighbours that would overlap into
    // blocks, each centred on the average of what its members wanted.
    blocks.clear();
    for (i, want) in wanted.iter().enumerate() {
        let mut block = (want - i as f32 * PITCH, 1.0);
        while let Some(&(sum, size)) = blocks.last() {
            if sum * block.1 <= block.0 * size {
                break;
            }
            block = (block.0 + sum, block.1 + size);
            blocks.pop();
        }
        blocks.push(block);
    }
    let mut i = 0;
    for &(sum, size) in blocks.iter() {
        for height in &mut wanted[i..i + size as usize] {
            *height = sum / size + i as f32 * PITCH;
            i += 1;
        }
    }
}
