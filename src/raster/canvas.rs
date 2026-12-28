//! A small painter for flat shapes. Every pixel gets the exact share of it
//! that a shape covers, so edges come out smooth at any scale.

use super::drawing::{Fill, Strip, BITS, ONE};
use crate::style::Color;

/// Value of a pixel that is covered in full: twice its area in steps.
const FULL: u32 = 2 << (2 * BITS);

pub type Pixel = [u8; 4];

/// A box of whole pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Area {
    pub left: usize,
    pub top: usize,
    pub right: usize,
    pub bottom: usize,
}

impl Area {
    pub fn is_empty(&self) -> bool {
        self.left >= self.right || self.top >= self.bottom
    }

    pub fn width(&self) -> usize {
        self.right.saturating_sub(self.left)
    }

    pub fn height(&self) -> usize {
        self.bottom.saturating_sub(self.top)
    }

    /// Number of pixels.
    pub fn size(&self) -> usize {
        self.width() * self.height()
    }

    pub fn meet(&self, o: Area) -> Area {
        Area {
            left: self.left.max(o.left),
            top: self.top.max(o.top),
            right: self.right.min(o.right),
            bottom: self.bottom.min(o.bottom),
        }
    }

    pub fn join(&self, o: Area) -> Area {
        Area {
            left: self.left.min(o.left),
            top: self.top.min(o.top),
            right: self.right.max(o.right),
            bottom: self.bottom.max(o.bottom),
        }
    }

    /// The pixels of each row, as ranges into the pixels of a larger area.
    pub fn rows(self, within: Area) -> impl Iterator<Item = std::ops::Range<usize>> {
        (self.top..self.bottom).map(move |y| {
            let first = (y - within.top) * within.width() + self.left - within.left;
            first..first + self.width()
        })
    }
}

/// A pixel that hides what is under it.
pub fn solid(color: Color) -> Pixel {
    [color.r, color.g, color.b, 255]
}

/// Blends `over` into `under`; at 255 only `over` is left.
pub fn blend(under: Pixel, over: Pixel, level: u32) -> Pixel {
    let (under, over) = (u32::from_le_bytes(under), u32::from_le_bytes(over));
    // Two channels at a time, with exact rounding.
    let pair = |shift: u32| {
        let sum = ((under >> shift) & 0xff00ff) * (255 - level)
            + ((over >> shift) & 0xff00ff) * level
            + 0x800080;
        ((sum + ((sum >> 8) & 0xff00ff)) >> 8) & 0xff00ff
    };
    (pair(0) | pair(8) << 8).to_le_bytes()
}

/// Sums up how much of each pixel a shape covers. Edges record where the
/// covered part of a row grows or shrinks; adding these changes up from
/// left to right gives the cover of every pixel. The sums are whole numbers
/// and do not depend on the clip, so a clipped shape matches the full one.
#[derive(Clone)]
struct Cover {
    area: Area,
    /// One change per pixel, and one after the end of each row. All of them
    /// are zero between two shapes.
    changes: Vec<i32>,
    /// The first and the last change of each row.
    spans: Vec<(usize, usize)>,
}

impl Cover {
    fn begin(&mut self, area: Area) {
        self.area = area;
        let size = (area.width() + 1) * area.height();
        self.changes.resize(size.max(self.changes.len()), 0);
        self.spans.clear();
        self.spans.resize(area.height(), (usize::MAX, 0));
    }

    fn edge(&mut self, a: (i32, i32), b: (i32, i32)) {
        let (top, bottom, sign) = if a.1 < b.1 { (a, b, 1) } else { (b, a, -1) };
        let mut y = top.1.max(self.area.top as i32 * ONE);
        let end = bottom.1.min(self.area.bottom as i32 * ONE);
        if y >= end {
            return;
        }
        let slope = (((bottom.0 - top.0) as i64) << 32) / (bottom.1 - top.1) as i64;
        let left = self.area.left as i32 * ONE;
        let at = |y: i32| top.0 - left + (((y - top.1) as i64 * slope) >> 32) as i32;
        let mut x = at(y);
        while y < end {
            let row = y >> BITS;
            let next = ((row + 1) * ONE).min(end);
            let next_x = at(next);
            self.piece(row as usize - self.area.top, x, next_x, (next - y) * sign);
            (x, y) = (next_x, next);
        }
    }

    /// Adds the part of an edge that lies in one row.
    fn piece(&mut self, row: usize, x0: i32, x1: i32, rise: i32) {
        let width = self.area.width() as i32;
        let (from, to) = (x0.min(x1), x0.max(x1));
        let (first, last) = (from >> BITS, to >> BITS);
        if first >= width {
            return;
        }
        let changes = &mut self.changes[row * (width as usize + 1)..][..width as usize + 1];
        let span = &mut self.spans[row];
        span.0 = span.0.min(first.max(0) as usize);
        span.1 = span.1.max((last + 1).clamp(0, width) as usize);
        let mut add = |column: i32, from: i32, to: i32, rise: i32| {
            if column < 0 {
                changes[0] += rise * 2 * ONE;
            } else if column < width {
                let missed = rise * (from + to - 2 * column * ONE);
                changes[column as usize] += rise * 2 * ONE - missed;
                changes[column as usize + 1] += missed;
            }
        };
        if first == last || last < 0 {
            return add(first, from, to, rise);
        }
        let rate = rise as f32 / (to - from) as f32;
        let (mut x, mut risen) = (from, 0);
        for column in first.max(-1)..=last.min(width) {
            let next = ((column + 1) * ONE).min(to);
            let reached = if next == to { rise } else { ((next - from) as f32 * rate) as i32 };
            add(column, x, next, reached - risen);
            (x, risen) = (next, reached);
        }
    }
}

#[derive(Clone)]
pub struct Canvas {
    /// The part of the picture that this canvas holds.
    pub area: Area,
    /// RGBA with the colours already multiplied by the opacity.
    pub pixels: Vec<Pixel>,
    cover: Cover,
}

impl Canvas {
    pub fn new(area: Area, background: Pixel) -> Canvas {
        Canvas {
            area,
            pixels: vec![background; area.size()],
            cover: Cover { area, changes: Vec::new(), spans: Vec::new() },
        }
    }

    /// Starts again as an empty canvas for another area.
    pub fn reset(&mut self, area: Area, background: Pixel) {
        self.area = area;
        self.pixels.clear();
        self.pixels.resize(area.size(), background);
    }

    pub fn paint(&mut self, strip: Strip) {
        for edges in strip.edges.chunk_by(|a, b| a.fill == b.fill) {
            let Fill { area, color, opacity } = strip.fills[edges[0].fill as usize];
            self.cover.begin(area.meet(strip.area));
            edges.iter().for_each(|edge| self.cover.edge(edge.from, edge.to));
            self.fill(color, opacity);
        }
    }

    /// Blends a colour into every pixel that is covered.
    fn fill(&mut self, color: Pixel, opacity: u32) {
        /// Changes that are looked at together: inside of a shape there are
        /// none.
        const GROUP: usize = 8;
        let Cover { area, changes, spans } = &mut self.cover;
        let level = |sum: i32| (sum.unsigned_abs().min(FULL) * opacity + FULL / 2) / FULL;
        let rows = changes.chunks_exact_mut(area.width() + 1).zip(area.rows(self.area));
        for (&(first, last), (changes, pixels)) in spans.iter().zip(rows) {
            if first > last {
                continue;
            }
            let pixels = &mut self.pixels[pixels];
            let end = area.width().min(last + 1);
            let (mut at, mut sum) = (first, 0);
            while at < end {
                let group = at..end.min(at + GROUP);
                at = group.end;
                for (change, pixel) in changes[group.clone()].iter_mut().zip(&mut pixels[group]) {
                    sum += std::mem::take(change);
                    *pixel = blend(*pixel, color, level(sum));
                }
                let quiet = |group: &&[i32]| group.iter().fold(0, |any, change| any | change) == 0;
                let alike = changes[at..end].chunks(GROUP).take_while(quiet).count() * GROUP;
                let next = end.min(at + alike);
                flood(&mut pixels[at..next], color, level(sum));
                at = next;
            }
            changes[last] = 0;
            // Past the last change, a shape may reach out of the area.
            flood(&mut pixels[end..], color, level(sum));
        }
    }
}

/// Blends a colour into pixels that are all covered alike.
fn flood(pixels: &mut [Pixel], color: Pixel, level: u32) {
    match level {
        0 => {}
        255 => pixels.fill(color),
        _ => pixels.iter_mut().for_each(|pixel| *pixel = blend(*pixel, color, level)),
    }
}
