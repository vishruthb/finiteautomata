//! Writes a diagram as SVG.

use std::ops::Range;

use crate::diagram::{arrowhead, Diagram, Line, Node};
use crate::geom::{pt, Point};
use crate::machine::Machine;
use crate::style::{Color, Theme, ENTRY_GAP, RADIUS, RING_GAP, STROKE};
use crate::text::Glyph;
use crate::threads::gather;

/// Every number from 0 to 999.9 as text. The highest byte is the length.
static NUMBERS: [u64; 10_000] = {
    let mut table = [0; 10_000];
    let mut tenths = 0;
    while tenths < table.len() {
        let mut text = [0; 8];
        let mut length = 0;
        let mut unit = 1000;
        while unit >= 10 {
            if tenths >= unit || unit == 10 {
                text[length] = b'0' + (tenths / unit % 10) as u8;
                length += 1;
            }
            unit /= 10;
        }
        if tenths % 10 > 0 {
            text[length] = b'.';
            text[length + 1] = b'0' + (tenths % 10) as u8;
            length += 2;
        }
        text[7] = length as u8;
        table[tenths] = u64::from_le_bytes(text);
        tenths += 1;
    }
    table
};

/// How much blank space an [`Ink`] makes at a time.
const BLANK: usize = 4096;

/// A place in tenths of a pixel, which is as fine as the drawing gets.
#[derive(Clone, Copy)]
struct Spot {
    x: i32,
    y: i32,
}

impl Spot {
    fn new(p: Point) -> Spot {
        Spot { x: tenths(p.x), y: tenths(p.y) }
    }
}

impl std::ops::Sub for Spot {
    type Output = Spot;
    fn sub(self, other: Spot) -> Spot {
        Spot { x: self.x - other.x, y: self.y - other.y }
    }
}

/// Rounds to tenths. Adding 1.5 * 2^52 leaves the whole part of a number in
/// its lowest bits, which is quicker than a checked conversion.
#[inline(always)]
fn tenths(value: f32) -> i32 {
    (f64::from(value) * 10.0 + 6_755_399_441_055_744.0).to_bits() as i32
}

/// Writes one short element. It keeps its own count of what it has written,
/// so that a run of numbers never waits for memory.
struct Pen<'a> {
    room: &'a mut [u8; Pen::ROOM],
    end: usize,
}

impl Pen<'_> {
    /// Longer than any one element.
    const ROOM: usize = 192;

    #[inline(always)]
    fn put<const N: usize>(&mut self, literal: &[u8; N]) {
        self.room[self.end..self.end + N].copy_from_slice(literal);
        self.end += N;
    }

    /// Writes a number of tenths, set off from the number before it if there
    /// is one. A minus sign is enough to part two numbers.
    #[inline(always)]
    fn number(&mut self, tenths: i32, follows: bool) {
        let out: &mut [u8; 32] = self.room[self.end..].first_chunk_mut().expect("room is left");
        out[0] = b' ' + (b'-' - b' ') * u8::from(tenths < 0);
        let mut at = usize::from((tenths < 0) | follows);
        let mut size = tenths.unsigned_abs() as usize;
        let mut padded = false;
        for unit in [10_000_000, 10_000] {
            if padded || size >= unit {
                at = group(out, at, size / unit * 10, padded);
                size %= unit;
                padded = true;
            }
        }
        self.end += group(out, at, size, padded);
    }

    #[inline(always)]
    fn spot(&mut self, spot: Spot, follows: bool) {
        self.number(spot.x, follows);
        self.number(spot.y, true);
    }

    fn color(&mut self, color: Color) {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        self.put(b"#");
        for byte in [color.r, color.g, color.b] {
            self.put(&[HEX[byte as usize / 16], HEX[byte as usize % 16]]);
        }
    }

    /// Path data for the stroke of a line.
    #[inline(always)]
    fn curve(&mut self, line: &Line) {
        let [a, b, c, d] = line.curve.0.map(Spot::new);
        self.put(b"M");
        self.spot(a, false);
        if is_straight(line.curve.0) {
            self.put(b"l");
            self.spot(d - a, false);
        } else {
            self.put(b"c");
            self.spot(b - a, false);
            self.spot(c - a, true);
            self.spot(d - a, true);
        }
    }

    /// Path data for an arrowhead.
    #[inline(always)]
    fn arrowhead(&mut self, tip: Point, heading: Point) {
        let [tip, a, b, c] = arrowhead(tip, heading).map(Spot::new);
        self.put(b"M");
        self.spot(tip, false);
        self.put(b"l");
        self.spot(a - tip, false);
        self.spot(b - a, true);
        self.spot(c - b, true);
        self.put(b"z");
    }

    /// The outline of a state, `inset` pixels inside its edge. The element
    /// is left open so that attributes can follow.
    fn outline(&mut self, node: &Node, inset: f32) {
        let r = RADIUS - inset;
        if node.half <= RADIUS {
            self.put(b"<circle cx=\"");
            self.number(tenths(node.at.x), false);
            self.put(b"\" cy=\"");
            self.number(tenths(node.at.y), false);
            self.put(b"\" r=\"");
        } else {
            let half = node.half - inset;
            self.put(b"<rect x=\"");
            self.number(tenths(node.at.x - half), false);
            self.put(b"\" y=\"");
            self.number(tenths(node.at.y - r), false);
            self.put(b"\" width=\"");
            self.number(tenths(half * 2.0), false);
            self.put(b"\" height=\"");
            self.number(tenths(r * 2.0), false);
            self.put(b"\" rx=\"");
        }
        self.number(tenths(r), false);
        self.put(b"\"");
    }
}

/// Writes up to three digits and a decimal, and returns where they end.
#[inline(always)]
fn group(out: &mut [u8; 32], mut at: usize, tenths: usize, padded: bool) -> usize {
    if padded {
        out[at..at + 2].copy_from_slice(b"00");
        at += usize::from(tenths < 1000) + usize::from(tenths < 100);
    }
    let text = NUMBERS[tenths];
    out[at..at + 8].copy_from_slice(&text.to_le_bytes());
    at + (text >> 56 & 7) as usize
}

/// Whether nobody could tell a line from the straight way between its ends.
fn is_straight([a, b, c, d]: [Point; 4]) -> bool {
    const SLACK: f32 = 0.05;
    let way = d - a;
    let limit = way.dot(way) * SLACK * SLACK;
    [b, c].iter().all(|&p| way.cross(p - a).powi(2) <= limit)
}

/// Bytes that are being written.
#[derive(Default)]
pub struct Ink {
    /// What has been written, then blank space for a [`Pen`].
    bytes: Vec<u8>,
    end: usize,
}

impl Ink {
    pub fn with_capacity(capacity: usize) -> Ink {
        Ink { bytes: Vec::with_capacity(capacity), end: 0 }
    }

    pub fn finish(mut self) -> Vec<u8> {
        self.bytes.truncate(self.end);
        self.bytes
    }

    pub fn str(&mut self, text: &str) {
        self.append(text.as_bytes());
    }

    fn append(&mut self, bytes: &[u8]) {
        let end = self.end + bytes.len();
        if let Some(blank) = self.bytes.get_mut(self.end..end) {
            blank.copy_from_slice(bytes);
        } else {
            self.bytes.truncate(self.end);
            self.bytes.extend_from_slice(bytes);
        }
        self.end = end;
    }

    pub fn background(&mut self, theme: &Theme) {
        if let Some(color) = theme.background {
            self.str(&format!("<rect width=\"100%\" height=\"100%\" fill=\"{color}\"/>\n"));
        }
    }

    /// Moves everything from `other` to the end of this.
    fn join(&mut self, other: &mut Ink) {
        self.append(&other.bytes[..other.end]);
        other.end = 0;
    }

    #[inline(always)]
    fn element(&mut self, write: impl FnOnce(&mut Pen)) {
        if self.bytes.len() < self.end + Pen::ROOM {
            self.bytes.resize(self.end + BLANK, 0);
        }
        let room = self.bytes[self.end..].first_chunk_mut().expect("just made");
        let mut pen = Pen { room, end: 0 };
        write(&mut pen);
        self.end += pen.end;
    }

    /// Path data for the stroke of a line.
    pub fn curve(&mut self, line: &Line) {
        self.element(|pen| pen.curve(line));
    }

    /// Glyphs around `at`, as references to shapes from [`Ink::shapes`].
    pub fn text(&mut self, glyphs: &[Glyph], at: Point) {
        for glyph in glyphs {
            self.element(|pen| {
                pen.put(b"<use href=\"#fa");
                pen.number(glyph.key() as i32 * 10, false);
                pen.put(b"\" x=\"");
                pen.number(tenths(at.x + glyph.at.x), false);
                pen.put(b"\" y=\"");
                pen.number(tenths(at.y + glyph.at.y), false);
                pen.put(b"\"/>");
            });
        }
    }

    /// Defines every glyph once, for [`Ink::text`] to repeat.
    pub fn shapes<'a>(&mut self, glyphs: impl Iterator<Item = &'a Glyph>) {
        let mut seen = Vec::new();
        self.str("<defs>\n");
        for glyph in glyphs {
            let key = glyph.key();
            if key >= seen.len() {
                seen.resize(key + 1, false);
            }
            if !std::mem::replace(&mut seen[key], true) {
                self.element(|pen| {
                    pen.put(b"<path id=\"fa");
                    pen.number(key as i32 * 10, false);
                    pen.put(b"\" d=\"");
                });
                self.str(&glyph.outline().path);
                self.str("\"/>\n");
            }
        }
        self.str("</defs>\n");
    }
}

/// Makes text safe inside markup and attribute values.
pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            c if c < ' ' => out.push(' '),
            c => out.push(c),
        }
    }
    out
}

/// One sentence for people who cannot see the drawing.
pub fn describe(diagram: &Diagram) -> String {
    let (states, transitions) = (diagram.nodes.len(), diagram.transitions);
    let ending = |count| if count == 1 { "" } else { "s" };
    format!(
        "Finite automaton with {states} state{} and {transitions} transition{}",
        ending(states),
        ending(transitions)
    )
}

/// The still drawing.
pub fn render(machine: &Machine, diagram: &Diagram, theme: &Theme) -> Vec<u8> {
    // Enough for short names and symbols: moving a large drawing costs more
    // than room that stays empty.
    let room = 8192 + diagram.nodes.len() * 240 + diagram.lines.len() * 195;
    let mut ink = Ink::with_capacity(room);
    let (width, height) = (tenths(diagram.width), tenths(diagram.height));
    ink.element(|pen| {
        pen.put(b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"");
        pen.number(width, false);
        pen.put(b"\" height=\"");
        pen.number(height, false);
        pen.put(b"\" viewBox=\"0 0");
        pen.number(width, true);
        pen.number(height, true);
        pen.put(b"\" role=\"img\" aria-label=\"");
    });
    ink.str(&describe(diagram));
    ink.str("\">\n");
    ink.shapes(diagram.type_.glyphs.iter());
    ink.background(theme);
    Scene { diagram, theme, accepting: &machine.accepting }.paint(&mut ink, &LAYERS);
    ink.str("</svg>\n");
    ink.finish()
}

/// Every arrow with its label, and the arrow into the start state.
pub fn arrows(ink: &mut Ink, diagram: &Diagram, theme: &Theme) {
    Scene { diagram, theme, accepting: &[] }.paint(ink, &LAYERS[..3]);
}

/// Every state with its name.
pub fn states(ink: &mut Ink, machine: &Machine, diagram: &Diagram, theme: &Theme) {
    Scene { diagram, theme, accepting: &machine.accepting }.paint(ink, &LAYERS[3..]);
}

/// Shapes of one kind. They share an element that holds their colours.
#[derive(Clone, Copy)]
enum Layer {
    Shafts,
    Heads,
    Labels,
    States,
    Names,
}

/// The drawing from back to front.
const LAYERS: [Layer; 5] =
    [Layer::Shafts, Layer::Heads, Layer::Labels, Layer::States, Layer::Names];

struct Scene<'a> {
    diagram: &'a Diagram,
    theme: &'a Theme,
    accepting: &'a [bool],
}

impl Scene<'_> {
    /// How many shapes a layer has.
    fn count(&self, layer: Layer) -> usize {
        match layer {
            Layer::Shafts | Layer::Heads | Layer::Labels => self.diagram.lines.len(),
            Layer::States | Layer::Names => self.diagram.nodes.len(),
        }
    }

    /// Draws some layers, on several threads if there is much to draw.
    fn paint(&self, ink: &mut Ink, layers: &[Layer]) {
        const PIECE: usize = 500;
        let shapes: usize = layers.iter().map(|&layer| self.count(layer)).sum();
        let mut pieces = Vec::with_capacity(shapes / PIECE + layers.len());
        for &layer in layers {
            let count = self.count(layer);
            // A layer without shapes still has a beginning and an end.
            for first in (0..count.max(1)).step_by(PIECE) {
                pieces.push((layer, first..count.min(first + PIECE)));
            }
        }
        let draw = |(layer, part): &(Layer, Range<usize>), ink: &mut Ink| {
            self.draw(ink, *layer, part.clone())
        };
        gather(shapes / 1000, &pieces, ink, draw, Ink::join);
    }

    /// Draws a part of a layer. The first part opens it and the last one
    /// closes it.
    fn draw(&self, ink: &mut Ink, layer: Layer, part: Range<usize>) {
        let Scene { diagram, theme, accepting } = *self;
        let (first, last) = (part.start == 0, part.end == self.count(layer));
        match layer {
            Layer::Shafts => {
                if first {
                    ink.element(|pen| {
                        pen.put(b"<g fill=\"none\" stroke=\"");
                        pen.color(theme.line);
                        pen.put(b"\" stroke-width=\"");
                        pen.number(tenths(STROKE), false);
                        pen.put(b"\" stroke-linecap=\"round\">\n");
                    });
                }
                if let Some((tail, tip)) = diagram.entry.filter(|_| first) {
                    ink.element(|pen| {
                        pen.put(b"<path d=\"M");
                        pen.spot(Spot::new(tail), false);
                        pen.put(b"h");
                        pen.number(tenths(tip.x - tail.x - ENTRY_GAP), false);
                        pen.put(b"\"/>\n");
                    });
                }
                for line in &diagram.lines[part] {
                    ink.element(|pen| {
                        pen.put(b"<path d=\"");
                        pen.curve(line);
                        pen.put(b"\"/>\n");
                    });
                }
                if last {
                    ink.str("</g>\n");
                }
            }
            Layer::Heads => {
                if first {
                    ink.element(|pen| {
                        pen.put(b"<path fill=\"");
                        pen.color(theme.line);
                        pen.put(b"\" d=\"");
                    });
                }
                if let Some((_, tip)) = diagram.entry.filter(|_| first) {
                    ink.element(|pen| pen.arrowhead(tip, pt(1.0, 0.0)));
                }
                for line in &diagram.lines[part] {
                    ink.element(|pen| pen.arrowhead(line.tip, line.heading));
                }
                if last {
                    ink.str("\"/>\n");
                }
            }
            Layer::Labels => {
                if first {
                    ink.element(|pen| {
                        pen.put(b"<g fill=\"");
                        pen.color(theme.text);
                        pen.put(b"\">\n");
                    });
                }
                for line in &diagram.lines[part] {
                    ink.text(diagram.type_.glyphs(line.text), line.label);
                    ink.str("\n");
                }
                if last {
                    ink.str("</g>\n");
                }
            }
            Layer::States => {
                if first {
                    ink.element(|pen| {
                        pen.put(b"<g fill=\"");
                        pen.color(theme.fill);
                        pen.put(b"\" stroke=\"");
                        pen.color(theme.line);
                        pen.put(b"\" stroke-width=\"");
                        pen.number(tenths(STROKE), false);
                        pen.put(b"\">\n");
                    });
                }
                for (node, &accepts) in diagram.nodes[part.clone()].iter().zip(&accepting[part]) {
                    if accepts {
                        for inset in [0.0, RING_GAP] {
                            ink.element(|pen| {
                                pen.outline(node, inset);
                                pen.put(b" fill=\"");
                                pen.color(theme.accept_fill);
                                pen.put(b"\" stroke=\"");
                                pen.color(theme.accept);
                                pen.put(b"\"/>\n");
                            });
                        }
                    } else {
                        ink.element(|pen| {
                            pen.outline(node, 0.0);
                            pen.put(b"/>\n");
                        });
                    }
                }
                if last {
                    ink.str("</g>\n");
                }
            }
            Layer::Names => {
                if first {
                    ink.element(|pen| {
                        pen.put(b"<g fill=\"");
                        pen.color(theme.text);
                        pen.put(b"\">\n");
                    });
                }
                for (node, name) in diagram.nodes[part.clone()].iter().zip(&diagram.names[part]) {
                    ink.text(diagram.type_.glyphs(*name), node.at);
                    ink.str("\n");
                }
                if last {
                    ink.str("</g>\n");
                }
            }
        }
    }
}

/// The lit copy of a state that is current in a run. Its fill and its outline
/// take the colours of the group around it.
pub fn lit(ink: &mut Ink, diagram: &Diagram, state: usize, accepts: bool, theme: &Theme) {
    let node = &diagram.nodes[state];
    ink.element(|pen| pen.outline(node, 0.0));
    ink.str("/>");
    if accepts {
        ink.element(|pen| pen.outline(node, RING_GAP));
        ink.str(&format!(" fill=\"none\" stroke=\"{}\"/>", theme.on_active));
    }
    ink.str(&format!("<g fill=\"{}\" stroke=\"none\">", theme.on_active));
    ink.text(diagram.type_.glyphs(diagram.names[state]), node.at);
    ink.str("</g>");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers() {
        let cases = [
            (0.0, "0"),
            (-0.04, "0"),
            (0.05, "0.1"),
            (-0.5, "-0.5"),
            (7.25, "7.2"),
            (99.96, "100"),
            (1000.1, "1000.1"),
            (12045.0, "12045"),
            (1234567.0, "1234567"),
        ];
        for (value, text) in cases {
            let mut ink = Ink::default();
            ink.element(|pen| pen.number(tenths(value), false));
            assert_eq!(String::from_utf8(ink.finish()).unwrap(), text);
        }
    }

    #[test]
    fn drawing_is_complete() {
        let mut machine = Machine::default();
        machine.set_start("q0");
        machine.set_accepting("q1");
        machine.arrow("q0", "a", "q1");
        machine.arrow("q1", "a", "a rather long name");
        let svg = render(&machine, &Diagram::new(&machine), &Theme::named("paper").unwrap());
        let svg = String::from_utf8(svg).unwrap();
        assert!(svg.starts_with("<svg ") && svg.ends_with("</svg>\n"));
        assert_eq!(svg.matches("<circle").count(), 3);
        assert_eq!(svg.matches("rx=").count(), 1);
        assert_eq!(svg.matches("<g ").count(), svg.matches("</g>").count());
    }

    #[test]
    fn threads_lose_nothing() {
        let count = 3000;
        let mut machine = Machine::default();
        machine.set_start("q0");
        for i in 0..count {
            machine.arrow(&format!("q{i}"), "a", &format!("q{}", (i + 1) % count));
            machine.arrow(&format!("q{i}"), "b", &format!("q{}", i * 7 % count));
        }
        let diagram = Diagram::new(&machine);
        let theme = Theme::named("paper").unwrap();
        let svg = String::from_utf8(render(&machine, &diagram, &theme)).unwrap();
        assert_eq!(svg.matches("<circle").count() + svg.matches("rx=").count(), count);
        let labels: u32 = diagram.lines.iter().map(|line| line.text.count).sum();
        let names: u32 = diagram.names.iter().map(|name| name.count).sum();
        assert_eq!(svg.matches("<use").count(), (labels + names) as usize);

        // The same drawing on one thread, one shape at a time.
        let scene = Scene { diagram: &diagram, theme: &theme, accepting: &machine.accepting };
        let mut ink = Ink::default();
        for layer in LAYERS {
            for i in 0..scene.count(layer) {
                scene.draw(&mut ink, layer, i..i + 1);
            }
        }
        let alone = String::from_utf8(ink.finish()).unwrap();
        assert_eq!(alone.matches("<path d=\"M").count(), diagram.lines.len() + 1);
        assert!(svg.ends_with(&(alone + "</svg>\n")));
    }
}
