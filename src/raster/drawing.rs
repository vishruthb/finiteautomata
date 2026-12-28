//! The shapes of a picture, before they are painted.

use super::canvas::{solid, Area, Pixel};
use crate::geom::{pt, Curve, Point, Rect};
use crate::style::Color;
use crate::text::{Outline, Step};

/// Outlines are stored in steps of 1/256 pixel.
pub const BITS: u32 = 8;
pub const ONE: i32 = 1 << BITS;
/// Largest distance in pixels between a curve and the lines that stand in
/// for it.
const FLATNESS: f32 = 0.03;

pub fn around(points: &[Point]) -> Rect {
    let mut area = Rect::EMPTY;
    points.iter().for_each(|&p| area.include(p));
    area
}

/// Closed outlines that are filled together.
#[derive(Clone, Default)]
struct Shape {
    points: Vec<(i32, i32)>,
    /// Where each outline ends in `points`.
    ends: Vec<usize>,
}

impl Shape {
    fn point(&mut self, p: Point) {
        self.points.push(((p.x * ONE as f32).round() as i32, (p.y * ONE as f32).round() as i32));
    }

    fn close(&mut self) {
        self.ends.push(self.points.len());
    }

    /// Points on the arc around `center` from `angle` through `turn`.
    fn arc(&mut self, center: Point, radius: f32, angle: f32, turn: f32) {
        let steps = (turn.abs() * (radius / (8.0 * FLATNESS)).sqrt()).ceil().max(1.0);
        for i in 0..=steps as u32 {
            self.point(center + Point::polar(angle + turn * i as f32 / steps) * radius);
        }
    }

    /// A box with round corners, traced backwards to cut a hole.
    fn rounded(&mut self, area: Rect, radius: f32, hole: bool) {
        use std::f32::consts::FRAC_PI_2;
        let radius = radius.min(area.width() / 2.0).min(area.height() / 2.0);
        let (min, max) = (area.min + pt(radius, radius), area.max - pt(radius, radius));
        let mut corners =
            [(max, 0.0), (pt(min.x, max.y), 1.0), (min, 2.0), (pt(max.x, min.y), 3.0)];
        if hole {
            corners.reverse();
        }
        for (center, quarter) in corners {
            let (from, turn) =
                if hole { (quarter + 1.0, -FRAC_PI_2) } else { (quarter, FRAC_PI_2) };
            self.arc(center, radius, from * FRAC_PI_2, turn);
        }
        self.close();
    }

    /// The outline of a stroke with round ends. The parts above and below the
    /// clip leave no trace in it, so a few points will do for them.
    fn stroke(&mut self, curve: Curve, width: f32, clip: Area) {
        use std::f32::consts::{FRAC_PI_2, PI};
        const STRIDE: usize = 16;
        let [a, b, c, d] = curve.0;
        let bend = (a - b * 2.0 + c).length().max((b - c * 2.0 + d).length());
        let steps = (0.75 * bend / FLATNESS).sqrt().ceil().max(1.0);
        let count = steps as usize;
        let half = width / 2.0;

        // Nothing between two places is further than this from their line.
        let margin = half + (STRIDE * STRIDE) as f32 * FLATNESS + 1.0;
        let (above, below) = (clip.top as f32 - margin, clip.bottom as f32 + margin);
        let hidden = |a: Point, b: Point| a.y.max(b.y) < above || a.y.min(b.y) > below;
        let at = |i: usize| curve.at(i as f32 / steps);
        let mut spine = Vec::new();
        for first in (0..count).step_by(STRIDE) {
            let last = count.min(first + STRIDE);
            let end = if hidden(at(first), at(last)) { first + 1 } else { last };
            spine.extend((first..end).map(|i| (at(i), curve.tangent(i as f32 / steps).unit())));
        }
        spine.push((d, curve.tangent(1.0).unit()));

        for &(p, heading) in &spine {
            self.point(p + heading.normal() * half);
        }
        if !hidden(d, d) {
            self.arc(d, half, spine[spine.len() - 1].1.angle() - FRAC_PI_2, PI);
        }
        for &(p, heading) in spine.iter().rev() {
            self.point(p - heading.normal() * half);
        }
        if !hidden(a, a) {
            self.arc(a, half, spine[0].1.angle() + FRAC_PI_2, PI);
        }
        self.close();
    }

    fn glyph(&mut self, outline: &Outline, at: Point, scale: f32) {
        let mut pen = Point::default();
        for step in &outline.steps {
            match *step {
                Step::Move(p) | Step::Line(p) => {
                    pen = at + p * scale;
                    self.point(pen);
                }
                Step::Quad(c, p) => {
                    let (c, p) = (at + c * scale, at + p * scale);
                    let bend = (pen - c * 2.0 + p).length();
                    let steps = (0.25 * bend / FLATNESS).sqrt().ceil().max(1.0);
                    for i in 1..=steps as u32 {
                        let t = i as f32 / steps;
                        let u = 1.0 - t;
                        self.point(pen * (u * u) + c * (2.0 * u * t) + p * (t * t));
                    }
                    pen = p;
                }
                Step::Close => self.close(),
            }
        }
    }

    /// The pixels that the outlines touch.
    fn area(&self) -> Area {
        let first = self.points.first().copied().unwrap_or_default();
        let (mut min, mut max) = (first, first);
        for &(x, y) in &self.points {
            min = (min.0.min(x), min.1.min(y));
            max = (max.0.max(x), max.1.max(y));
        }
        let pixel = |v: i32| v.max(0) as usize / ONE as usize;
        Area {
            left: pixel(min.0),
            top: pixel(min.1),
            right: pixel(max.0 + ONE - 1),
            bottom: pixel(max.1 + ONE - 1),
        }
    }
}

/// How a shape is filled.
#[derive(Clone, Copy)]
pub struct Fill {
    /// The pixels that may be covered.
    pub area: Area,
    pub color: Pixel,
    pub opacity: u32,
}

/// Part of an outline.
#[derive(Clone, Copy)]
pub struct Edge {
    pub from: (i32, i32),
    pub to: (i32, i32),
    /// The place of its shape in `fills`.
    pub fill: u32,
}

/// Some rows of a drawing.
pub struct Strip<'a> {
    pub area: Area,
    /// The edges in these rows, shape by shape.
    pub edges: &'a [Edge],
    pub fills: &'a [Fill],
}

/// Collects shapes in the order in which they are painted.
#[derive(Clone)]
pub struct Drawing {
    /// Output pixels per drawing unit.
    scale: f32,
    /// Added to every position, in drawing units.
    pub origin: Point,
    /// Nothing outside of this area is painted.
    pub clip: Area,
    fills: Vec<Fill>,
    /// The edges of each strip of rows, from the top of the drawing. An edge
    /// that crosses several strips is in all of them.
    strips: Vec<Vec<Edge>>,
    /// The pixels of all strips together.
    area: Area,
    shape: Shape,
}

/// Most pixels in a strip. This many fit into a fast cache, so shapes that
/// overlap do not wait for the memory.
const STRIP: usize = 1 << 14;

impl Drawing {
    pub fn new(area: Area, scale: f32) -> Drawing {
        let mut drawing = Drawing {
            scale,
            origin: Point::default(),
            clip: area,
            fills: Vec::new(),
            strips: Vec::new(),
            area,
            shape: Shape::default(),
        };
        drawing.begin(area);
        drawing
    }

    /// Starts again with another area.
    pub fn begin(&mut self, area: Area) {
        (self.area, self.clip) = (area, area);
        self.fills.clear();
        self.strips.iter_mut().for_each(Vec::clear);
        self.strips.resize(area.height().div_ceil(self.strip_height()), Vec::new());
    }

    /// Rows in a strip.
    fn strip_height(&self) -> usize {
        (STRIP / self.area.width().max(1)).max(1)
    }

    /// The strips from top to bottom.
    pub fn strips(&self) -> impl Iterator<Item = Strip<'_>> {
        let height = self.strip_height();
        self.strips.iter().zip((self.area.top..).step_by(height)).map(move |(edges, top)| {
            let bottom = self.area.bottom.min(top + height);
            Strip { area: Area { top, bottom, ..self.area }, edges, fills: &self.fills }
        })
    }

    fn place(&self, p: Point) -> Point {
        (p + self.origin) * self.scale
    }

    fn place_box(&self, area: Rect) -> Rect {
        Rect { min: self.place(area.min), max: self.place(area.max) }
    }

    /// The pixels that a box in drawing units touches.
    pub fn pixels_of(&self, area: Rect) -> Area {
        let area = self.place_box(area);
        let down = |v: f32| v.max(0.0) as usize;
        let up = |v: f32| v.max(0.0).ceil() as usize;
        Area {
            left: down(area.min.x),
            top: down(area.min.y),
            right: up(area.max.x),
            bottom: up(area.max.y),
        }
        .meet(self.clip)
    }

    /// True when a box in drawing units reaches into the clip.
    pub fn sees(&self, area: Rect) -> bool {
        !self.pixels_of(area).is_empty()
    }

    pub fn dot(&mut self, center: Point, radius: f32, color: Color) {
        self.rounded(Rect::centered(center, radius * 2.0, radius * 2.0), radius, color);
    }

    /// A box with round corners: also circles and capsules.
    pub fn rounded(&mut self, area: Rect, radius: f32, color: Color) {
        self.shape.rounded(self.place_box(area), radius * self.scale, false);
        self.fill(color, 1.0);
    }

    /// The outline of such a box: a line of this width, centred on its edge.
    pub fn ring(&mut self, area: Rect, radius: f32, width: f32, color: Color) {
        let half = width / 2.0;
        self.shape.rounded(self.place_box(area.grow(half)), (radius + half) * self.scale, false);
        self.shape.rounded(self.place_box(area.grow(-half)), (radius - half) * self.scale, true);
        self.fill(color, 1.0);
    }

    pub fn stroke(&mut self, curve: Curve, width: f32, color: Color) {
        if self.sees(around(&curve.0).grow(width)) {
            let curve = Curve(curve.0.map(|p| self.place(p)));
            self.shape.stroke(curve, width * self.scale, self.clip);
            self.fill(color, 1.0);
        }
    }

    pub fn polygon(&mut self, corners: &[Point], color: Color) {
        if self.sees(around(corners)) {
            corners.iter().for_each(|&p| self.shape.point(self.place(p)));
            self.shape.close();
            self.fill(color, 1.0);
        }
    }

    pub fn glyph(&mut self, outline: &Outline, at: Point, color: Color, opacity: f32) {
        self.shape.glyph(outline, self.place(at), self.scale);
        self.fill(color, opacity);
    }

    /// Fills the outlines and forgets them.
    fn fill(&mut self, color: Color, opacity: f32) {
        let area = self.shape.area().meet(self.clip);
        if !area.is_empty() {
            let fill = self.fills.len() as u32;
            let opacity = (opacity * 255.0 + 0.5) as u32;
            self.fills.push(Fill { area, color: solid(color), opacity });
            let height = self.strip_height();
            let strip = |row: usize| (row - self.area.top) / height;
            let mut start = 0;
            for &end in &self.shape.ends {
                let outline = &self.shape.points[start..end];
                let mut from = outline[outline.len() - 1];
                for &to in outline {
                    let (low, high) = (from.1.min(to.1) >> BITS, (from.1.max(to.1) - 1) >> BITS);
                    if from.1 != to.1 && high >= area.top as i32 && low < area.bottom as i32 {
                        let first = strip(area.top.max(low.max(0) as usize));
                        let last = strip(high.min(area.bottom as i32 - 1) as usize);
                        for strip in &mut self.strips[first..=last] {
                            strip.push(Edge { from, to, fill });
                        }
                    }
                    from = to;
                }
                start = end;
            }
        }
        self.shape.points.clear();
        self.shape.ends.clear();
    }
}
