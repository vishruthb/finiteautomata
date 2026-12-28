//! Writes a run as an animated GIF that loops forever.

use std::ops::Range;

use crate::diagram::Diagram;
use crate::machine::Machine;
use crate::raster::palette::Palette;
use crate::raster::{film_size, opaque, Area, Film, Scene};
use crate::stage::Stage;
use crate::style::Theme;
use crate::threads;
use crate::timeline::Timeline;

/// Index that keeps the pixel of the previous picture.
const KEEP: u8 = 255;
/// Pictures that one thread draws in one go.
const STRETCH: u32 = 16;

/// The run as a GIF. Its frames can only last whole hundredths of a second,
/// so `fps` snaps to the nearest rate that fits: 50, 33, 25, 20 and so on.
/// An error from `check`, which is asked again and again, ends the work early.
#[allow(clippy::too_many_arguments)]
pub fn gif<E>(
    machine: &Machine,
    diagram: &Diagram,
    stage: &Stage,
    timeline: &Timeline,
    theme: &Theme,
    scale: f32,
    fps: u32,
    check: impl Fn() -> Result<(), E>,
) -> Result<Vec<u8>, E> {
    let scene = Scene { machine, diagram, theme: opaque(theme) };
    // Viewers slow down frames that last less than two hundredths.
    let delay = (100.0 / fps.max(1) as f32).round().max(2.0);
    let mut palette = Palette::with_ramps(
        &scene.colors(),
        &scene.ramps(Some(timeline.trace().accepted)),
        KEEP as usize,
    );
    // Glowing text on a glowing state makes many blends of four colours. There
    // is room for all of them only if each entry covers more ground.
    palette.reach *= 3;
    let film = Film::new(scene, stage, timeline, scale, delay / 100.0);
    let (width, height) = film_size(stage, scale);

    // Every stretch may add a few colours to the palette. They only get their
    // final entries here.
    let stretches: Vec<_> = film.stretches(0..film.length(), STRETCH).collect();
    let mut frames = Vec::new();
    for (own, part) in
        threads::try_each(stretches.len(), threads::that_fit(width, height), check, |i| {
            let mut palette = palette.clone();
            let frames = draw(&film, stretches[i].clone(), &mut palette);
            (palette.colors().collect::<Vec<_>>(), frames)
        })?
    {
        let mut entries = palette.join(&own);
        entries[KEEP as usize] = KEEP;
        frames.extend(part.into_iter().map(|frame| (frame, entries)));
    }

    let mut out = b"GIF89a".to_vec();
    out.extend(word(width));
    out.extend(word(height));
    out.extend([0xf7, 0, 0]);
    let colors = palette.colors().map(|[r, g, b, _]| [r, g, b]);
    out.extend(colors.chain(std::iter::repeat([0; 3])).take(256).flatten());
    out.extend(b"\x21\xff\x0bNETSCAPE2.0\x03\x01\0\0\0");
    for (i, (frame, entries)) in frames.iter().enumerate() {
        let end = frames.get(i + 1).map_or(film.length(), |(next, _)| next.at);
        out.extend([0x21, 0xf9, 4, 0b101]);
        out.extend(word((end - frame.at) * delay as u32));
        out.extend([KEEP, 0, 0x2c]);
        for side in [frame.area.left, frame.area.top, frame.area.width(), frame.area.height()] {
            out.extend(word(side as u32));
        }
        out.push(0);
        pack(&mut out, &frame.codes, entries);
    }
    out.push(0x3b);
    Ok(out)
}

fn word(value: u32) -> [u8; 2] {
    (value as u16).to_le_bytes()
}

/// The part of a picture that differs from the previous one.
struct Frame {
    /// The frame period in which it appears.
    at: u32,
    area: Area,
    codes: Vec<u16>,
}

/// Draws a stretch of the film: every picture after its first one, which
/// belongs to the previous stretch.
fn draw(film: &Film, stretch: Range<u32>, palette: &mut Palette) -> Vec<Frame> {
    let begin = stretch.start == 0;
    let mut reel = film.reel(stretch);
    let mut shown = vec![KEEP; reel.pixels().len()];
    let mut next = if begin {
        Some((0, reel.area()))
    } else {
        palette.convert(reel.pixels(), &mut shown);
        reel.next()
    };
    let mut frames = Vec::new();
    while let Some((at, area)) = next {
        let mut indices = vec![0; area.size()];
        for (indices, row) in indices.chunks_exact_mut(area.width()).zip(area.rows(reel.area())) {
            palette.convert(&reel.pixels()[row.clone()], indices);
            let mut last = KEEP;
            for (index, old) in indices.iter_mut().zip(&mut shown[row]) {
                // A pixel that stays may keep its colour or be painted again,
                // so it carries on with whichever the last pixel used.
                let same = std::mem::replace(old, *index) == *index;
                if same && last != *index {
                    *index = KEEP;
                }
                last = *index;
            }
        }
        frames.push(Frame { at, area, codes: compress(&indices) });
        next = reel.next();
    }
    frames
}

const CLEAR: u16 = 256;
const END: u16 = 257;
/// Codes have at most 12 bits.
const LAST: u16 = 4095;

/// LZW: replaces strings that have come up before by the codes they got.
fn compress(indices: &[u8]) -> Vec<u16> {
    // Maps a known string and the byte after it to the code of both, all
    // packed into one number. No code is 0, so that marks an empty slot.
    const SLOTS: usize = 1 << 13;
    let mut table = vec![0u32; SLOTS];
    let mut next = END + 1;
    let mut codes = vec![CLEAR];
    let mut code = indices[0] as u16;
    for &index in &indices[1..] {
        let key = (code as u32) << 8 | index as u32;
        let mut slot = (key.wrapping_mul(0x9e37_79b1) >> 19) as usize;
        while table[slot] != 0 && table[slot] >> 12 != key {
            slot = (slot + 1) % SLOTS;
        }
        if table[slot] != 0 {
            code = (table[slot] & 0xfff) as u16;
            continue;
        }
        codes.push(code);
        code = index as u16;
        if next > LAST {
            codes.push(CLEAR);
            table.fill(0);
            next = END + 1;
        } else {
            table[slot] = key << 12 | next as u32;
            next += 1;
        }
    }
    codes.extend([code, END]);
    codes
}

/// Writes codes in blocks of 255 bytes. Each code has as many bits as the
/// newest string needs. `entries` tells where each colour went.
fn pack(out: &mut Vec<u8>, codes: &[u16], entries: &[u8; 256]) {
    let (mut bits, mut count) = (0u64, 0usize);
    let mut bytes = Vec::with_capacity(codes.len() * 3 / 2 + 8);
    let (mut size, mut next) = (9, END + 1);
    for &code in codes {
        let value = entries.get(code as usize).map_or(code, |&entry| entry as u16);
        bits |= (value as u64) << count;
        count += size;
        if count >= 32 {
            bytes.extend((bits as u32).to_le_bytes());
            bits >>= 32;
            count -= 32;
        }
        if code == CLEAR {
            (size, next) = (9, END + 1);
        } else {
            if next == 1 << size && size < 12 {
                size += 1;
            }
            next += 1;
        }
    }
    bytes.extend(&bits.to_le_bytes()[..count.div_ceil(8)]);
    out.push(8);
    for block in bytes.chunks(255) {
        out.push(block.len() as u8);
        out.extend(block);
    }
    out.push(0);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::raster::tests::{film, sample, staged};

    /// The whole picture after each frame, with its delay.
    fn decode(bytes: &[u8]) -> (Vec<(Vec<u8>, u32)>, ::gif::Repeat) {
        let mut options = ::gif::DecodeOptions::new();
        options.set_color_output(::gif::ColorOutput::RGBA);
        let mut reader = options.read_info(bytes).unwrap();
        let width = reader.width() as usize;
        let mut screen = vec![0; width * reader.height() as usize * 4];
        let mut frames = Vec::new();
        while let Some(frame) = reader.read_next_frame().unwrap() {
            for (y, row) in frame.buffer.chunks_exact(frame.width as usize * 4).enumerate() {
                for (x, pixel) in row.chunks_exact(4).enumerate().filter(|(_, pixel)| pixel[3] > 0)
                {
                    let at = (frame.top as usize + y) * width + frame.left as usize + x;
                    screen[at * 4..][..4].copy_from_slice(pixel);
                }
            }
            frames.push((screen.clone(), frame.delay as u32));
        }
        (frames, reader.repeat())
    }

    #[test]
    fn a_gif_shows_the_same_frames_as_a_film() {
        let machine = sample();
        for name in Theme::NAMES {
            let theme = Theme::named(name).unwrap();
            for input in ["", "aab", "ba"] {
                staged(&machine, input, |diagram, stage, timeline| {
                    let (frames, repeat) = decode(
                        &gif(&machine, diagram, stage, timeline, &theme, 1.0, 21, || {
                            Ok::<_, ()>(())
                        })
                        .unwrap(),
                    );
                    assert_eq!(repeat, ::gif::Repeat::Infinite);
                    let mut frames = frames.into_iter();
                    film(
                        &machine,
                        diagram,
                        stage,
                        timeline,
                        &theme,
                        1.0,
                        20,
                        &mut |pixels, hold| {
                            let (picture, delay) = frames.next().unwrap();
                            assert_eq!(delay, hold * 5);
                            let gaps = picture.iter().zip(pixels).map(|(a, b)| a.abs_diff(*b));
                            // Rare blends of three colours may stray a little.
                            assert!(gaps.clone().all(|gap| gap <= 40), "{name}, {input:?}");
                            assert!(gaps.map(u64::from).sum::<u64>() < pixels.len() as u64 / 2);
                        },
                    );
                    assert!(frames.next().is_none());
                });
            }
        }
    }

    #[test]
    fn long_strings_survive_compression() {
        let mut seed = 7u32;
        for below in [2, 9, 256] {
            let mut noise = || {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                (seed % below) as u8
            };
            let indices: Vec<u8> = (0..100_000).map(|_| noise()).collect();
            let mut out = b"GIF89a\xf4\x01\xc8\0\xf7\0\0".to_vec();
            out.extend([0; 768]);
            out.extend(b"\x2c\0\0\0\0\xf4\x01\xc8\0\0");
            pack(&mut out, &compress(&indices), &std::array::from_fn(|i| i as u8));
            out.push(0x3b);
            let mut options = ::gif::DecodeOptions::new();
            options.set_color_output(::gif::ColorOutput::Indexed);
            let mut reader = options.read_info(&out[..]).unwrap();
            assert!(reader.read_next_frame().unwrap().unwrap().buffer == indices);
        }
    }
}
