//! How arrows run: every arrow is one arc that meets both states head-on.
//! Each picks the flattest arc that stays clear of everything else.

use crate::diagram::{Line, Node};
use crate::geom::{pt, Curve, Point, Rect};
use crate::machine::Wire;
use crate::style::{ENTRY, HEAD, RADIUS};
use crate::text::Text;
use crate::threads::gather;
use std::iter::StepBy;
use std::ops::Range;

/// Loops over four numbers run on the wide registers of any processor, so
/// whatever is measured often comes in rows of four.
const LANES: usize = 4;
type Row = [f32; LANES];
/// A number for each arc that an arrow may take on one side of the straight
/// line, flattest first.
type Arcs = [Row; 2];
/// What each arc costs: those that lean to the left of travel, then those
/// that lean to the right.
type Costs = [Arcs; 2];
type Counts = [[[i32; LANES]; 2]; 2];
const WAYS: usize = 2 * LANES;

/// How far each arc leans: how high its middle rises over a straight line
/// that reaches from -1 to 1.
const BULGES: Arcs = [[0.0, 0.15, 0.21, 0.27], [0.39, 0.53, 0.67, 0.84]];
/// The angle between each arc and the straight line.
const COS: Arcs = {
    let mut arcs = BULGES;
    let mut k = 0;
    while k < WAYS {
        let square = BULGES[k / LANES][k % LANES] * BULGES[k / LANES][k % LANES];
        arcs[k / LANES][k % LANES] = (1.0 - square) / (1.0 + square);
        k += 1;
    }
    arcs
};
const SIN: Arcs = {
    let mut arcs = BULGES;
    let mut k = 0;
    while k < WAYS {
        arcs[k / LANES][k % LANES] *= 1.0 + COS[k / LANES][k % LANES];
        k += 1;
    }
    arcs
};
/// How little each arc is liked for its bend alone. The right comes second,
/// and straight ahead counts once.
const TASTE: Costs = {
    let mut taste = [BULGES; 2];
    let mut k = 0;
    while k < WAYS {
        let bulge = BULGES[k / LANES][k % LANES];
        let bend = 5.4 * bulge * (1.0 - bulge * bulge / 3.0);
        taste[0][k / LANES][k % LANES] = bend;
        taste[1][k / LANES][k % LANES] = bend + 0.3;
        k += 1;
    }
    taste[1][0][0] = f32::INFINITY;
    taste
};
/// Directions a loop may point, with a penalty for the less usual ones.
const LOOPS: [(f32, f32, f32); 8] = {
    const D: f32 = std::f32::consts::FRAC_1_SQRT_2;
    [
        (0.0, -1.0, 0.0),
        (0.0, 1.0, 0.7),
        (D, -D, 1.8),
        (-D, -D, 1.8),
        (D, D, 2.0),
        (-D, D, 2.0),
        (1.0, 0.0, 2.2),
        (-1.0, 0.0, 2.2),
    ]
};
/// Places along an arrow where its label may sit.
const SPOTS: [(f32, f32); 5] = [(0.5, 0.0), (0.42, 0.25), (0.58, 0.25), (0.34, 0.6), (0.66, 0.6)];
/// Where a label goes, in this order, if a later arrow got in its way: so many
/// paces from the middle of its arrow.
const STOPS: [f32; 13] = [0.0, -1.0, 1.0, -2.0, 2.0, -3.0, 3.0, -4.0, 4.0, -5.0, 5.0, -6.0, 6.0];
/// It leaves its place only if that arrow is this close.
const CLOSE: f32 = 2.0;
/// The room it then looks for between itself and other arrows.
const ROOM: f32 = 6.0;
/// How close an arrow may come to the centre of a state.
const NEAR: f32 = RADIUS + 13.0;
/// Arrows that share a state should land at least this far apart, and loops
/// need more room: 24 and 45 degrees, as lengths of a chord.
const APART: f32 = 0.416;
const ASIDE: f32 = 0.765;
/// How far arrows and labels may reach beyond the states.
const MARGIN: f32 = 200.0;
/// How many arrows that follow the rule make one piece of work for a thread.
const RULED: usize = 512;

/// Whether there is time to search for the best arcs. Each arrow is weighed
/// against those near it: few in a sparse machine, most of them in a dense one.
/// It is also weighed against every state.
pub fn is_searched(states: usize, wires: usize) -> bool {
    let (states, wires) = (states as f32, wires as f32);
    let density = wires / states;
    (wires <= 160.0 || wires * density * density <= 640.0) && wires * states <= 500_000.0
}

pub fn route(nodes: &[Node], wires: &[Wire], labels: &[Text], start: Option<u32>) -> Vec<Line> {
    if wires.is_empty() {
        return Vec::new();
    }
    if !is_searched(nodes.len(), wires.len()) || !Ink::fits(&page(nodes)) {
        let parts: Vec<_> = wires.chunks(RULED).zip(labels.chunks(RULED)).collect();
        let mut lines = Vec::with_capacity(wires.len());
        let work = |&(wires, labels): &(&[Wire], &[Text]), lines: &mut Vec<Line>| {
            lines.extend(wires.iter().zip(labels).map(|(wire, &text)| rule(nodes, wire, text)))
        };
        gather(parts.len(), &parts, &mut lines, work, Vec::append);
        return lines;
    }
    let mut router = Router::new(nodes, wires, labels, start);
    // Short arrows first: they have the fewest ways to go. Loops last.
    let mut order: Vec<(bool, u32, u32)> = (0..)
        .zip(wires)
        .map(|(i, wire)| {
            let gap = nodes[wire.from as usize].at - nodes[wire.to as usize].at;
            (wire.from == wire.to, gap.dot(gap) as u32, i)
        })
        .collect();
    order.sort_unstable();
    let fans: Vec<Fan> = order
        .iter()
        .take_while(|(is_loop, ..)| !is_loop)
        .map(|&(.., i)| router.fan(i as usize))
        .collect();
    // The arrows that settle first should know roughly where the others will
    // be. Few arrows do without, and for many it takes too long.
    if (16..80).contains(&wires.len()) {
        for (&(.., i), fan) in order.iter().zip(&fans) {
            router.sketch(i as usize, fan);
        }
    }
    for (k, &(.., i)) in order.iter().enumerate() {
        let i = i as usize;
        router.lift(i);
        let choice = match fans.get(k) {
            Some(fan) => router.cross_over(i, fan),
            None => router.turn_back(i),
        };
        router.settle(i, choice);
    }
    router.tidy();
    router.lines
}

/// A box around all states, with room for arrows and labels.
fn page(nodes: &[Node]) -> Rect {
    let mut page = Rect::EMPTY;
    nodes.iter().for_each(|node| page.union(node.bounds()));
    page.grow(MARGIN)
}

/// An angle, as the cosine and sine that turn a vector by it.
type Turn = (f32, f32);

fn turned(v: Point, (cos, sin): Turn) -> Point {
    pt(v.x * cos - v.y * sin, v.x * sin + v.y * cos)
}

fn back((cos, sin): Turn) -> Turn {
    (cos, -sin)
}

/// Unlike the methods of `f32`, these compile to one instruction. Nothing
/// here is ever NaN.
fn least(a: f32, b: f32) -> f32 {
    if a < b {
        a
    } else {
        b
    }
}

fn most(a: f32, b: f32) -> f32 {
    if a > b {
        a
    } else {
        b
    }
}

/// The stroke of an arrow stops this far from its tip.
const GAP: f32 = HEAD.0 * 0.7;

/// How far the control points of an arc lie from its ends. They make it
/// circular, but long arcs level off instead of ballooning.
fn reach(span: f32, cos: f32) -> f32 {
    least(span / (1.5 * (1.0 + cos)), 110.0 + span * 0.12)
}

/// An arc from one state to another, before its label is set. `along` is
/// the unit vector between them, `lean` how far the arc turns away from it.
fn arc(from: &Node, to: &Node, along: Point, lean: Turn) -> Line {
    let (outward, inward) = (turned(along, back(lean)), turned(along * -1.0, lean));
    let start = from.edge(outward);
    let tip = to.edge(inward);
    let end = tip + inward * GAP;
    let reach = reach((end - start).length(), lean.0);
    let curve = Curve([start, start + outward * reach, end + inward * reach, end]);
    Line { curve, tip, heading: inward * -1.0, ..Line::default() }
}

/// Angles at which a loop leaves its state (21 degrees), flares out (36)
/// and brings in the arrowhead (24).
const OPEN: Turn = (0.9336, 0.3584);
const FLARE: Turn = (0.8090, 0.5878);
const HEADING: Turn = (0.9135, 0.4067);

/// A loop that points along the unit vector `out`.
fn looped(node: &Node, out: Point) -> Line {
    const REACH: f32 = RADIUS * 1.72;
    let start = node.edge(turned(out, back(OPEN)));
    let tip = node.edge(turned(out, OPEN));
    let heading = turned(out, HEADING) * -1.0;
    let end = tip - heading * GAP;
    let curve = Curve([
        start,
        start + turned(out, back(FLARE)) * REACH,
        end + turned(out, FLARE) * (REACH - HEAD.0 * 0.5),
        end,
    ]);
    Line { curve, tip, heading, ..Line::default() }
}

/// The point of `curve` at `t`, and the way from there to the centre of a
/// label on its left. The right is just as far.
fn aside(curve: &Curve, text: Text, t: f32) -> (Point, Point) {
    let normal = curve.tangent(t).unit().normal();
    let reach = normal.x.abs() * text.width / 2.0 + normal.y.abs() * text.height / 2.0;
    (curve.at(t), normal * (reach + 6.5))
}

/// A box with `room` around it, but for the side opposite to `away`.
fn beyond(area: &Rect, away: Point, room: f32) -> Rect {
    let (area, step) = (area.grow(room), away * room);
    Rect { min: area.min + step, max: area.max + step }
}

/// The free place for a label that is closest to the middle of its arrow, first
/// on the side of `out`.
fn free_place(ink: &Ink, line: &Line, out: Point, room: f32) -> Option<Point> {
    let pace = most(0.05, 12.0 / line.curve.tangent(0.5).length());
    let stops = STOPS.iter().map(|stop| 0.5 + stop * pace).filter(|t| (0.19..0.81).contains(t));
    let places = stops.map(|t| aside(&line.curve, line.text, t));
    [1.0, -1.0].into_iter().find_map(|side| {
        places.clone().find_map(|(at, way)| {
            let way = way * if way.dot(out) < 0.0 { -side } else { side };
            let area = Rect::centered(at + way, line.text.width, line.text.height);
            ink.is_free(&area, way.unit(), room).then_some(at + way)
        })
    })
}

/// The centre of a label beside `curve` at `t`, on its left (1) or right (-1).
fn beside(curve: &Curve, text: Text, t: f32, side: f32) -> Point {
    let (at, way) = aside(curve, text, t);
    at + way * side
}

/// The arc an arrow gets in a machine that is not searched: straight ahead,
/// or slightly bent on the way back.
fn rule(nodes: &[Node], wire: &Wire, text: Text) -> Line {
    const BENT: Turn = (0.9397, 0.3420);
    let (from, to) = (&nodes[wire.from as usize], &nodes[wire.to as usize]);
    let line = if wire.from == wire.to {
        looped(from, pt(0.0, -1.0))
    } else {
        let along = to.at - from.at;
        arc(from, to, along.unit(), if along.x > 0.0 { (1.0, 0.0) } else { BENT })
    };
    Line { text, label: beside(&line.curve, text, 0.5, 1.0), ..line }
}

/// A curve sampled at even steps.
#[derive(Clone, Copy)]
struct Trail {
    x: [f32; POINTS],
    y: [f32; POINTS],
}

const POINTS: usize = 7;
/// How much each control point counts at each sample.
const WEIGHTS: [[f32; POINTS]; 4] = {
    let mut weights = [[0.0; POINTS]; 4];
    let mut i = 0;
    while i < POINTS {
        let t = i as f32 / (POINTS - 1) as f32;
        let u = 1.0 - t;
        weights[0][i] = u * u * u;
        weights[1][i] = 3.0 * u * u * t;
        weights[2][i] = 3.0 * u * t * t;
        weights[3][i] = t * t * t;
        i += 1;
    }
    weights
};

impl Trail {
    fn new(curve: &Curve) -> Trail {
        let mut trail = Trail { x: [0.0; POINTS], y: [0.0; POINTS] };
        for (p, weights) in curve.0.iter().zip(&WEIGHTS) {
            for (i, weight) in weights.iter().enumerate() {
                trail.x[i] += p.x * weight;
                trail.y[i] += p.y * weight;
            }
        }
        trail
    }

    fn bounds(&self) -> Rect {
        let mut bounds = Rect::EMPTY;
        for i in 0..POINTS {
            bounds.min = pt(least(self.x[i], bounds.min.x), least(self.y[i], bounds.min.y));
            bounds.max = pt(most(self.x[i], bounds.max.x), most(self.y[i], bounds.max.y));
        }
        bounds
    }
}

/// Four trails side by side. A few points of each are plenty to tell what
/// it crosses.
#[derive(Clone)]
struct Bundle {
    x: [Row; SOME],
    y: [Row; SOME],
    bounds: Rect,
}

const SOME: usize = 3;
/// Trails that are not there run far outside of any drawing.
const AWAY: f32 = 1e9;

impl Bundle {
    const EMPTY: Bundle =
        Bundle { x: [[AWAY; LANES]; SOME], y: [[AWAY; LANES]; SOME], bounds: Rect::EMPTY };

    fn set(&mut self, k: usize, trail: &Trail) {
        for i in 0..SOME {
            self.x[i][k] = trail.x[i * (POINTS / 2)];
            self.y[i][k] = trail.y[i * (POINTS / 2)];
        }
        self.bounds.union(trail.bounds());
    }

    fn clear(&mut self, k: usize) {
        for i in 0..SOME {
            (self.x[i][k], self.y[i][k]) = (AWAY, AWAY);
        }
    }
}

/// Every arc an arrow may take, seen from the middle of the straight line
/// between its states. Pricing all of them against an obstacle costs little
/// more than pricing one.
struct Fan {
    middle: Point,
    along: Point,
    normal: Point,
    /// Half the distance between the states.
    half: f32,
    /// The arcs as they are drawn: those that lean left pass the points
    /// `t * (wide + more * bow), low + tall * bow` for every `t` from -1 to
    /// 1, where `bow` is `1 - t * t`. The others are their mirror images.
    wide: Arcs,
    more: Arcs,
    low: Arcs,
    tall: Arcs,
    /// The height of the roundest arc.
    top: f32,
    /// Arcs are close to circles that all meet in the same two points, so
    /// exactly one such circle runs through any other point. How flat it is
    /// tells which arcs pass that point on either side: twice the distance
    /// from its centre to the straight line.
    flat: Arcs,
    /// Half the distance between those two points, squared.
    meet: f32,
    /// What each arc costs in a drawing with no other arrows.
    costs: Costs,
}

impl Fan {
    fn new(from: &Node, to: &Node) -> Fan {
        let gap = to.at - from.at;
        let half = gap.length() / 2.0;
        let along = gap * (0.5 / half);
        let near = (from.edge(along) - from.at).length();
        let far = (to.edge(along) - to.at).length() + GAP;
        let edge = (near + far) / 2.0;
        let mut fan = Fan {
            middle: from.at + along * (half + near - edge),
            along,
            normal: along.normal(),
            half,
            wide: BULGES,
            more: BULGES,
            low: BULGES,
            tall: BULGES,
            top: 0.0,
            flat: BULGES,
            meet: half * half - edge * edge,
            costs: TASTE,
        };
        for i in 0..2 {
            for k in 0..LANES {
                let (cos, sin) = (COS[i][k], SIN[i][k]);
                let wide = half - edge * cos;
                let reach = 0.75 * reach(2.0 * wide, cos);
                fan.wide[i][k] = wide;
                fan.more[i][k] = wide * 0.5 - reach * cos;
                fan.low[i][k] = edge * sin;
                fan.tall[i][k] = reach * sin;
                // Even the straight line is a circle, if a large one.
                let top = most((edge + reach) * sin, 0.05);
                fan.flat[i][k] = fan.meet / top - top;
                fan.top = top;
            }
        }
        fan
    }

    /// A box that holds every arc.
    fn bounds(&self) -> Rect {
        let along = pt(self.along.x.abs(), self.along.y.abs());
        let reach = along * self.half + pt(along.y, along.x) * self.top;
        Rect { min: self.middle - reach, max: self.middle + reach }
    }

    /// Penalties for arcs that touch a state close to another arrow, given
    /// the directions of all arrows as seen from that state. At the far
    /// end, left is right.
    fn crowd(&self, others: &[Point], far: bool, costs: &mut Costs) {
        let along = if far { self.along * -1.0 } else { self.along };
        for other in others {
            let (x, y) = (other.dot(along), other.dot(self.normal));
            // Not even the roundest arc comes close to those behind.
            if x < -0.25 {
                continue;
            }
            for (costs, y) in costs.iter_mut().zip([y, -y]) {
                for i in 0..2 {
                    for k in 0..LANES {
                        let gap = 2.0 - 2.0 * (x * COS[i][k] + y * SIN[i][k]);
                        costs[i][k] += crowding(gap, APART, 2.6);
                    }
                }
            }
        }
    }

    /// Points as seen from the straight line: how far along, how far left.
    fn see(&self, x: &Row, y: &Row) -> (Row, Row) {
        let (mut ahead, mut aside) = ([0.0; LANES], [0.0; LANES]);
        for k in 0..LANES {
            let (x, y) = (x[k] - self.middle.x, y[k] - self.middle.y);
            ahead[k] = x * self.along.x + y * self.along.y;
            aside[k] = x * self.normal.x + y * self.normal.y;
        }
        (ahead, aside)
    }

    /// Penalties for arcs that come too close to states other than their own.
    fn avoid(&mut self, nodes: &[Node], wire: &Wire) {
        let mut costs = self.costs;
        for (state, node) in (0..).zip(nodes) {
            let gap = node.at - self.middle;
            let flat = node.half - RADIUS;
            let (x, y) = (gap.dot(self.along).abs(), gap.dot(self.normal).abs());
            if x > self.half + flat || y > self.top + NEAR + flat {
                continue;
            }
            if state == wire.from || state == wire.to {
                continue;
            }
            // A long state is several round ones in a row, which together
            // count twice.
            let more = (flat * (2.0 / RADIUS) + 0.99) as i32;
            let weight = if more > 0 { 0.5 } else { 1.0 };
            for i in 0..=more {
                let gap = gap + pt(least(i as f32 * RADIUS - flat, flat), 0.0);
                let (x, y) = (gap.dot(self.along).abs(), gap.dot(self.normal));
                if x > self.half {
                    continue;
                }
                for (costs, y) in costs.iter_mut().zip([y, -y]) {
                    if y > -NEAR {
                        self.keep_clear(pt(x, y), weight, costs);
                    }
                }
            }
        }
        self.costs = costs;
    }

    /// Penalties for arcs on one side that come too close to a point.
    fn keep_clear(&self, p: Point, weight: f32, costs: &mut Arcs) {
        for (i, costs) in costs.iter_mut().enumerate() {
            let (wide, more) = (&self.wide[i], &self.more[i]);
            let (low, tall) = (&self.low[i], &self.tall[i]);
            let (mut t, mut gap) = ([0.0; LANES], [0.0; LANES]);
            for k in 0..LANES {
                t[k] = least(p.x / (wide[k] + more[k] * 0.5), 1.0);
            }
            // The nearest place on an arc: walk towards it along the tangent.
            for _ in 0..2 {
                for k in 0..LANES {
                    let bow = 1.0 - t[k] * t[k];
                    let x = p.x - t[k] * (wide[k] + more[k] * bow);
                    let y = p.y - low[k] - tall[k] * bow;
                    let ahead = wide[k] + more[k] * (3.0 * bow - 2.0);
                    let up = -2.0 * tall[k] * t[k];
                    let step = (x * ahead + y * up) / (ahead * ahead + up * up);
                    t[k] = least(most(t[k] + step, -1.0), 1.0);
                    gap[k] = x * x + y * y;
                }
            }
            for k in 0..LANES {
                let gap = gap[k].sqrt();
                let tight = if gap < NEAR { 4.0 + (NEAR - gap) * 0.6 } else { 0.0 };
                // An arrow hidden behind a state is worse than any detour.
                let hidden = if gap < RADIUS + 3.0 { 20.0 } else { 0.0 };
                costs[k] += (tight + hidden) * weight;
            }
        }
    }

    /// Counts how often each arc crosses other arrows.
    fn cross(&self, others: &Bundle, counts: &mut Counts) {
        const NONE: f32 = f32::NEG_INFINITY;
        const ALL: f32 = f32::INFINITY;
        let roundest = self.flat[1][LANES - 1];
        let (mut x, mut y, mut flat) = (others.x, others.y, others.x);
        for i in 0..SOME {
            (x[i], y[i]) = self.see(&others.x[i], &others.y[i]);
            for k in 0..LANES {
                let square = x[i][k] * x[i][k] + y[i][k] * y[i][k];
                flat[i][k] = (self.meet - square) / y[i][k].abs();
            }
        }
        // Where trails pass the straight line between the states.
        let mut pass = others.x;
        for i in 1..SOME {
            for k in 0..LANES {
                let rise = y[i][k] - y[i - 1][k];
                let at = x[i - 1][k] * y[i][k] - x[i][k] * y[i - 1][k];
                let inside = self.meet * rise * rise - at * at;
                pass[i][k] = least(inside, -y[i][k] * y[i - 1][k]);
            }
        }
        for k in 0..LANES {
            let far = (flat[0][k] < roundest) & (flat[1][k] < roundest) & (flat[2][k] < roundest);
            if far & (pass[1][k] <= 0.0) & (pass[2][k] <= 0.0) {
                continue;
            }
            // An arc and the straight line enclose an area: whatever enters
            // it without passing the line must cross the arc.
            for i in 1..SOME {
                let (a, b) = (flat[i - 1][k], flat[i][k]);
                let (from, to) = (usize::from(y[i - 1][k] <= 0.0), usize::from(y[i][k] <= 0.0));
                if from == to {
                    self.charge(&mut counts[from], least(a, b), most(a, b));
                } else if pass[i][k] > 0.0 {
                    self.charge(&mut counts[from], a, ALL);
                    self.charge(&mut counts[to], b, ALL);
                } else {
                    self.charge(&mut counts[from], NONE, a);
                    self.charge(&mut counts[to], NONE, b);
                }
            }
        }
    }

    /// Counts a crossing for arcs that are flatter than `min`, but not
    /// flatter than `max`.
    fn charge(&self, counts: &mut [[i32; LANES]; 2], min: f32, max: f32) {
        for (counts, flat) in counts.iter_mut().zip(&self.flat) {
            for k in 0..LANES {
                counts[k] += i32::from((flat[k] > min) & (flat[k] <= max));
            }
        }
    }
}

/// Penalty for two arrows that touch a state too close together, given the
/// squared distance between their directions.
fn crowding(gap: f32, apart: f32, worst: f32) -> f32 {
    most(worst - most(gap, 0.0).sqrt() * (worst / apart), 0.0)
}

/// A coarse picture of the drawing, with a bit for every few pixels, that
/// tells at a glance whether a place is free. States, arrows and labels are
/// kept in separate layers.
struct Ink {
    grid: Grid,
    bits: Vec<[u64; 3]>,
}

const STATES: usize = 0;
const ARROWS: usize = 1;
const LABELS: usize = 2;

/// Where the bits of a picture are: rows of words.
#[derive(Clone, Copy)]
struct Grid {
    origin: Point,
    words: i32,
    rows: i32,
}

impl Grid {
    /// Bits for each pixel.
    const SCALE: f32 = 0.25;

    /// Visits every other bit along a trail, which is enough to hit a label.
    fn follow(self, trail: &Trail, mut look: impl FnMut(usize, u64)) {
        const ONE: f32 = 4096.0;
        let (right, bottom) = ((self.words * 64 - 1) as f32, (self.rows - 1) as f32);
        let x = trail.x.map(|x| least(most((x - self.origin.x) * Grid::SCALE, 0.0), right) * ONE);
        let y = trail.y.map(|y| least(most((y - self.origin.y) * Grid::SCALE, 0.0), bottom) * ONE);
        for i in 1..POINTS {
            let (dx, dy) = (x[i] - x[i - 1], y[i] - y[i - 1]);
            let steps = (most(dx.abs(), dy.abs()) * (0.5 / ONE)) as i32 + 1;
            let part = 1.0 / steps as f32;
            let (dx, dy) = ((dx * part) as i32, (dy * part) as i32);
            let (mut x, mut y) = (x[i - 1] as i32, y[i - 1] as i32);
            for _ in 0..steps {
                look(((y >> 12) * self.words + (x >> 18)) as usize, 1 << (x >> 12 & 63));
                (x, y) = (x + dx, y + dy);
            }
        }
    }

    /// Visits the words that a box covers, a column at a time, with the bits
    /// it covers in each.
    fn cover(self, area: &Rect, mut look: impl FnMut(StepBy<Range<usize>>, u64)) {
        let (min, max) =
            ((area.min - self.origin) * Grid::SCALE, (area.max - self.origin) * Grid::SCALE);
        let (left, right) = ((min.x as i32).max(0), (max.x as i32).min(self.words * 64 - 1));
        let top = (min.y as i32).clamp(0, self.rows);
        let end = (max.y as i32 + 1).clamp(top, self.rows);
        for word in left >> 6..=right >> 6 {
            let from = !0 << (left - word * 64).max(0);
            let to = !0 >> (63 - (right - word * 64).min(63));
            let words = (top * self.words + word) as usize..(end * self.words) as usize;
            look(words.step_by(self.words as usize), from & to);
        }
    }
}

impl Ink {
    /// Whether a page is small enough for a picture. [`Grid::follow`] counts
    /// up to 524,288 bits along each side, and a larger area would take more
    /// than 100 MB.
    fn fits(page: &Rect) -> bool {
        let (width, height) = (page.width() * Grid::SCALE, page.height() * Grid::SCALE);
        most(width, height) < 500_000.0 && width * height < 2.5e8
    }

    fn new(page: &Rect) -> Ink {
        let words = (page.width() * Grid::SCALE / 64.0) as i32 + 1;
        let rows = (page.height() * Grid::SCALE) as i32 + 1;
        let grid = Grid { origin: page.min, words, rows };
        Ink { grid, bits: vec![[0; 3]; (words * rows) as usize] }
    }

    fn add_arrow(&mut self, trail: &Trail) {
        self.grid.follow(trail, |word, bits| self.bits[word][ARROWS] |= bits);
    }

    fn add_box(&mut self, layer: usize, area: &Rect) {
        self.grid.cover(area, |words, bits| {
            for word in words {
                self.bits[word][layer] |= bits;
            }
        });
    }

    fn remove_box(&mut self, layer: usize, area: &Rect) {
        self.grid.cover(area, |words, bits| {
            for word in words {
                self.bits[word][layer] &= !bits;
            }
        });
    }

    /// How much of a trail runs over labels.
    fn labels_on(&self, trail: &Trail) -> u32 {
        let mut count = 0;
        self.grid.follow(trail, |word, bits| {
            count += u32::from(self.bits[word][LABELS] & bits != 0);
        });
        count
    }

    /// Whether a box covers something of each layer.
    fn under(&self, area: &Rect) -> [bool; 3] {
        let mut found = [0; 3];
        self.grid.cover(area, |words, bits| {
            for word in words {
                for (found, layer) in found.iter_mut().zip(&self.bits[word]) {
                    *found |= layer & bits;
                }
            }
        });
        found.map(|bits| bits != 0)
    }

    /// Whether a label at `area` stands alone, with `room` around it. Its own
    /// arrow, which lies opposite to `away`, may be closer.
    fn is_free(&self, area: &Rect, away: Point, room: f32) -> bool {
        let under = self.under(&beyond(area, away, room));
        !(under[ARROWS] || under[LABELS] || under[STATES] && self.under(area)[STATES])
    }

    /// The price of a label at `area`, given what is there.
    fn clutter(&self, area: &Rect) -> f32 {
        let under = self.under(&area.grow(2.0));
        let price = |layer: usize, price| if under[layer] { price } else { 0.0 };
        price(STATES, 5.0) + price(ARROWS, 2.5) + price(LABELS, 4.5)
    }
}

/// The directions of the arrows at each state, seen from its centre. Those
/// of arrows that are not there yet are zero, which is close to nothing.
struct Ends {
    all: Vec<Point>,
    /// Where the arrows of each state begin in that list.
    first: Vec<u32>,
    /// Where both ends of each arrow are.
    slots: Vec<[u32; 2]>,
}

impl Ends {
    fn new(states: usize, wires: &[Wire], start: Option<u32>) -> Ends {
        // Counted two places ahead, `first` is right once `slots` is full.
        let mut first = vec![0u32; states + 2];
        if let Some(start) = start {
            first[start as usize + 2] += 1;
        }
        for wire in wires {
            first[wire.from as usize + 2] += 1;
            first[wire.to as usize + 2] += 1;
        }
        for i in 2..first.len() {
            first[i] += first[i - 1];
        }
        let mut all = vec![Point::default(); first[states + 1] as usize];
        let mut slot = |state: u32| {
            let next = &mut first[state as usize + 1];
            *next += 1;
            *next - 1
        };
        if let Some(start) = start {
            all[slot(start) as usize] = pt(-1.0, 0.0);
        }
        let slots = wires.iter().map(|wire| [slot(wire.from), slot(wire.to)]).collect();
        Ends { all, first, slots }
    }

    fn at(&self, state: u32) -> &[Point] {
        let state = state as usize;
        &self.all[self.first[state] as usize..self.first[state + 1] as usize]
    }

    fn set(&mut self, i: usize, from: Point, to: Point) {
        let slots = self.slots[i];
        self.all[slots[0] as usize] = from;
        self.all[slots[1] as usize] = to;
    }
}

/// An arrow with its label, and what this choice costs.
struct Choice {
    line: Line,
    /// The way from the arrow to the centre of its label.
    aside: Point,
    trail: Trail,
    way: usize,
    cost: f32,
}

struct Router<'a> {
    nodes: &'a [Node],
    wires: &'a [Wire],
    labels: &'a [Text],
    lines: Vec<Line>,
    /// The way from each arrow to the centre of its label.
    asides: Vec<Point>,
    /// Which arc of its fan each arrow takes so far.
    ways: Vec<Option<usize>>,
    bundles: Vec<Bundle>,
    ends: Ends,
    ink: Ink,
}

impl<'a> Router<'a> {
    fn new(nodes: &'a [Node], wires: &'a [Wire], labels: &'a [Text], start: Option<u32>) -> Self {
        let mut router = Router {
            nodes,
            wires,
            labels,
            lines: vec![Line::default(); wires.len()],
            asides: vec![Point::default(); wires.len()],
            ways: vec![None; wires.len()],
            bundles: vec![Bundle::EMPTY; wires.len() / LANES + 1],
            ends: Ends::new(nodes.len(), wires, start),
            ink: Ink::new(&page(nodes)),
        };
        nodes.iter().for_each(|node| router.ink.add_box(STATES, &node.bounds()));
        if let Some(start) = start {
            let tip = nodes[start as usize].edge(pt(-1.0, 0.0));
            let tail = tip - pt(ENTRY, 0.0);
            let entry = Trail::new(&Curve([tail, tail, tip, tip]));
            router.bundles[wires.len() / LANES].set(wires.len() % LANES, &entry);
            router.ink.add_arrow(&entry);
        }
        router
    }

    fn fan(&self, i: usize) -> Fan {
        let wire = &self.wires[i];
        let mut fan = Fan::new(&self.nodes[wire.from as usize], &self.nodes[wire.to as usize]);
        fan.avoid(self.nodes, wire);
        fan
    }

    /// Picks an arc without a thought for labels.
    fn sketch(&mut self, i: usize, fan: &Fan) {
        let way = cheapest(self.price(i, fan).as_flattened().as_flattened());
        let line = self.bend(i, fan, way);
        self.put(i, way, &line, &Trail::new(&line.curve));
    }

    /// Takes a sketched arrow away again.
    fn lift(&mut self, i: usize) {
        self.bundles[i / LANES].clear(i % LANES);
        self.ends.set(i, Point::default(), Point::default());
    }

    fn settle(&mut self, i: usize, Choice { line, aside, trail, way, .. }: Choice) {
        self.put(i, way, &line, &trail);
        self.ink.add_arrow(&trail);
        self.ink.add_box(LABELS, &line.label_box());
        self.lines[i] = line;
        self.asides[i] = aside;
    }

    /// Moves labels that other arrows ran into, or came close to, along their
    /// own arrows to a free place.
    fn tidy(&mut self) {
        for (line, &way) in self.lines.iter_mut().zip(&self.asides) {
            let (area, out) = (line.label_box(), way.unit());
            if !self.ink.under(&beyond(&area, out, CLOSE))[ARROWS] {
                continue;
            }
            self.ink.remove_box(LABELS, &area);
            line.label = [ROOM, 0.0]
                .into_iter()
                .find_map(|room| free_place(&self.ink, line, out, room))
                .unwrap_or(line.label);
            self.ink.add_box(LABELS, &line.label_box());
        }
    }

    fn put(&mut self, i: usize, way: usize, line: &Line, trail: &Trail) {
        let wire = &self.wires[i];
        let (from, to) = (&self.nodes[wire.from as usize], &self.nodes[wire.to as usize]);
        self.ways[i] = Some(way);
        self.bundles[i / LANES].set(i % LANES, trail);
        self.ends.set(i, (line.curve.0[0] - from.at).unit(), (line.tip - to.at).unit());
    }

    /// The best direction for a loop.
    fn turn_back(&self, i: usize) -> Choice {
        let wire = &self.wires[i];
        let node = &self.nodes[wire.from as usize];
        let others = self.ends.at(wire.from);
        let mut costs = LOOPS.map(|(x, y, taste)| {
            let gaps = others.iter().map(|&other| other - pt(x, y));
            taste + gaps.map(|gap| crowding(gap.dot(gap), ASIDE, 7.0)).sum::<f32>()
        });
        self.choose(i, &mut costs, LOOPS.len(), &SPOTS[..1], |way| {
            let line = looped(node, pt(LOOPS[way].0, LOOPS[way].1));
            let trail = Trail::new(&line.curve);
            let busy = self.ink.under(&trail.bounds())[ARROWS];
            (line, trail, if busy { 6.0 } else { 0.0 })
        })
    }

    /// The best arc between two states.
    fn cross_over(&self, i: usize, fan: &Fan) -> Choice {
        let mut costs = self.price(i, fan);
        // The best one is seldom beyond the first two.
        self.choose(i, costs.as_flattened_mut().as_flattened_mut(), 2, &SPOTS, |way| {
            let line = self.bend(i, fan, way);
            let trail = Trail::new(&line.curve);
            (line, trail, least(self.ink.labels_on(&trail) as f32 * 3.0, 6.0))
        })
    }

    /// Draws the cheapest ways for an arrow and picks the one that is best
    /// with its label.
    fn choose(
        &self,
        i: usize,
        costs: &mut [f32],
        tries: usize,
        spots: &[(f32, f32)],
        draw: impl Fn(usize) -> (Line, Trail, f32),
    ) -> Choice {
        let mut best: Option<Choice> = None;
        for _ in 0..tries {
            let way = cheapest(costs);
            let cost = std::mem::replace(&mut costs[way], f32::INFINITY);
            if best.as_ref().is_some_and(|best| best.cost <= cost) {
                break;
            }
            let (line, trail, more) = draw(way);
            let arrow = Choice { line, aside: Point::default(), trail, way, cost: cost + more };
            self.set_label(i, arrow, spots, &mut best);
        }
        best.expect("the first candidate is always kept")
    }

    /// What every arc between two states costs, but for its label.
    fn price(&self, i: usize, fan: &Fan) -> Costs {
        let mut costs = fan.costs;
        let wire = &self.wires[i];
        // Wires come sorted by the state they leave.
        let first = self.wires.partition_point(|other| other.from < wire.to);
        let partner = self.wires[first..]
            .iter()
            .take_while(|other| other.from == wire.to)
            .position(|other| other.to == wire.from);
        if let Some(partner) = partner {
            costs[0][0][0] = f32::INFINITY;
            // Opposite arrows look best as a symmetric pair.
            if let Some(way) = self.ways[first + partner] {
                let costs = costs.as_flattened_mut().as_flattened_mut();
                costs.iter_mut().for_each(|cost| *cost += 1.2);
                costs[way] -= 1.2;
            }
        }
        fan.crowd(self.ends.at(wire.from), false, &mut costs);
        fan.crowd(self.ends.at(wire.to), true, &mut costs);
        let bounds = fan.bounds();
        let mut counts = Counts::default();
        for bundle in self.bundles.iter().filter(|bundle| bundle.bounds.overlaps(&bounds)) {
            fan.cross(bundle, &mut counts);
        }
        let counts = counts.as_flattened().as_flattened();
        for (cost, &count) in costs.as_flattened_mut().as_flattened_mut().iter_mut().zip(counts) {
            *cost += 3.0 * count as f32;
        }
        costs
    }

    /// Draws one arc of a fan.
    fn bend(&self, i: usize, fan: &Fan, way: usize) -> Line {
        let wire = &self.wires[i];
        let (from, to) = (&self.nodes[wire.from as usize], &self.nodes[wire.to as usize]);
        let lean = (COS[way % WAYS / LANES][way % LANES], SIN[way % WAYS / LANES][way % LANES]);
        arc(from, to, fan.along, if way < WAYS { lean } else { back(lean) })
    }

    /// Finds the best spot for the label of an arrow, and keeps the arrow if
    /// it beats the best so far.
    fn set_label(&self, i: usize, arrow: Choice, spots: &[(f32, f32)], best: &mut Option<Choice>) {
        let mut limit = best.as_ref().map_or(f32::INFINITY, |best| best.cost);
        let mut label = None;
        let text = self.labels[i];
        let curve = &arrow.line.curve;
        let bulge = (curve.0[1] - curve.0[0]).cross(curve.0[3] - curve.0[0]);
        let outside = if bulge >= -1e-2 { 1.0 } else { -1.0 };
        for &(t, taste) in spots {
            let mut cost = arrow.cost + taste;
            if cost >= limit {
                continue;
            }
            let (at, way) = aside(curve, text, t);
            for way in [way * outside, way * -outside] {
                let area = Rect::centered(at + way, text.width, text.height);
                let clutter = if cost < limit { self.ink.clutter(&area) } else { 0.0 };
                if cost + clutter < limit {
                    limit = cost + clutter;
                    label = Some((at + way, way));
                }
                cost += 0.7;
            }
        }
        if let Some((label, aside)) = label {
            let line = Line { text, label, ..arrow.line };
            *best = Some(Choice { line, aside, cost: limit, ..arrow });
        }
    }
}

fn cheapest(costs: &[f32]) -> usize {
    let mut way = 0;
    for k in 1..costs.len() {
        if costs[k] < costs[way] {
            way = k;
        }
    }
    way
}
