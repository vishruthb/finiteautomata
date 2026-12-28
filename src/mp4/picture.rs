//! Pictures in whole macroblocks, and notes about their blocks.

use super::predict::{Edges, Square};

/// The pixels of one macroblock: 16x16 of luma and 8x8 of each chroma plane.
#[derive(Clone, PartialEq)]
pub struct Pixels {
    pub luma: Square<16>,
    pub chroma: [Square<8>; 2],
}

#[derive(Clone)]
pub struct Plane {
    pub stride: usize,
    pub pixels: Vec<u8>,
}

impl Plane {
    fn new(stride: usize, rows: usize) -> Plane {
        Plane { stride, pixels: vec![0; stride * rows] }
    }

    fn get<const N: usize>(&self, x: usize, y: usize) -> Square<N> {
        square(&self.pixels[y * self.stride + x..], self.stride)
    }

    fn set<const N: usize>(&mut self, x: usize, y: usize, square: &Square<N>) {
        let rows = self.pixels[y * self.stride + x..].chunks_mut(self.stride);
        rows.zip(square).for_each(|(row, new)| row[..N].copy_from_slice(new));
    }

    /// The pixels around the square at (`x`, `y`).
    pub fn edges<const N: usize>(&self, x: usize, y: usize) -> Edges<N> {
        let at = y * self.stride + x;
        Edges {
            left: (x > 0).then(|| std::array::from_fn(|i| self.pixels[at + i * self.stride - 1])),
            top: (y > 0).then(|| self.pixels[at - self.stride..][..N].try_into().unwrap()),
            corner: if x > 0 && y > 0 { self.pixels[at - self.stride - 1] } else { 0 },
        }
    }
}

/// The first `N` values of `N` rows.
fn square<const N: usize>(values: &[u8], stride: usize) -> Square<N> {
    std::array::from_fn(|y| values[y * stride..][..N].try_into().unwrap())
}

#[derive(Clone)]
pub struct Picture {
    pub luma: Plane,
    pub chroma: [Plane; 2],
}

impl Picture {
    pub fn new(columns: usize, rows: usize) -> Picture {
        let chroma = Plane::new(columns * 8, rows * 8);
        Picture { luma: Plane::new(columns * 16, rows * 16), chroma: [chroma.clone(), chroma] }
    }

    /// The macroblock in column `x` and row `y`.
    pub fn get(&self, x: usize, y: usize) -> Pixels {
        Pixels {
            luma: self.luma.get(x * 16, y * 16),
            chroma: [0, 1].map(|i| self.chroma[i].get(x * 8, y * 8)),
        }
    }

    pub fn set(&mut self, x: usize, y: usize, pixels: &Pixels) {
        self.luma.set(x * 16, y * 16, &pixels.luma);
        for (plane, square) in self.chroma.iter_mut().zip(&pixels.chroma) {
            plane.set(x * 8, y * 8, square);
        }
    }
}

/// Marks a neighbour outside the picture.
pub const NONE: u8 = 255;

/// One value for each 4x4 block of a plane. Macroblocks are read and written
/// as squares of side `M`: the blocks themselves, plus a border with the
/// blocks to the left and on top.
#[derive(Clone)]
pub struct Grid<const M: usize> {
    stride: usize,
    values: Vec<u8>,
}

impl<const M: usize> Grid<M> {
    pub fn new(columns: usize, rows: usize) -> Grid<M> {
        let stride = columns * (M - 1) + 1;
        Grid { stride, values: vec![NONE; stride * (rows * (M - 1) + 1)] }
    }

    /// Gives every block of the picture the same value.
    pub fn clear(&mut self, value: u8) {
        self.values.chunks_mut(self.stride).skip(1).for_each(|row| row[1..].fill(value));
    }

    pub fn get(&self, x: usize, y: usize) -> Square<M> {
        square(&self.values[(y * self.stride + x) * (M - 1)..], self.stride)
    }

    /// Stores the blocks of a macroblock and ignores the border.
    pub fn set(&mut self, x: usize, y: usize, blocks: &Square<M>) {
        let rows = self.values[(y * self.stride + x) * (M - 1)..].chunks_mut(self.stride);
        for (row, new) in rows.zip(blocks).skip(1) {
            row[1..M].copy_from_slice(&new[1..]);
        }
    }
}
