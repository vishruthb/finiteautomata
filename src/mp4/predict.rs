//! Intra prediction: guesses a square of pixels from the ones around it.

/// `N` rows of `N` pixels.
pub type Square<const N: usize> = [[u8; N]; N];

/// The `N` by `N` part of a square at (`x`, `y`).
pub fn cut<const M: usize, const N: usize>(from: &Square<M>, x: usize, y: usize) -> Square<N> {
    std::array::from_fn(|i| from[y + i][x..x + N].try_into().unwrap())
}

/// Puts a part back.
pub fn paste<const M: usize, const N: usize>(
    to: &mut Square<M>,
    x: usize,
    y: usize,
    part: &Square<N>,
) {
    to[y..].iter_mut().zip(part).for_each(|(row, new)| row[x..x + N].copy_from_slice(new));
}

/// The sum of squared differences.
pub fn error<const N: usize>(a: &Square<N>, b: &Square<N>) -> u32 {
    let pairs = a.as_flattened().iter().zip(b.as_flattened());
    pairs.map(|(&a, &b)| (i32::from(a) - i32::from(b)).pow(2) as u32).sum()
}

/// The decoded pixels around a square.
#[derive(Clone, Copy)]
pub struct Edges<const N: usize> {
    pub left: Option<[u8; N]>,
    pub top: Option<[u8; N]>,
    pub corner: u8,
}

fn sum(pixels: &[u8]) -> u32 {
    pixels.iter().map(|&p| u32::from(p)).sum()
}

/// The pixels that `left` and `top` have between them, on average.
fn mean(left: Option<&[u8]>, top: Option<&[u8]>) -> u8 {
    match (left, top) {
        (Some(a), Some(b)) => ((sum(a) + sum(b) + a.len() as u32) / (2 * a.len() as u32)) as u8,
        (Some(a), None) | (None, Some(a)) => ((sum(a) + a.len() as u32 / 2) / a.len() as u32) as u8,
        (None, None) => 128,
    }
}

impl<const N: usize> Edges<N> {
    pub fn vertical(&self) -> Option<Square<N>> {
        Some([self.top?; N])
    }

    pub fn horizontal(&self) -> Option<Square<N>> {
        Some(self.left?.map(|p| [p; N]))
    }

    /// One average for the whole square.
    pub fn flat(&self) -> Square<N> {
        let slice = <[u8; N]>::as_slice;
        [[mean(self.left.as_ref().map(slice), self.top.as_ref().map(slice)); N]; N]
    }

    /// A slope fitted to both edges. `gain` and `shift` scale the slope as
    /// the standard asks for each block size.
    fn plane(&self, gain: i32, shift: u32) -> Option<Square<N>> {
        let (left, top) = (self.left?, self.top?);
        let half = N / 2;
        let slope = |edge: &[u8; N]| {
            let sum: i32 = (0..half)
                .map(|i| {
                    let low = if i + 1 == half { self.corner } else { edge[half - 2 - i] };
                    (i as i32 + 1) * (i32::from(edge[half + i]) - i32::from(low))
                })
                .sum();
            (gain * sum + (1 << (shift - 1))) >> shift
        };
        let (b, c) = (slope(&top), slope(&left));
        let start = 16 * (i32::from(left[N - 1]) + i32::from(top[N - 1])) + 16;
        let middle = half as i32 - 1;
        Some(square(|x, y| {
            let value = start + b * (x as i32 - middle) + c * (y as i32 - middle);
            (value >> 5).clamp(0, 255) as u8
        }))
    }
}

/// The four guesses for 16x16 luma pixels, in the order of their mode numbers.
pub fn luma16(edges: &Edges<16>) -> [Option<Square<16>>; 4] {
    [edges.vertical(), edges.horizontal(), Some(edges.flat()), edges.plane(5, 6)]
}

/// The four guesses for 8x8 chroma pixels, in the order of their mode numbers.
pub fn chroma8(edges: &Edges<8>) -> [Option<Square<8>>; 4] {
    // Every quarter has its own average, from the edges that touch it. The
    // two quarters off the diagonal prefer the edge they lie closest to.
    let mut flat = [[0; 8]; 8];
    for (y, x) in [(0, 0), (0, 4), (4, 0), (4, 4)] {
        let mut left = edges.left.as_ref().map(|l| &l[y..y + 4]);
        let mut top = edges.top.as_ref().map(|t| &t[x..x + 4]);
        if x > y && top.is_some() {
            left = None;
        } else if y > x && left.is_some() {
            top = None;
        }
        let value = mean(left, top);
        flat[y..y + 4].iter_mut().for_each(|row| row[x..x + 4].fill(value));
    }
    [Some(flat), edges.horizontal(), edges.vertical(), edges.plane(34, 6)]
}

fn square<const N: usize>(pixel: impl Fn(usize, usize) -> u8) -> Square<N> {
    std::array::from_fn(|y| std::array::from_fn(|x| pixel(x, y)))
}

/// The pixels around a 4x4 block as one line: up the left side, over the
/// corner, then along the top and on to the right.
#[derive(Clone, Copy)]
pub struct Line {
    pub pixels: [u8; 13],
    pub left: bool,
    pub top: bool,
}

/// Where averages of two and of three neighbours start among the samples that
/// a line offers. Its own pixels come first.
const TWO: usize = 13;
const THREE: usize = 26;
/// Which sample each of the nine 4x4 modes puts where. Mode 2 has one average
/// for the whole block instead.
const PLACES: [[u8; 16]; 9] = {
    let mut places = [[0; 16]; 9];
    let mut i = 0;
    while i < 9 * 16 {
        places[i / 16][i % 16] = place(i / 16, i % 4, i / 4 % 4) as u8;
        i += 1;
    }
    places
};

const fn place(mode: usize, x: usize, y: usize) -> usize {
    match mode {
        0 => 5 + x,
        1 => 3 - y,
        3 => THREE + 6 + x + y,
        4 => THREE + 4 + x - y,
        5 => match 2 * x + 8 - y {
            0..=6 => THREE + 5 - y,
            z if z % 2 == 0 => TWO + 4 + x - (y >> 1),
            _ => THREE + 4 + x - (y >> 1),
        },
        6 => match 2 * y + 8 - x {
            0..=6 => THREE + 3 + x,
            z if z % 2 == 0 => TWO + 3 + (x >> 1) - y,
            _ => THREE + 4 + (x >> 1) - y,
        },
        7 if y % 2 == 0 => TWO + 5 + x + (y >> 1),
        7 => THREE + 6 + x + (y >> 1),
        8 => match x + 2 * y {
            z @ (0 | 2 | 4) => TWO + 2 - z / 2,
            z @ (1 | 3 | 5) => THREE + 2 - z / 2,
            _ => 0,
        },
        _ => 0,
    }
}

impl Line {
    /// The pixels, then all averages of neighbours. The line repeats its
    /// pixels at both ends.
    pub fn samples(&self) -> [u8; 39] {
        let e = &self.pixels;
        let mut out = [0; 39];
        for i in 0..13 {
            let [a, b, c] = [e[i.max(1) - 1], e[i], e[i.min(11) + 1]].map(u32::from);
            out[i] = e[i];
            out[TWO + i] = ((b + c + 1) >> 1) as u8;
            out[THREE + i] = ((a + 2 * b + c + 2) >> 2) as u8;
        }
        out
    }

    /// Whether the pixels exist that a mode needs.
    pub fn allows(&self, mode: u8) -> bool {
        match mode {
            0 | 3 | 7 => self.top,
            1 | 8 => self.left,
            2 => true,
            _ => self.left && self.top,
        }
    }

    /// The guess of one of the nine 4x4 modes.
    pub fn guess(&self, samples: &[u8; 39], mode: u8) -> Square<4> {
        if mode == 2 {
            let (left, top) = (&self.pixels[..4], &self.pixels[5..9]);
            return [[mean(self.left.then_some(left), self.top.then_some(top)); 4]; 4];
        }
        let places = &PLACES[usize::from(mode)];
        square(|x, y| samples[usize::from(places[4 * y + x])])
    }
}
