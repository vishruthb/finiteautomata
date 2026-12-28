//! A small H.264 encoder for flat drawings.
//!
//! Every picture is one slice. A macroblock that did not change costs next to
//! nothing. Any other one tries a few ways to code itself and keeps the
//! cheapest: as a difference to the same place in the last picture or the
//! last key picture, or on its own, guessed from the pixels around it.
//! Drawings change in place far more than they move, so nothing ever looks
//! for motion.

use std::sync::Arc;

use super::bits::{block, Bits, Counter, Sink, CHROMA_DC};
use super::macroblock::{
    chroma_error, code_block, expect, Chroma, Guess, Luma, BLOCKS, CHEAP, LAMBDA,
};
use super::picture::{Grid, Picture, Pixels, NONE};
use super::predict::{chroma8, cut, error, luma16, Edges, Line, Square};

/// The most bits a macroblock may take. Raw pixels always fit, and take over
/// where everything else would cost more.
const MOST: u32 = 3200;
/// The 4x4 mode that stands in for blocks without one.
const FLAT: u8 = 2;
/// Blocks whose upper right neighbour is not decoded in time.
const NO_RIGHT: u16 = 1 << 3 | 1 << 7 | 1 << 11 | 1 << 13 | 1 << 15;

/// Code numbers of the patterns that tell which parts have coefficients, for
/// macroblocks guessed from their surroundings and from other pictures.
#[rustfmt::skip]
const INTRA_CODES: [u8; 48] = invert([
    47, 31, 15, 0, 23, 27, 29, 30, 7, 11, 13, 14, 39, 43, 45, 46, 16, 3, 5, 10, 12, 19, 21, 26,
    28, 35, 37, 42, 44, 1, 2, 4, 8, 17, 18, 20, 24, 6, 9, 22, 25, 32, 33, 34, 36, 40, 38, 41,
]);
#[rustfmt::skip]
const INTER_CODES: [u8; 48] = invert([
    0, 16, 1, 2, 4, 8, 32, 3, 5, 10, 12, 15, 47, 7, 11, 13, 14, 6, 9, 31, 35, 37, 42, 44,
    33, 34, 36, 40, 39, 43, 45, 46, 17, 18, 20, 24, 19, 21, 26, 28, 23, 27, 29, 30, 22, 25, 38, 41,
]);

const fn invert(patterns: [u8; 48]) -> [u8; 48] {
    let mut out = [0; 48];
    let mut i = 0;
    while i < 48 {
        out[patterns[i] as usize] = i as u8;
        i += 1;
    }
    out
}

/// Fills in the number of a coded picture, counted from the key picture on.
/// It is not known while other threads still code earlier pictures. The
/// eight bits follow the first seven of the slice.
pub fn set_number(unit: &mut [u8], number: u32) {
    let bits = (number as u8 as u16) << 1;
    unit[1] |= (bits >> 8) as u8;
    unit[2] |= bits as u8;
}

/// The 4x4 mode to expect in a block, judged by its neighbours to the left and
/// on top.
fn expect_mode(modes: &Square<5>, x: usize, y: usize) -> u8 {
    match (modes[y][x - 1], modes[y - 1][x]) {
        (NONE, _) | (_, NONE) => FLAT,
        (a, b) => a.min(b),
    }
}

/// A macroblock, ready to be written. Only one exists at a time, so its size
/// does no harm.
#[allow(clippy::large_enum_variant)]
enum Coded {
    /// The pixels of the source as they are.
    Raw,
    Parts(Luma, Chroma),
}

/// Encodes pictures one by one.
#[derive(Clone)]
pub struct Coder {
    columns: usize,
    rows: usize,
    /// What the pictures should look like, and what a decoder makes of them.
    source: Picture,
    decoded: Picture,
    /// The key picture as decoded.
    key: Arc<Picture>,
    /// Coefficients and 4x4 modes of the blocks in the current picture.
    luma_counts: Grid<5>,
    chroma_counts: [Grid<3>; 2],
    modes: Grid<5>,
    /// Pictures that this coder can refer to: none before the key picture,
    /// one right after it.
    references: u32,
    chapter: u32,
}

impl Coder {
    /// Starts a chapter with a size in macroblocks.
    pub fn new(columns: usize, rows: usize, chapter: u32) -> Coder {
        let blank = Picture::new(columns, rows);
        Coder {
            columns,
            rows,
            source: blank.clone(),
            decoded: blank.clone(),
            key: Arc::new(blank),
            luma_counts: Grid::new(columns, rows),
            chroma_counts: [Grid::new(columns, rows), Grid::new(columns, rows)],
            modes: Grid::new(columns, rows),
            references: 0,
            chapter,
        }
    }

    /// Sets one macroblock of the picture that comes next, and tells whether
    /// that changes it.
    pub fn set(&mut self, x: usize, y: usize, pixels: &Pixels) -> bool {
        let changes = self.source.get(x, y) != *pixels;
        if changes {
            self.source.set(x, y, pixels);
        }
        changes
    }

    /// The last picture as a decoder rebuilds it.
    #[cfg(test)]
    pub fn decoded(&self) -> &Picture {
        &self.decoded
    }

    /// Codes the next picture as one NAL unit, and tells whether it is a key
    /// picture. Only macroblocks marked in `changed` may differ from the
    /// previous picture. The key picture ignores the marks and stands on its
    /// own.
    pub fn encode(&mut self, changed: &[bool]) -> (bool, Vec<u8>) {
        self.luma_counts.clear(0);
        self.chroma_counts.iter_mut().for_each(|counts| counts.clear(0));
        self.modes.clear(FLAT);
        let key = self.references == 0;
        let mut bits = Bits::default();
        self.write_start(&mut bits);

        let mut skipped = 0;
        for y in 0..self.rows {
            for x in 0..self.columns {
                let look = key || changed[y * self.columns + x];
                let Some(coded) = look.then(|| self.choose(x, y)).flatten() else {
                    skipped += 1;
                    continue;
                };
                if !key {
                    bits.ue(std::mem::take(&mut skipped));
                }
                self.write(&mut bits, x, y, &coded);
                self.keep(x, y, &coded);
            }
        }
        if skipped > 0 {
            bits.ue(skipped);
        }
        if key {
            self.key = Arc::new(self.decoded.clone());
        }
        self.references = 2.min(self.references + 1);
        let mut unit = Vec::new();
        bits.finish(if key { 0x65 } else { 0x61 }, &mut unit);
        (key, unit)
    }

    /// Finds the cheapest way to code a macroblock, which is `None` if it may
    /// look like the last picture.
    fn choose(&self, x: usize, y: usize) -> Option<Coded> {
        let source = self.source.get(x, y);
        let counts = self.luma_counts.get(x, y);
        let chroma_counts = [0, 1].map(|p| self.chroma_counts[p].get(x, y));

        let mut best = (LAMBDA * MOST, Some(Coded::Raw));
        let consider = |best: &mut (u32, Option<Coded>), luma: Luma, chroma: &Chroma| {
            let skip = luma.guess == Guess::Inter(0) && luma.pattern() | chroma.pattern == 0;
            let mut bits = Counter::default();
            if !skip {
                self.write_header(&mut bits, x, y, &luma, chroma);
            }
            let cost = luma.cost + chroma.cost + LAMBDA * bits.0;
            if cost < best.0 {
                *best = (cost, (!skip).then(|| Coded::Parts(luma, chroma.clone())));
            }
        };

        // From another picture. If both look the same here, one is enough.
        let others = [&self.decoded, &*self.key].map(|picture| picture.get(x, y));
        let count = if others[0] == others[1] { 1 } else { 2 };
        for (from, guess) in others.iter().enumerate().take(count.min(self.references as usize)) {
            if let Some(luma) = Luma::inter(&source.luma, &guess.luma, from as u8, &counts, best.0)
            {
                let chroma = Chroma::code(&source.chroma, &guess.chroma, 0, &chroma_counts);
                consider(&mut best, luma, &chroma);
            }
            if best.0 <= CHEAP {
                return best.1;
            }
        }

        // From the pixels around it. The closest guess of each kind wins.
        let [first, second] = [0, 1].map(|p| chroma8(&self.decoded.chroma[p].edges(x * 8, y * 8)));
        let (_, mode, guess) = first
            .into_iter()
            .zip(second)
            .enumerate()
            .filter_map(|(mode, (a, b))| {
                let guess = [a?, b?];
                Some((chroma_error(&source.chroma, &guess), mode, guess))
            })
            .min_by_key(|guess| guess.0)
            .expect("one mode needs no neighbours");
        let chroma = Chroma::code(&source.chroma, &guess, mode as u8, &chroma_counts);
        if chroma.cost >= best.0 {
            return best.1;
        }
        let (_, mode, guess) = luma16(&self.decoded.luma.edges(x * 16, y * 16))
            .into_iter()
            .enumerate()
            .filter_map(|(mode, guess)| Some((error(&source.luma, &guess?), mode, guess?)))
            .min_by_key(|guess| guess.0)
            .expect("one mode needs no neighbours");
        consider(&mut best, Luma::whole(&source.luma, &guess, mode as u8, &counts), &chroma);
        if best.0 <= CHEAP {
            return best.1;
        }
        let limit = best.0.saturating_sub(chroma.cost);
        if let Some(luma) = self.blockwise(x, y, &source.luma, &counts, limit) {
            consider(&mut best, luma, &chroma);
        }
        best.1
    }

    /// Codes luma as 4x4 blocks that each have a mode of their own. Gives up
    /// once the cost reaches `limit`.
    fn blockwise(
        &self,
        x: usize,
        y: usize,
        source: &Square<16>,
        counts: &Square<5>,
        limit: u32,
    ) -> Option<Luma> {
        // The decoded pixels with a border: one on the left, one row on top,
        // and four more to the upper right.
        const S: usize = 21;
        let plane = &self.decoded.luma;
        let edges: Edges<16> = plane.edges(x * 16, y * 16);
        let right = y > 0 && x + 1 < self.columns;
        let mut canvas = [0; S * 17];
        canvas[0] = edges.corner;
        if let Some(top) = edges.top {
            canvas[1..17].copy_from_slice(&top);
        }
        if right {
            let at = (y * 16 - 1) * plane.stride + x * 16 + 16;
            canvas[17..S].copy_from_slice(&plane.pixels[at..at + 4]);
        }
        if let Some(left) = edges.left {
            (0..16).for_each(|i| canvas[S * (i + 1)] = left[i]);
        }

        let mut chosen = [0; 16];
        let mut modes = self.modes.get(x, y);
        let mut out = Luma::new(Guess::Blocks(chosen), source, counts);
        for (i, (x, y)) in BLOCKS.into_iter().enumerate() {
            let at = S * (4 * y + 1) + 4 * x + 1;
            let above = at - S;
            let mut line = Line {
                pixels: [canvas[above + 3]; 13],
                left: x > 0 || edges.left.is_some(),
                top: y > 0 || edges.top.is_some(),
            };
            (0..4).for_each(|j| line.pixels[j] = canvas[at + S * (3 - j) - 1]);
            let known = NO_RIGHT >> i & 1 == 0 && (y > 0 || x < 3 || right);
            let end = if known { 13 } else { 9 };
            line.pixels[4..end].copy_from_slice(&canvas[above - 1..above + end - 5]);

            // The mode that comes closest wins.
            let expected = expect_mode(&modes, x + 1, y + 1);
            let price = |mode: u8| LAMBDA * if mode == expected { 1 } else { 4 };
            let target = cut(source, 4 * x, 4 * y);
            let samples = line.samples();
            let (_, mode, guess) = (0..9)
                .filter(|&mode| line.allows(mode))
                .map(|mode| (mode, line.guess(&samples, mode)))
                .map(|(mode, guess)| (error(&target, &guess) + price(mode), mode, guess))
                .min_by_key(|guess| guess.0)
                .expect("one mode needs no neighbours");
            let (cost, coefs, pixels) = code_block(&target, &guess, out.near(i));

            out.cost += cost;
            if out.cost >= limit {
                return None;
            }
            out.put(i, coefs, &pixels);
            chosen[i] = mode;
            modes[y + 1][x + 1] = mode;
            for (j, row) in pixels.iter().enumerate() {
                canvas[at + S * j..][..4].copy_from_slice(row);
            }
        }
        out.guess = Guess::Blocks(chosen);
        Some(out)
    }

    /// Writes what comes before the first macroblock.
    fn write_start(&self, out: &mut Bits) {
        out.ue(0);
        out.ue(if self.references == 0 { 7 } else { 5 });
        out.ue(0);
        out.put(0, 8); // see `set_number`
        match self.references {
            0 => {
                // Neighbouring key pictures must have different numbers.
                out.ue(self.chapter % 2);
                // Forget all other pictures, and keep this one until the next
                // key picture.
                out.put(0b01, 2);
            }
            1 => {
                // Refer to one picture only, which is the one that was kept.
                out.put(1, 1);
                out.ue(0);
                out.put(1, 1);
                [2, 0, 3].iter().for_each(|&v| out.ue(v));
                out.put(0, 1);
            }
            _ => out.put(0b000, 3),
        }
        out.se(0);
        // Do not smooth block edges, which would blur thin lines.
        out.ue(1);
    }

    /// Writes how a macroblock is guessed and which parts follow.
    fn write_header(&self, out: &mut impl Sink, x: usize, y: usize, luma: &Luma, chroma: &Chroma) {
        let pattern = luma.pattern() | chroma.pattern << 4;
        // Intra types come after the five inter types, if there are any.
        let intra = if self.references == 0 { 0 } else { 5 };
        match luma.guess {
            Guess::Inter(from) => {
                out.ue(0);
                if self.references > 1 {
                    out.put(u32::from(from == 0), 1);
                }
                out.se(0); // no motion
                out.se(0);
                out.ue(INTER_CODES[usize::from(pattern)].into());
            }
            Guess::Whole(mode) => {
                out.ue(intra + 1 + u32::from(mode) + 4 * u32::from(chroma.pattern));
                out.ue(chroma.mode.into());
            }
            Guess::Blocks(chosen) => {
                out.ue(intra);
                let mut modes = self.modes.get(x, y);
                for (mode, (x, y)) in chosen.into_iter().zip(BLOCKS) {
                    let expected = expect_mode(&modes, x + 1, y + 1);
                    if mode == expected {
                        out.put(1, 1);
                    } else {
                        out.put(u32::from(mode - u8::from(mode > expected)), 4);
                    }
                    modes[y + 1][x + 1] = mode;
                }
                out.ue(chroma.mode.into());
                out.ue(INTRA_CODES[usize::from(pattern)].into());
            }
        }
        if pattern > 0 || matches!(luma.guess, Guess::Whole(_)) {
            out.se(0); // the quantiser stays the same
        }
    }

    fn write(&self, out: &mut Bits, x: usize, y: usize, coded: &Coded) {
        let (luma, chroma) = match coded {
            Coded::Raw => {
                let source = self.source.get(x, y);
                out.ue(if self.references == 0 { 25 } else { 30 });
                out.bytes(source.luma.as_flattened());
                return source.chroma.iter().for_each(|plane| out.bytes(plane.as_flattened()));
            }
            Coded::Parts(luma, chroma) => (luma, chroma),
        };
        self.write_header(out, x, y, luma, chroma);
        if matches!(luma.guess, Guess::Whole(_)) {
            block(out, &luma.averages, luma.near(0));
        }
        let pattern = luma.pattern();
        for (i, coefs) in luma.coefs.iter().enumerate() {
            if pattern >> (i / 4) & 1 > 0 {
                block(out, coefs, luma.near(i));
            }
        }
        if chroma.pattern > 0 {
            chroma.averages.iter().for_each(|averages| block(out, averages, CHROMA_DC));
        }
        if chroma.pattern > 1 {
            for (coefs, counts) in chroma.coefs.iter().zip(&chroma.counts) {
                for (i, coefs) in coefs.iter().enumerate() {
                    block(out, &coefs[1..], expect(counts, i % 2 + 1, i / 2 + 1));
                }
            }
        }
    }

    /// Remembers a coded macroblock for the ones that come after it.
    fn keep(&mut self, x: usize, y: usize, coded: &Coded) {
        match coded {
            Coded::Raw => {
                self.decoded.set(x, y, &self.source.get(x, y));
                self.luma_counts.set(x, y, &[[16; 5]; 5]);
                self.chroma_counts.iter_mut().for_each(|counts| counts.set(x, y, &[[16; 3]; 3]));
            }
            Coded::Parts(luma, chroma) => {
                self.decoded.set(x, y, &Pixels { luma: luma.pixels, chroma: chroma.pixels });
                self.luma_counts.set(x, y, &luma.counts);
                for (grid, counts) in self.chroma_counts.iter_mut().zip(&chroma.counts) {
                    grid.set(x, y, counts);
                }
                if let Guess::Blocks(chosen) = luma.guess {
                    let mut modes = [[0; 5]; 5];
                    for (mode, (x, y)) in chosen.into_iter().zip(BLOCKS) {
                        modes[y + 1][x + 1] = mode;
                    }
                    self.modes.set(x, y, &modes);
                }
            }
        }
    }
}
