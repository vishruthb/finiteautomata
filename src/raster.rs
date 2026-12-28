//! Paints a diagram, or a run through it, as pixels.

mod canvas;
mod deflate;
mod drawing;
mod film;
pub(crate) mod palette;
mod png;
#[cfg(test)]
pub(crate) mod tests;

use std::sync::LazyLock;

use canvas::{solid, Canvas};
pub(crate) use canvas::{Area, Pixel};
use drawing::{around, Drawing};
pub(crate) use film::Film;
use palette::Palette;

use crate::diagram::{arrowhead, Diagram};
use crate::geom::{pt, Curve, Point, Rect};
use crate::machine::Machine;
use crate::stage::{
    Cell, Stage, CELL, DOT, HEAD_RADIUS, LANDING, PULSE, RISE, STRIP_PAD, STRIP_RADIUS,
};
use crate::style::{Color, Theme, ENTRY_GAP, RADIUS, RING_GAP, STROKE};
use crate::text::{Text, Typesetter};
use crate::timeline::{Frame, Timeline};

/// Larger pictures are scaled down to this size.
const MOST_PIXELS: f32 = 64e6;
/// The longest side that a GIF can have.
const LONGEST_SIDE: f32 = 65535.0;
const SMALLEST_SCALE: f32 = 0.05;

/// Brings a scale into the range that a drawing of this size allows.
fn fit(width: f32, height: f32, scale: f32) -> f32 {
    let largest =
        (MOST_PIXELS / (width * height).max(1.0)).sqrt().min(LONGEST_SIDE / width.max(height));
    scale.max(SMALLEST_SCALE).min(largest)
}

fn pixel_size(width: f32, height: f32, scale: f32) -> (u32, u32) {
    let scale = fit(width, height, scale);
    let pixels = |length: f32| (length * scale).round().max(1.0) as u32;
    (pixels(width), pixels(height))
}

fn whole(width: f32, height: f32, scale: f32) -> Area {
    let (width, height) = pixel_size(width, height, scale);
    Area { left: 0, top: 0, right: width as usize, bottom: height as usize }
}

/// The still diagram as a PNG. `scale` is output pixels per drawing unit.
pub fn png(machine: &Machine, diagram: &Diagram, theme: &Theme, scale: f32) -> Vec<u8> {
    let scene = Scene { machine, diagram, theme: *theme };
    let looks = scene.idle();
    scene.png(diagram.width, diagram.height, scale, None, |drawing| {
        scene.wires(drawing);
        scene.states(drawing, &looks);
    })
}

/// One moment of a run as a PNG.
pub fn run_png(
    machine: &Machine,
    diagram: &Diagram,
    stage: &Stage,
    timeline: &Timeline,
    theme: &Theme,
    scale: f32,
    time: f32,
) -> Vec<u8> {
    let scene = Scene { machine, diagram, theme: *theme };
    let now = scene.at(timeline, time);
    scene.png(stage.width, stage.height, scale, Some(now.accepted), |drawing| {
        scene.ground(drawing, stage);
        scene.moment(drawing, stage, &now);
    })
}

/// Pixel size of a film.
pub fn film_size(stage: &Stage, scale: f32) -> (u32, u32) {
    pixel_size(stage.width, stage.height, scale)
}

/// Gives a theme without a background one that suits its lines.
pub(crate) fn opaque(theme: &Theme) -> Theme {
    let plain = Color::hex(if theme.line.is_light() { 0x000000 } else { 0xffffff });
    Theme { background: Some(theme.background.unwrap_or(plain)), ..*theme }
}

fn mix(from: Color, to: Color, amount: f32) -> Color {
    let level = (amount.clamp(0.0, 1.0) * 255.0 + 0.5) as u32;
    let [r, g, b, _] = canvas::blend([from.r, from.g, from.b, 0], [to.r, to.g, to.b, 0], level);
    Color { r, g, b }
}

/// The colours of one state.
#[derive(Clone, Copy, PartialEq)]
struct Look {
    fill: Color,
    line: Color,
    /// The inner ring, if the state accepts.
    ring: Color,
    name: Color,
}

/// The lit stretch of an arrow, and the dot at its end.
struct Pulse {
    stretch: Curve,
    radius: f32,
}

impl Pulse {
    /// The stretch runs between two fractions of the length of `curve`.
    fn new(curve: &Curve, tail: f32, head: f32) -> Pulse {
        const STEPS: usize = 32;
        let mut lengths = [0.0; STEPS + 1];
        for i in 1..=STEPS {
            let point = |i: usize| curve.at(i as f32 / STEPS as f32);
            lengths[i] = lengths[i - 1] + (point(i) - point(i - 1)).length();
        }
        let time = |fraction: f32| {
            let goal = fraction * lengths[STEPS];
            let i = lengths.partition_point(|&l| l < goal).clamp(1, STEPS);
            let step = (lengths[i] - lengths[i - 1]).max(1e-6);
            (i as f32 - 1.0 + (goal - lengths[i - 1]) / step) / STEPS as f32
        };
        let (from, to) = (time(tail), time(head));
        let (a, d) = (curve.at(from), curve.at(to));
        let third = (to - from) / 3.0;
        let stretch = Curve([a, a + curve.tangent(from) * third, d - curve.tangent(to) * third, d]);
        Pulse { stretch, radius: DOT * ((1.0 - head) / LANDING).clamp(0.0, 1.0) }
    }

    /// A curve never leaves the box around its control points.
    fn bounds(&self) -> Rect {
        around(&self.stretch.0).grow(self.radius.max(PULSE / 2.0))
    }
}

/// Everything that a run changes about the picture, at one moment.
struct Moment {
    frame: Frame,
    looks: Vec<Look>,
    pulses: Vec<Pulse>,
    /// Behind the symbol that is read next.
    head: Color,
    accepted: bool,
}

pub(crate) struct Scene<'a> {
    pub machine: &'a Machine,
    pub diagram: &'a Diagram,
    pub theme: Theme,
}

impl Scene<'_> {
    fn canvas(&self, area: Area) -> Canvas {
        Canvas::new(area, self.behind())
    }

    /// Makes a PNG of what `draw` draws, one part of it at a time: a still, or
    /// a moment of a run that is `accepted` or not.
    fn png(
        &self,
        width: f32,
        height: f32,
        scale: f32,
        accepted: Option<bool>,
        draw: impl Fn(&mut Drawing) + Sync,
    ) -> Vec<u8> {
        let (whole, scale) = (whole(width, height, scale), fit(width, height, scale));
        let palette =
            LazyLock::new(|| Palette::with_ramps(&self.colors(), &self.ramps(accepted), 256));
        png::encode(whole, scale, self.behind(), palette, draw)
    }

    fn behind(&self) -> Pixel {
        self.theme.background.map_or([0; 4], solid)
    }

    /// Every colour that fills an area.
    pub fn colors(&self) -> Vec<Pixel> {
        let Theme {
            line, text, fill, accept, accept_fill, reject, active, on_active, muted, ..
        } = self.theme;
        let mut colors = vec![self.behind()];
        colors.extend(
            [fill, accept_fill, active, accept, reject, line, text, on_active, muted].map(solid),
        );
        colors
    }

    /// The pairs of colours that meet along an edge or fade into each other, in
    /// a still or in a run that is `accepted` or not.
    pub fn ramps(&self, accepted: Option<bool>) -> Vec<(Pixel, Pixel)> {
        let Theme { line, text, fill, accept, accept_fill, .. } = self.theme;
        let mut ramps: Vec<_> =
            [line, text, accept].map(|color| (self.behind(), solid(color))).into();
        let mut add = |pairs: &[(Color, Color)]| {
            ramps.extend(pairs.iter().map(|&(a, b)| (solid(a), solid(b))));
        };
        add(&[(fill, line), (fill, text), (accept_fill, accept), (accept_fill, text)]);
        if let Some(accepted) = accepted {
            let Theme { active, on_active, muted, .. } = self.theme;
            let result = self.theme.verdict(accepted);
            add(&[
                (fill, muted),
                (fill, active),
                (fill, result),
                (accept_fill, active),
                (line, active),
                (accept, active),
                (accept, on_active),
                (active, on_active),
                (active, result),
                (result, on_active),
            ]);
            ramps.extend([active, result].map(|color| (self.behind(), solid(color))));
        }
        ramps
    }

    /// How the states look when nothing runs.
    fn idle(&self) -> Vec<Look> {
        let Theme { fill, line, text, accept, accept_fill, .. } = self.theme;
        let plain = Look { fill, line, ring: line, name: text };
        let accepting = Look { fill: accept_fill, line: accept, ring: accept, name: text };
        self.machine.accepting.iter().map(|&a| if a { accepting } else { plain }).collect()
    }

    fn at(&self, timeline: &Timeline, time: f32) -> Moment {
        let Theme { active, on_active, .. } = self.theme;
        let frame = timeline.frame(time);
        let accepted = timeline.trace().accepted;
        let head = mix(active, self.theme.verdict(accepted), frame.verdict);
        let mut looks = self.idle();
        for &(state, glow) in &frame.glow {
            let decides = timeline.decides(self.machine.accepting[state as usize]);
            let color = if decides { head } else { active };
            let look = &mut looks[state as usize];
            *look = Look {
                fill: mix(look.fill, color, glow),
                line: mix(look.line, color, glow),
                ring: mix(look.ring, on_active, glow),
                name: mix(look.name, on_active, glow),
            };
        }
        let curve = |wire: u32| &self.diagram.lines[wire as usize].curve;
        let pulses = frame
            .pulses
            .iter()
            .map(|&(wire, tail, head)| Pulse::new(curve(wire), tail, head))
            .collect();
        Moment { frame, looks, pulses, head, accepted }
    }

    /// Arrows and their labels.
    fn wires(&self, drawing: &mut Drawing) {
        let Theme { line: color, text, .. } = self.theme;
        let right = pt(1.0, 0.0);
        if let Some((tail, tip)) = self.diagram.entry {
            let end = tip - right * ENTRY_GAP;
            drawing.stroke(Curve([tail, tail, end, end]), STROKE, color);
        }
        for line in &self.diagram.lines {
            drawing.stroke(line.curve, STROKE, color);
        }
        if let Some((_, tip)) = self.diagram.entry {
            drawing.polygon(&arrowhead(tip, right), color);
        }
        for line in &self.diagram.lines {
            drawing.polygon(&arrowhead(line.tip, line.heading), color);
        }
        for line in &self.diagram.lines {
            write(drawing, &self.diagram.type_, line.text, line.label, text, 1.0);
        }
    }

    fn states(&self, drawing: &mut Drawing, looks: &[Look]) {
        for (i, (node, look)) in self.diagram.nodes.iter().zip(looks).enumerate() {
            if !drawing.sees(node.bounds()) {
                continue;
            }
            let outline = Rect::centered(node.at, node.half * 2.0, RADIUS * 2.0);
            drawing.rounded(outline, RADIUS, look.fill);
            drawing.ring(outline, RADIUS, STROKE, look.line);
            if self.machine.accepting[i] {
                drawing.ring(outline.grow(-RING_GAP), RADIUS - RING_GAP, STROKE, look.ring);
            }
            write(drawing, &self.diagram.type_, self.diagram.names[i], node.at, look.name, 1.0);
        }
    }

    /// The part of a run scene that never changes: arrows and an empty tape.
    fn ground(&self, drawing: &mut Drawing, stage: &Stage) {
        drawing.rounded(strip(stage), STRIP_RADIUS, self.theme.fill);
        drawing.origin = stage.origin;
        self.wires(drawing);
        drawing.origin = Point::default();
    }

    /// The part that does change, on top of the ground.
    fn moment(&self, drawing: &mut Drawing, stage: &Stage, now: &Moment) {
        drawing.origin = stage.origin;
        for pulse in &now.pulses {
            if drawing.sees(pulse.bounds()) {
                drawing.stroke(pulse.stretch, PULSE, self.theme.active);
                drawing.dot(pulse.stretch.0[3], pulse.radius, self.theme.active);
            }
        }
        self.states(drawing, &now.looks);
        drawing.origin = Point::default();
        if drawing.sees(strip(stage)) {
            self.tape(drawing, stage, now);
        }
        if now.frame.verdict > 0.0 {
            let (word, color) = (stage.word(now.accepted), self.theme.verdict(now.accepted));
            let at = stage.verdict + pt(0.0, RISE * (1.0 - now.frame.verdict));
            write(drawing, &stage.type_, word, at, color, now.frame.verdict);
        }
    }

    /// The read head and the symbols, which fade out as they scroll away.
    fn tape(&self, drawing: &mut Drawing, stage: &Stage, now: &Moment) {
        let Theme { text, muted, on_active, .. } = self.theme;
        let clip = drawing.clip;
        drawing.clip = clip.meet(drawing.pixels_of(strip(stage)));
        // The ε of an empty input counts as read.
        let position = if stage.empty { 1.0 } else { now.frame.head };
        let scroll = stage.scroll(position);
        let left = stage.tape.x - scroll;
        let (x, width) = stage.head(position);
        if width > 0.0 {
            let min = pt(left + x, stage.tape.y);
            drawing.rounded(Rect { min, max: min + pt(width, CELL) }, HEAD_RADIUS, now.head);
        }
        let hidden = |cell: &Cell| stage.presence(cell, scroll) <= 0.0;
        let first = stage.cells.partition_point(|cell| cell.x < scroll && hidden(cell));
        for (i, cell) in
            stage.cells.iter().enumerate().skip(first).take_while(|(_, cell)| !hidden(cell))
        {
            // How far the read head has moved past this cell.
            let past = position - i as f32;
            let color = if past < 0.0 {
                mix(text, on_active, 1.0 + past)
            } else {
                mix(on_active, muted, past)
            };
            let at = pt(left + cell.x + cell.width / 2.0, stage.tape.y + CELL / 2.0);
            write(drawing, &stage.type_, cell.text, at, color, stage.presence(cell, scroll));
        }
        drawing.clip = clip;
    }
}

fn strip(stage: &Stage) -> Rect {
    Rect { min: stage.tape, max: stage.tape + pt(stage.tape_width, CELL) }.grow(STRIP_PAD)
}

fn write(
    drawing: &mut Drawing,
    type_: &Typesetter,
    text: Text,
    at: Point,
    color: Color,
    opacity: f32,
) {
    if !drawing.sees(Rect::centered(at, text.width, text.height * 2.0).grow(1.0)) {
        return;
    }
    for glyph in type_.glyphs(text) {
        drawing.glyph(glyph.outline(), at + glyph.at, color, opacity);
    }
}
