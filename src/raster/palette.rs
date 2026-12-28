//! Fits flat pictures into the 256 colours of an indexed image. Nearly every
//! pixel is one theme colour or a blend of two, so this hardly loses
//! anything.

use super::canvas::{blend, Pixel};

/// Room that ramps leave for the few blends of three colours.
const SPARE: usize = 48;
/// Nobody sees the difference between a ramp and one with finer steps.
const FINEST: u8 = 6;
const KNOWN: usize = 1 << 13;
const BLOCK: usize = 32;

#[derive(Clone)]
pub struct Palette {
    /// The colours, in blocks that hold one channel after the other: a layout
    /// that is quick to search. Copies of the first colour fill the last block.
    blocks: Vec<[[u8; BLOCK]; 4]>,
    len: usize,
    /// How many of them, from the first one on, must not shift at all.
    exact: usize,
    limit: usize,
    /// A colour that is further than this from all others gets its own entry.
    pub reach: u8,
    /// True once such a colour found no room.
    full: bool,
    /// Answers so far, in slots that newer answers take over.
    known: Vec<(Pixel, Option<u8>)>,
}

/// The difference between two bytes. Unlike `abs_diff`, this compiles to
/// instructions that work on many bytes at once.
fn gap(a: u8, b: u8) -> u8 {
    a.saturating_sub(b) | b.saturating_sub(a)
}

fn distance(a: Pixel, b: Pixel) -> u8 {
    (0..4).map(|i| gap(a[i], b[i])).max().unwrap_or(0)
}

/// The slot of a colour among the known ones.
fn slot(pixel: Pixel) -> usize {
    (u32::from_le_bytes(pixel).wrapping_mul(0x9e37_79b1) >> 19) as usize
}

impl Palette {
    /// A palette that holds the given colours exactly and has room for more,
    /// up to `limit`. Colours within `reach` of each other share an entry.
    pub fn new(exact: &[Pixel], limit: usize, reach: u8) -> Palette {
        let mut palette = Palette {
            blocks: Vec::new(),
            len: 0,
            exact: 0,
            limit,
            reach: 0,
            full: false,
            known: vec![([0; 4], None); KNOWN],
        };
        for &color in exact {
            palette.find(color);
        }
        (palette.exact, palette.reach) = (palette.len, reach);
        palette
    }

    /// Prepares for the blends of each pair of colours, with an entry every
    /// few steps along the way.
    pub fn with_ramps(exact: &[Pixel], ramps: &[(Pixel, Pixel)], limit: usize) -> Palette {
        let ramps_with = |step: u8| {
            let mut palette = Palette::new(exact, limit, step / 2);
            for &(a, b) in ramps {
                let steps = distance(a, b).div_ceil(step).max(1) as u32;
                let (mut place, mut entry) = (0, palette.find(a));
                for level in 1..255 {
                    let nearest = (level * steps + 127) / 255;
                    if nearest != place {
                        place = nearest;
                        entry = palette.find(blend(a, b, place * 255 / steps));
                    }
                    let pixel = blend(a, b, level);
                    palette.known[slot(pixel)] = (pixel, Some(entry));
                }
                if palette.len > limit - SPARE {
                    return None;
                }
            }
            for &color in exact {
                palette.known[slot(color)] = (color, Some(palette.find(color)));
            }
            Some(palette)
        };
        // The finest steps that leave some room.
        let palette = (FINEST..=255).find_map(ramps_with);
        palette.unwrap_or_else(|| Palette::new(exact, limit, 0))
    }

    /// Lets `fill` look up colours in a copy of this palette. If they do not
    /// fit, it has to start over without the ramps, and with colours that
    /// differ a little more sharing an entry each time.
    pub fn fit(&self, mut fill: impl FnMut(&mut Palette)) -> Palette {
        let mut palette = self.clone();
        fill(&mut palette);
        while palette.full {
            let exact: Vec<Pixel> = self.colors().take(self.exact).collect();
            palette = Palette::new(&exact, self.limit, palette.reach + 1);
            fill(&mut palette);
        }
        palette
    }

    /// Takes over the colours of another palette, and returns the entry that
    /// each of them gets.
    pub fn join(&mut self, others: &[Pixel]) -> [u8; 256] {
        let mut entries = [0; 256];
        for (entry, &color) in entries.iter_mut().zip(others) {
            *entry = self.index(color);
        }
        entries
    }

    /// The colours in the order of their entries.
    pub fn colors(&self) -> impl Iterator<Item = Pixel> + '_ {
        (0..self.len).map(|i| self.color(i as u8))
    }

    fn color(&self, entry: u8) -> Pixel {
        self.blocks[entry as usize / BLOCK].map(|channel| channel[entry as usize % BLOCK])
    }

    /// Finds the entries for a row of pixels.
    pub fn convert(&mut self, pixels: &[Pixel], out: &mut [u8]) {
        const RUN: usize = 8;
        let Some(&first) = pixels.first() else { return };
        let (mut last, mut index) = ([first; RUN], self.index(first));
        let mut pixels = pixels.chunks_exact(RUN);
        let mut out = out.chunks_exact_mut(RUN);
        for (pixels, out) in pixels.by_ref().zip(out.by_ref()) {
            // Most pixels look just like the previous one.
            if pixels.as_flattened() == last.as_flattened() {
                out.fill(index);
                continue;
            }
            for (&pixel, out) in pixels.iter().zip(out) {
                if pixel != last[0] {
                    last = [pixel; RUN];
                    index = self.index(pixel);
                }
                *out = index;
            }
        }
        for (&pixel, out) in pixels.remainder().iter().zip(out.into_remainder()) {
            *out = self.index(pixel);
        }
    }

    /// The entry for a colour.
    fn index(&mut self, pixel: Pixel) -> u8 {
        let slot = slot(pixel);
        match self.known[slot] {
            (known, Some(index)) if known == pixel => index,
            _ => {
                let index = self.find(pixel);
                self.known[slot] = (pixel, Some(index));
                index
            }
        }
    }

    /// The entry closest to a colour, which may be a new one.
    fn find(&mut self, pixel: Pixel) -> u8 {
        let (mut closest, mut least) = (0, 255);
        for (i, block) in self.blocks.iter().enumerate() {
            let mut gaps = [0; BLOCK];
            for (channel, value) in block.iter().zip(pixel) {
                for (most, &other) in gaps.iter_mut().zip(channel) {
                    *most = gap(other, value).max(*most);
                }
            }
            let here = gaps.iter().fold(255, |a: u8, &b| a.min(b));
            if here < least {
                let place = gaps.iter().position(|&gap| gap == here).unwrap_or(0);
                (closest, least) = ((i * BLOCK + place) as u8, here);
            }
        }
        if least <= self.reach && self.len > 0 {
            return closest;
        }
        if self.len == self.limit {
            self.full = true;
            return closest;
        }
        if self.len % BLOCK == 0 {
            let first = self.colors().next().unwrap_or(pixel);
            self.blocks.push(first.map(|value| [value; BLOCK]));
        }
        for (channel, value) in self.blocks[self.len / BLOCK].iter_mut().zip(pixel) {
            channel[self.len % BLOCK] = value;
        }
        self.len += 1;
        (self.len - 1) as u8
    }
}
