//! A machine with every shape placed, ready to be painted.

use crate::geom::{pt, Curve, Point, Rect};
use crate::machine::{Machine, Wire, EPSILON};
use crate::style::{ENTRY, HEAD, MARGIN, RADIUS, STROKE};
use crate::text::{Text, Typesetter};
use crate::{place, route};

/// A state: a circle, or a capsule when its name is long.
#[derive(Clone, Copy, Debug, Default)]
pub struct Node {
    pub at: Point,
    /// Half of the full width; equal to [`RADIUS`] for a circle.
    pub half: f32,
}

impl Node {
    /// Where a ray from the centre leaves the outline. `towards` is a unit
    /// vector.
    pub fn edge(&self, towards: Point) -> Point {
        const REACH: f32 = RADIUS + STROKE / 2.0;
        let flat = self.half - RADIUS;
        let (x, y) = (towards.x.abs(), towards.y.abs());
        let reach = if flat <= 0.0 {
            REACH
        } else if y * flat >= x * REACH {
            REACH / y
        } else {
            flat * x + (REACH * REACH - flat * flat * y * y).max(0.0).sqrt()
        };
        self.at + towards * reach
    }

    pub fn bounds(&self) -> Rect {
        Rect::centered(self.at, self.half * 2.0 + STROKE, RADIUS * 2.0 + STROKE)
    }
}

/// An arrow between two states, or from a state to itself.
#[derive(Clone, Copy, Debug, Default)]
pub struct Line {
    /// The stroke, which stops inside the arrowhead.
    pub curve: Curve,
    pub tip: Point,
    /// Unit vector the arrowhead points along.
    pub heading: Point,
    pub text: Text,
    /// Centre of the label.
    pub label: Point,
}

impl Line {
    pub fn label_box(&self) -> Rect {
        Rect::centered(self.label, self.text.width, self.text.height)
    }

    /// A box around the stroke and the label.
    fn bounds(&self) -> Rect {
        // A curve reaches at most three quarters of the way to its control
        // points.
        let [a, b, c, d] = self.curve.0;
        let mut bounds = self.label_box();
        bounds.include((a + b * 3.0) * 0.25);
        bounds.include((c * 3.0 + d) * 0.25);
        bounds
    }
}

/// The three corners and the notch of an arrowhead.
pub fn arrowhead(tip: Point, heading: Point) -> [Point; 4] {
    let (length, half) = HEAD;
    let side = heading.normal() * half;
    let back = tip - heading * length;
    [tip, back + side, tip - heading * (length * 0.76), back - side]
}

/// Names that fit get a circle; longer ones stretch it into a capsule.
fn half_width(name: &Text) -> f32 {
    let half = name.width / 2.0;
    if half + 9.0 <= RADIUS {
        RADIUS
    } else {
        half + 15.0
    }
}

#[derive(Clone, Debug, Default)]
pub struct Diagram {
    pub width: f32,
    pub height: f32,
    pub nodes: Vec<Node>,
    pub names: Vec<Text>,
    /// One line for each wire of the machine, in the same order.
    pub lines: Vec<Line>,
    /// How many transitions the lines stand for.
    pub transitions: usize,
    /// Tail and tip of the arrow into the start state.
    pub entry: Option<(Point, Point)>,
    pub type_: Typesetter,
}

impl Diagram {
    pub fn new(machine: &Machine) -> Diagram {
        Diagram::with_wires(machine, &machine.wires())
    }

    /// Takes the wires of the machine from someone who already has them.
    pub fn with_wires(machine: &Machine, wires: &[Wire]) -> Diagram {
        let letters = machine.states.iter().map(str::len).sum();
        let mut type_ = Typesetter { glyphs: Vec::with_capacity(letters) };
        let names: Vec<Text> = machine.states.iter().map(|name| type_.name(name)).collect();
        // Many arrows read the same single symbol; set each of those once.
        let mut known: Vec<Option<Text>> = vec![None; machine.symbols.len()];
        let labels: Vec<Text> = wires
            .iter()
            .map(|wire| match wire.symbols[..] {
                [symbol] if symbol != EPSILON => *known[symbol as usize]
                    .get_or_insert_with(|| type_.symbols(&wire.symbols, &machine.symbols)),
                _ => type_.symbols(&wire.symbols, &machine.symbols),
            })
            .collect();
        let mut nodes: Vec<Node> = names
            .iter()
            .map(|name| Node { at: Point::default(), half: half_width(name) })
            .collect();

        place::place(&mut nodes, wires, &labels, machine.start);
        let mut lines = route::route(&nodes, wires, &labels, machine.start);
        let mut entry = machine.start.map(|s| {
            let tip = nodes[s as usize].edge(pt(-1.0, 0.0));
            (tip - pt(ENTRY, 0.0), tip)
        });

        let mut bounds = Rect::EMPTY;
        nodes.iter().for_each(|node| bounds.union(node.bounds()));
        lines.iter().for_each(|line| bounds.union(line.bounds()));
        if let Some((tail, _)) = entry {
            bounds.include(tail);
        }
        if nodes.is_empty() {
            bounds = Rect { min: pt(0.0, 0.0), max: pt(0.0, 0.0) };
        }
        let bounds = bounds.grow(MARGIN);
        let shift = pt(-bounds.min.x, -bounds.min.y);
        nodes.iter_mut().for_each(|node| node.at = node.at + shift);
        for line in &mut lines {
            line.curve.0 = line.curve.0.map(|p| p + shift);
            line.tip = line.tip + shift;
            line.label = line.label + shift;
        }
        entry = entry.map(|(a, b)| (a + shift, b + shift));
        Diagram {
            width: bounds.width().ceil(),
            height: bounds.height().ceil(),
            nodes,
            names,
            lines,
            transitions: wires.iter().map(|wire| wire.symbols.len()).sum(),
            entry,
            type_,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A random machine in which every state reads every symbol.
    fn random(states: u32, symbols: u32, mut seed: u32) -> Machine {
        let mut next = |below: u32| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed % below
        };
        let mut machine = Machine::default();
        machine.set_start("q0");
        for from in 0..states {
            for symbol in 0..symbols {
                let to = next(states);
                machine.arrow(&format!("q{from}"), &symbol.to_string(), &format!("q{to}"));
            }
        }
        machine
    }

    fn row(count: u32) -> Machine {
        let mut machine = Machine::default();
        machine.set_start("q0");
        for i in 1..count {
            machine.arrow(&format!("q{}", i - 1), "a", &format!("q{i}"));
            machine.arrow(&format!("q{i}"), "b", "q0");
        }
        machine
    }

    #[test]
    fn states_never_overlap() {
        for seed in 1..200 {
            let diagram = Diagram::new(&random(2 + seed % 40, 1 + seed % 3, seed * 7919));
            for (i, a) in diagram.nodes.iter().enumerate() {
                for b in &diagram.nodes[..i] {
                    assert!(!a.bounds().grow(8.0).overlaps(&b.bounds()), "seed {seed}");
                }
            }
        }
    }

    #[test]
    fn everything_is_inside_the_drawing() {
        for seed in 1..200 {
            let diagram = Diagram::new(&random(1 + seed % 30, 2, seed * 104_729));
            let page = Rect { min: pt(0.0, 0.0), max: pt(diagram.width, diagram.height) };
            for line in &diagram.lines {
                let label = line.label_box();
                assert!(page.contains(label.min) && page.contains(label.max), "seed {seed}");
                for step in 0..=20 {
                    assert!(page.contains(line.curve.at(step as f32 / 20.0)), "seed {seed}");
                }
            }
        }
    }

    #[test]
    fn arrows_go_around_states() {
        for count in 2..9 {
            let machine = row(count);
            let diagram = Diagram::new(&machine);
            for (line, Wire { from, to, .. }) in diagram.lines.iter().zip(machine.wires()) {
                for (i, node) in (0..).zip(&diagram.nodes) {
                    if i == from || i == to {
                        continue;
                    }
                    for step in 0..=40 {
                        let away = (line.curve.at(step as f32 / 40.0) - node.at).length();
                        assert!(away > RADIUS + 4.0, "{count} states: arrow {from}-{to}");
                    }
                    assert!(!line.label_box().overlaps(&node.bounds()), "{count} states");
                }
            }
        }
    }

    #[test]
    fn labels_keep_off_arrows() {
        let (mut labels, mut crossed) = (0, 0);
        for seed in 1..60 {
            let lines = Diagram::new(&random(5 + seed % 16, 2, seed * 7919)).lines;
            for line in &lines {
                let area = line.label_box();
                let on =
                    |line: &Line| (0..=40).any(|t| area.contains(line.curve.at(t as f32 / 40.0)));
                labels += 1;
                crossed += usize::from(lines.iter().any(on));
            }
        }
        assert!(crossed * 100 < labels, "{crossed} of {labels}");
    }

    #[test]
    fn opposite_arrows_part() {
        let mut machine = Machine::default();
        machine.set_start("a");
        machine.arrow("a", "0", "b");
        machine.arrow("b", "1", "a");
        let lines = Diagram::new(&machine).lines;
        assert!((lines[0].curve.at(0.5) - lines[1].curve.at(0.5)).length() > 15.0);
    }

    #[test]
    fn long_names_stretch_their_state() {
        let mut machine = Machine::default();
        machine.state("q0");
        machine.state("waiting for a coin");
        let diagram = Diagram::new(&machine);
        assert_eq!(diagram.nodes[0].half, RADIUS);
        assert!(diagram.nodes[1].half > diagram.names[1].width / 2.0);
    }

    #[test]
    fn odd_machines_draw() {
        assert!(Diagram::new(&Machine::default()).width > 0.0);
        let mut lonely = Machine::default();
        lonely.state("");
        lonely.state("x");
        lonely.arrow("y", "ε", "x");
        assert_eq!(Diagram::new(&lonely).nodes.len(), 3);
        assert_eq!(Diagram::new(&random(400, 3, 5)).nodes.len(), 400);
    }

    #[test]
    fn very_long_columns_draw() {
        let mut machine = Machine::default();
        for i in 0..32_000 {
            machine.state(&i.to_string());
        }
        for to in ["1", "2", "3"] {
            machine.arrow("0", "a", to);
        }
        assert_eq!(Diagram::new(&machine).lines.len(), 3);
    }

    #[test]
    fn drawing_is_repeatable() {
        let machine = random(25, 2, 42);
        assert_eq!(
            format!("{:?}", Diagram::new(&machine)),
            format!("{:?}", Diagram::new(&machine))
        );
    }
}
