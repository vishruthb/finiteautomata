//! The 4x4 transform and the quantiser, in the exact integer arithmetic that
//! every decoder uses.

use super::predict::Square;

/// The quantiser: smaller is finer, and the step doubles every 6. It never
/// changes within a video. Below 12, levels can outgrow their codes; above
/// 29, chroma would need a scale of its own.
pub const QP: i32 = 18;
const _: () = assert!(QP >= 12 && QP < 30);

/// Quantised coefficients in scan order, from low to high frequency.
pub type Coefs = [i16; 16];
/// Coefficients in raster order, before quantising or after restoring.
pub type Block = [i32; 16];

/// Position in raster order of each coefficient in scan order.
const ZIGZAG: [usize; 16] = [0, 1, 4, 8, 5, 2, 3, 6, 9, 12, 13, 10, 7, 11, 14, 15];

const SHIFT: i32 = QP / 6;
/// Scales for corners, centres and the rest, by `QP % 6`.
const DOWN: Block = by_position(
    [
        [13107, 5243, 8066],
        [11916, 4660, 7490],
        [10082, 4194, 6554],
        [9362, 3647, 5825],
        [8192, 3355, 5243],
        [7282, 2893, 4559],
    ][QP as usize % 6],
);
const UP: Block = by_position(
    [[10, 16, 13], [11, 18, 14], [13, 20, 16], [14, 23, 18], [16, 25, 20], [18, 29, 23]]
        [QP as usize % 6],
);

const fn by_position([corner, centre, rest]: [i32; 3]) -> Block {
    let mut out = [rest; 16];
    let mut i = 0;
    while i < 4 {
        // Rows and columns 0 and 2, then 1 and 3.
        out[i / 2 * 8 + i % 2 * 2] = corner;
        out[i / 2 * 8 + i % 2 * 2 + 5] = centre;
        i += 1;
    }
    out
}

/// Transforms the difference between `source` and `guess`.
pub fn forward(source: &Square<4>, guess: &Square<4>) -> Block {
    let mut t = [0; 16];
    for (t, (s, g)) in t.chunks_exact_mut(4).zip(source.iter().zip(guess)) {
        let [p, q, r, s]: [i32; 4] = std::array::from_fn(|i| i32::from(s[i]) - i32::from(g[i]));
        let (a, b, c, d) = (p + s, q + r, q - r, p - s);
        t.copy_from_slice(&[a + b, 2 * d + c, a - b, d - 2 * c]);
    }
    for i in 0..4 {
        let (p, q, r, s) = (t[i], t[4 + i], t[8 + i], t[12 + i]);
        let (a, b, c, d) = (p + s, q + r, q - r, p - s);
        (t[i], t[4 + i], t[8 + i], t[12 + i]) = (a + b, 2 * d + c, a - b, d - 2 * c);
    }
    t
}

/// The first number of `forward`: the sum of all differences.
pub fn average(source: &Square<4>, guess: &Square<4>) -> i32 {
    let pairs = source.as_flattened().iter().zip(guess.as_flattened());
    pairs.map(|(&s, &g)| i32::from(s) - i32::from(g)).sum()
}

/// Undoes the transform and adds the result to `guess`.
pub fn inverse(t: &Block, guess: &Square<4>) -> Square<4> {
    if t[1..].iter().fold(0, |any, v| any | v) == 0 {
        return shift(t[0], guess);
    }
    // Rows, then columns: each pass turns the block on its side. Whole
    // columns at a time let the compiler take wide steps.
    let mut rows: [[i32; 4]; 4] = std::array::from_fn(|y| std::array::from_fn(|x| t[4 * y + x]));
    for _ in 0..2 {
        let [p, q, r, s]: [[i32; 4]; 4] = std::array::from_fn(|x| rows.map(|row| row[x]));
        for i in 0..4 {
            let (a, b) = (p[i] + r[i], p[i] - r[i]);
            let (c, d) = ((q[i] >> 1) - s[i], q[i] + (s[i] >> 1));
            (rows[0][i], rows[1][i], rows[2][i], rows[3][i]) = (a + d, b + c, b - c, a - d);
        }
    }
    add(rows.as_flattened(), guess)
}

/// The same for a block that has an average and nothing else.
pub fn shift(average: i32, guess: &Square<4>) -> Square<4> {
    add(&[average; 16], guess)
}

fn add(values: &[i32], guess: &Square<4>) -> Square<4> {
    let mut out = *guess;
    for (pixel, value) in out.as_flattened_mut().iter_mut().zip(values) {
        *pixel = (i32::from(*pixel) + ((value + 32) >> 6)).clamp(0, 255) as u8;
    }
    out
}

/// Divides by the step. Only fractions above two thirds round up, because
/// small levels take fewer bits.
fn divide(value: i32, scale: i32, shift: i32) -> i16 {
    let level = (value.abs() * scale + (1 << shift) / 3) >> shift;
    (if value < 0 { -level } else { level }) as i16
}

/// Quantises a block. With `averages` false, the first coefficient is left
/// out because it travels on its own.
pub fn quantise(t: &Block, averages: bool) -> Coefs {
    let mut out = [0; 16];
    for i in usize::from(!averages)..16 {
        out[i] = divide(t[ZIGZAG[i]], DOWN[ZIGZAG[i]], 15 + SHIFT);
    }
    out
}

pub fn restore(coefs: &Coefs) -> Block {
    let mut t = [0; 16];
    for (&level, at) in coefs.iter().zip(ZIGZAG) {
        t[at] = (i32::from(level) * UP[at]) << SHIFT;
    }
    t
}

/// Transforms and quantises the averages of all 16 luma blocks, and returns
/// what a decoder makes of them too.
pub fn luma_averages(averages: Block) -> (Coefs, Block) {
    let t = hadamard(averages);
    let coefs: Coefs = ZIGZAG.map(|at| divide(t[at] >> 1, DOWN[0], 16 + SHIFT));
    let mut levels = [0; 16];
    for (&level, at) in coefs.iter().zip(ZIGZAG) {
        levels[at] = i32::from(level);
    }
    (coefs, hadamard(levels).map(|v| (v * UP[0]) << (SHIFT - 2)))
}

/// The same for the averages of the four blocks in a chroma plane.
pub fn chroma_averages(averages: [i32; 4]) -> ([i16; 4], [i32; 4]) {
    let pairs =
        |[p, q, r, s]: [i32; 4]| [p + q + r + s, p - q + r - s, p + q - r - s, p - q - r + s];
    let coefs = pairs(averages).map(|v| divide(v, DOWN[0], 16 + SHIFT));
    (coefs, pairs(coefs.map(i32::from)).map(|v| ((v * UP[0]) << SHIFT) >> 1))
}

/// The transform for averages, which is its own inverse up to scale.
fn hadamard(mut t: Block) -> Block {
    for (near, far) in [(1, 4), (4, 1)] {
        for i in 0..4 {
            let at = [0, 1, 2, 3].map(|j| i * far + j * near);
            let [p, q, r, s] = at.map(|k| t[k]);
            let (a, b, c, d) = (p + s, q + r, q - r, p - s);
            [t[at[0]], t[at[1]], t[at[2]], t[at[3]]] = [a + b, d + c, a - b, d - c];
        }
    }
    t
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_survive_the_round_trip() {
        let mut seed = 7u32;
        for _ in 0..200 {
            let mut noise = || {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (seed >> 24) as u8
            };
            let source: Square<4> = [[(); 4]; 4].map(|row| row.map(|()| noise()));
            let guess = [[noise(); 4]; 4];
            let back = inverse(&restore(&quantise(&forward(&source, &guess), true)), &guess);
            for (a, b) in source.as_flattened().iter().zip(back.as_flattened()) {
                assert!(a.abs_diff(*b) <= 13, "{a} became {b}");
            }
        }
    }

    #[test]
    fn averages_are_exact() {
        for miss in -255..=255 {
            let (_, luma) = luma_averages([16 * miss; 16]);
            assert!(luma.iter().all(|v| (v + 32) >> 6 == miss), "{miss}");
            let (_, chroma) = chroma_averages([16 * miss; 4]);
            assert!(chroma.iter().all(|v| (((v + 32) >> 6) - miss).abs() <= 1), "{miss}");
        }
    }

    #[test]
    fn scales_have_their_places() {
        assert_eq!(by_position([1, 2, 3]), [1, 3, 1, 3, 3, 2, 3, 2, 1, 3, 1, 3, 3, 2, 3, 2]);
    }
}
