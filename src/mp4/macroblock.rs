//! The two halves of a macroblock, luma and chroma, and what they cost.

use super::bits::{block, Counter, CHROMA_DC};
use super::picture::NONE;
use super::predict::{cut, error, paste, Square};
use super::transform::{
    average, chroma_averages, forward, inverse, luma_averages, quantise, restore, shift, Coefs,
};

/// The squared error that is worth one bit.
pub const LAMBDA: u32 = 4;
/// A cost at which there is no point in looking for something cheaper.
pub const CHEAP: u32 = 40 * LAMBDA;

/// Column and row of each 4x4 block in coding order.
#[rustfmt::skip]
pub const BLOCKS: [(usize, usize); 16] = [
    (0, 0), (1, 0), (0, 1), (1, 1), (2, 0), (3, 0), (2, 1), (3, 1),
    (0, 2), (1, 2), (0, 3), (1, 3), (2, 2), (3, 2), (2, 3), (3, 3),
];

/// How many coefficients to expect in a block, judged by its neighbours to
/// the left and on top. Both indices count from the border.
pub fn expect<const M: usize>(counts: &Square<M>, x: usize, y: usize) -> u8 {
    match (counts[y][x - 1], counts[y - 1][x]) {
        (NONE, NONE) => 0,
        (NONE, n) | (n, NONE) => n,
        (a, b) => (a + b).div_ceil(2),
    }
}

fn count(coefs: &[i16]) -> u8 {
    coefs.iter().filter(|&&c| c != 0).count() as u8
}

fn block_bits(coefs: &[i16], context: u8) -> u32 {
    let mut bits = Counter::default();
    block(&mut bits, coefs, context);
    bits.0
}

/// How the luma pixels of a macroblock are guessed.
#[derive(Clone, Copy, PartialEq)]
pub enum Guess {
    /// The same place in the last picture (0) or the last key picture (1).
    Inter(u8),
    /// One mode for all pixels.
    Whole(u8),
    /// One mode per 4x4 block, in coding order.
    Blocks([u8; 16]),
}

/// The luma half of a coded macroblock.
#[derive(Clone)]
pub struct Luma {
    pub guess: Guess,
    /// The averages of all blocks, if one mode guesses the whole.
    pub averages: Coefs,
    pub coefs: [Coefs; 16],
    /// Coefficients per block, with a border.
    pub counts: Square<5>,
    /// The pixels as decoded.
    pub pixels: Square<16>,
    /// Squared error plus the worth of all coefficient bits.
    pub cost: u32,
}

impl Luma {
    /// Starts from the guess, without any coefficients.
    pub fn new(guess: Guess, pixels: &Square<16>, counts: &Square<5>) -> Luma {
        let (averages, coefs) = ([0; 16], [[0; 16]; 16]);
        Luma { guess, averages, coefs, counts: *counts, pixels: *pixels, cost: 0 }
    }

    /// Sets block `i`.
    pub fn put(&mut self, i: usize, coefs: Coefs, pixels: &Square<4>) {
        let (x, y) = BLOCKS[i];
        self.coefs[i] = coefs;
        self.counts[y + 1][x + 1] = count(&coefs);
        paste(&mut self.pixels, 4 * x, 4 * y, pixels);
    }

    /// The context of block `i`.
    pub fn near(&self, i: usize) -> u8 {
        let (x, y) = BLOCKS[i];
        expect(&self.counts, x + 1, y + 1)
    }

    /// One bit for each 8x8 quarter that has coefficients.
    pub fn pattern(&self) -> u8 {
        let mut pattern = 0;
        for (i, (x, y)) in BLOCKS.into_iter().enumerate() {
            pattern |= u8::from(self.counts[y + 1][x + 1] > 0) << (i / 4);
        }
        pattern
    }

    /// Codes all blocks as a difference to another picture. Gives up once the
    /// cost reaches `limit`.
    pub fn inter(
        source: &Square<16>,
        guess: &Square<16>,
        from: u8,
        counts: &Square<5>,
        limit: u32,
    ) -> Option<Luma> {
        let mut out = Luma::new(Guess::Inter(from), guess, counts);
        for (i, (x, y)) in BLOCKS.into_iter().enumerate() {
            let (source, guess) = (cut(source, 4 * x, 4 * y), cut(guess, 4 * x, 4 * y));
            let (cost, coefs, pixels) = code_block(&source, &guess, out.near(i));
            out.cost += cost;
            if out.cost >= limit {
                return None;
            }
            out.put(i, coefs, &pixels);
        }
        Some(out)
    }

    /// Codes all blocks with one mode, but only their averages. That is made
    /// for flat areas; where there are lines, a mode per block does better.
    pub fn whole(source: &Square<16>, guess: &Square<16>, mode: u8, counts: &Square<5>) -> Luma {
        let mut out = Luma::new(Guess::Whole(mode), guess, counts);
        out.cost = error(source, guess) + LAMBDA * block_bits(&[0; 16], out.near(0));
        if out.cost > 8 * LAMBDA {
            let mut averages = [0; 16];
            for (x, y) in BLOCKS {
                averages[4 * y + x] =
                    average(&cut(source, 4 * x, 4 * y), &cut(guess, 4 * x, 4 * y));
            }
            let (coefs, averages) = luma_averages(averages);
            for (x, y) in BLOCKS {
                let guess = cut(guess, 4 * x, 4 * y);
                paste(&mut out.pixels, 4 * x, 4 * y, &shift(averages[4 * y + x], &guess));
            }
            out.averages = coefs;
            out.cost = error(source, &out.pixels) + LAMBDA * block_bits(&coefs, out.near(0));
        }
        out
    }
}

/// Codes a 4x4 block, or leaves the guess alone if that is cheaper. Returns
/// the cost, the coefficients and the decoded pixels.
pub fn code_block(source: &Square<4>, guess: &Square<4>, near: u8) -> (u32, Coefs, Square<4>) {
    let nothing = [0; 16];
    let plain = error(source, guess) + LAMBDA * block_bits(&nothing, near);
    if plain > 4 * LAMBDA {
        let coefs = quantise(&forward(source, guess), true);
        if count(&coefs) > 0 {
            let pixels = inverse(&restore(&coefs), guess);
            let cost = error(source, &pixels) + LAMBDA * block_bits(&coefs, near);
            if cost < plain {
                return (cost, coefs, pixels);
            }
        }
    }
    (plain, nothing, *guess)
}

/// The chroma half of a coded macroblock.
#[derive(Clone)]
pub struct Chroma {
    pub mode: u8,
    pub averages: [[i16; 4]; 2],
    pub coefs: [[Coefs; 4]; 2],
    pub counts: [Square<3>; 2],
    pub pixels: [Square<8>; 2],
    /// 0: no coefficients, 1: averages only, 2: everything.
    pub pattern: u8,
    pub cost: u32,
}

impl Chroma {
    /// Codes both planes as a difference to a guess.
    pub fn code(
        source: &[Square<8>; 2],
        guess: &[Square<8>; 2],
        mode: u8,
        counts: &[Square<3>; 2],
    ) -> Chroma {
        let mut best = Chroma {
            mode,
            averages: [[0; 4]; 2],
            coefs: [[[0; 16]; 4]; 2],
            counts: *counts,
            pixels: *guess,
            pattern: 0,
            cost: chroma_error(source, guess),
        };
        if best.cost <= 4 * LAMBDA {
            return best;
        }

        let place = |i: usize| (4 * (i % 2), 4 * (i / 2));
        let guesses = [0, 1].map(|p| [0, 1, 2, 3].map(|i| cut(&guess[p], place(i).0, place(i).1)));
        let blocks = [0, 1].map(|p| {
            [0, 1, 2, 3].map(|i| forward(&cut(&source[p], place(i).0, place(i).1), &guesses[p][i]))
        });
        let averages = blocks.map(|plane| chroma_averages(plane.map(|t| t[0])));
        let details = blocks.map(|plane| plane.map(|block| quantise(&block, false)));
        let most = if details == [[[0; 16]; 4]; 2] { 1 } else { 2 };
        let empty = best.clone();
        for pattern in 1..=most {
            let mut out = Chroma { pattern, averages: averages.map(|a| a.0), ..empty.clone() };
            let mut bits = 0;
            for p in 0..2 {
                bits += block_bits(&out.averages[p], CHROMA_DC);
                for i in 0..4 {
                    let (x, y) = place(i);
                    let mut coefs = [0; 16];
                    if pattern == 2 {
                        coefs = details[p][i];
                        bits +=
                            block_bits(&coefs[1..], expect(&out.counts[p], x / 4 + 1, y / 4 + 1));
                    }
                    let mut t = restore(&coefs);
                    t[0] = averages[p].1[i];
                    out.coefs[p][i] = coefs;
                    out.counts[p][y / 4 + 1][x / 4 + 1] = count(&coefs);
                    paste(&mut out.pixels[p], x, y, &inverse(&t, &guesses[p][i]));
                }
            }
            out.cost = chroma_error(source, &out.pixels) + LAMBDA * bits;
            if out.cost < best.cost {
                best = out;
            }
        }
        best
    }
}

/// The squared error of both planes. Each pixel counts four times because it
/// colours four; with less, thin lines lose their tint.
pub fn chroma_error(a: &[Square<8>; 2], b: &[Square<8>; 2]) -> u32 {
    4 * (error(&a[0], &b[0]) + error(&a[1], &b[1]))
}
