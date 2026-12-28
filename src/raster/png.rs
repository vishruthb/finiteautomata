//! Writes a canvas as an indexed PNG.

use std::sync::LazyLock;

use super::canvas::{Area, Canvas, Pixel};
use super::deflate::{self, Sum};
use super::drawing::Drawing;
use super::palette::Palette;
use crate::threads;

/// Pixels in a band, at least, and the most bands in a picture. Neither may
/// depend on the machine, or the same picture would not always give the same
/// bytes.
const BAND: usize = 1 << 16;
const MOST_BANDS: usize = 256;

/// Drawing units per metre: 96 of them make an inch.
const UNITS_PER_METRE: f32 = 96.0 / 0.0254;

const SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";

const CRC: [u32; 256] = {
    let mut table = [0; 256];
    let mut i = 0;
    while i < 256 {
        let mut value = i as u32;
        let mut bit = 0;
        while bit < 8 {
            value = value >> 1 ^ if value & 1 == 1 { 0xedb8_8320 } else { 0 };
            bit += 1;
        }
        table[i] = value;
        i += 1;
    }
    table
};

fn chunk(out: &mut Vec<u8>, name: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    let start = out.len();
    out.extend_from_slice(name);
    out.extend_from_slice(data);
    let crc =
        out[start..].iter().fold(!0, |crc: u32, &byte| crc >> 8 ^ CRC[(crc as u8 ^ byte) as usize]);
    out.extend_from_slice(&(!crc).to_be_bytes());
}

/// Some rows of a picture.
struct Band {
    /// The colours that its own palette ended up with.
    colors: Vec<Pixel>,
    /// The entries of all pixels, with a 0 in front of each row.
    rows: Vec<u8>,
    /// A finished chunk, if these entries are final, and the sum of its data.
    part: Option<(Vec<u8>, Sum)>,
}

/// Gives every index the entry that belongs to it now.
fn moved(rows: &[u8], entries: &[u8; 256]) -> Vec<u8> {
    let mut out = vec![0; rows.len()];
    for (out, rows) in out.chunks_mut(16).zip(rows.chunks(16)) {
        // Entry 0 is the background and never moves.
        if rows.iter().fold(0, |any, index| any | index) != 0 {
            out.iter_mut().zip(rows).for_each(|(out, &index)| *out = entries[index as usize]);
        }
    }
    out
}

/// Writes a picture band by band, on all cores: `draw` has to draw each of
/// them. The first colour of the palette is the background, and the picture
/// should not need many colours that are not in there. Nobody has to wait for
/// the palette until the first strip is painted.
pub fn encode(
    whole: Area,
    scale: f32,
    background: Pixel,
    palette: LazyLock<Palette, impl FnOnce() -> Palette + Send>,
    draw: impl Fn(&mut Drawing) + Sync,
) -> Vec<u8> {
    let count = (whole.size() / BAND).clamp(1, MOST_BANDS.min(whole.height()));
    let cut = |i: usize| whole.height() * i / count;
    // Rows of indices compress best without a filter, which a leading 0 says.
    let stride = whole.width() + 1;
    let compress = |i: usize, rows: &[u8]| {
        let (data, sum) = deflate::part(rows, stride, i == 0, i + 1 == count);
        let mut out = Vec::with_capacity(data.len() + 12);
        chunk(&mut out, b"IDAT", &data);
        (out, sum)
    };
    let mut bands = threads::each(count, |i| {
        let band = Area { top: cut(i), bottom: cut(i + 1), ..whole };
        let mut drawing = Drawing::new(band, scale);
        draw(&mut drawing);
        let mut canvas = Canvas::new(Area { bottom: band.top, ..band }, background);
        let mut rows = vec![0; stride * band.height()];
        let own = palette.fit(|palette| {
            let mut rows = rows.chunks_exact_mut(stride);
            for strip in drawing.strips() {
                canvas.reset(strip.area, background);
                canvas.paint(strip);
                for (pixels, row) in canvas.pixels.chunks_exact(whole.width()).zip(&mut rows) {
                    palette.convert(pixels, &mut row[1..]);
                }
            }
        });
        let colors: Vec<Pixel> = own.colors().collect();
        // Most bands get along with the colours that are there already.
        let part = palette.colors().eq(colors.iter().copied()).then(|| compress(i, &rows));
        Band { colors, rows, part }
    });
    // In the others, colours move to a place in the palette that all share.
    let mut entries = Vec::new();
    let palette = palette.fit(|palette| {
        entries = bands.iter().map(|band| palette.join(&band.colors)).collect();
    });
    let stays =
        |i: usize| entries[i].iter().zip(0..bands[i].colors.len()).all(|(&e, j)| e as usize == j);
    let late: Vec<usize> = (0..count).filter(|&i| bands[i].part.is_none() || !stays(i)).collect();
    let parts = threads::each(late.len(), |k| {
        compress(late[k], &moved(&bands[late[k]].rows, &entries[late[k]]))
    });
    late.iter().zip(parts).for_each(|(&i, part)| bands[i].part = Some(part));
    let parts: Vec<_> = bands.into_iter().filter_map(|band| band.part).collect();

    // The canvas holds colours multiplied by their opacity, a PNG does not.
    let straight = |[r, g, b, a]: Pixel| {
        let a = a.max(1) as u32;
        [r, g, b].map(|c| ((c as u32 * 255 + a / 2) / a) as u8)
    };
    let colors: Vec<[u8; 3]> = palette.colors().map(straight).collect();
    let opacities: Vec<u8> = palette.colors().map(|color| color[3]).collect();

    let mut out = SIGNATURE.to_vec();
    let size = [whole.width() as u32, whole.height() as u32].map(u32::to_be_bytes);
    chunk(&mut out, b"IHDR", &[size.as_flattened(), &[8, 3, 0, 0, 0]].concat());
    if scale != 1.0 {
        let density = ((scale * UNITS_PER_METRE).round() as u32).to_be_bytes();
        chunk(&mut out, b"pHYs", &[&density[..], &density, &[1]].concat());
    }
    chunk(&mut out, b"PLTE", colors.as_flattened());
    if opacities.iter().any(|&a| a < 255) {
        chunk(&mut out, b"tRNS", &opacities);
    }
    parts.iter().for_each(|(chunk, _)| out.extend_from_slice(chunk));
    let sum = parts.into_iter().map(|(_, sum)| sum).reduce(Sum::join).expect("one band at least");
    chunk(&mut out, b"IDAT", &sum.bytes());
    chunk(&mut out, b"IEND", &[]);
    out
}

/// A picture in shades of grey, to test the compression with. It has two parts
/// if it has more than one row.
#[cfg(test)]
pub fn gray(rows: &[u8], width: usize) -> Vec<u8> {
    let mut out = SIGNATURE.to_vec();
    let height = rows.len() / (width + 1);
    let size = [width as u32, height as u32].map(u32::to_be_bytes);
    chunk(&mut out, b"IHDR", &[size.as_flattened(), &[8, 0, 0, 0, 0]].concat());
    let (upper, lower) = rows.split_at(height / 2 * (width + 1));
    let (mut data, mut sum) = deflate::part(lower, width + 1, upper.is_empty(), true);
    if !upper.is_empty() {
        let (first, above) = deflate::part(upper, width + 1, true, false);
        (data, sum) = ([first, data].concat(), above.join(sum));
    }
    chunk(&mut out, b"IDAT", &[&data[..], &sum.bytes()].concat());
    chunk(&mut out, b"IEND", &[]);
    out
}
