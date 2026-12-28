//! Turns a run into an MP4 video without any outside help.
//!
//! The encoder is made for flat drawings: it compares every picture with the
//! one before and spends time and bytes only where something moved.
//!
//! All cores share the work. A video consists of chapters, which begin with a
//! key picture that stands on its own. The rest of a chapter is cut into
//! stretches, which can be coded at the same time because the first picture
//! of each refers to the key picture and to nothing else.

mod bits;
mod h264;
mod macroblock;
mod mux;
mod parameters;
mod picture;
mod predict;
mod transform;

use std::ops::Range;

use crate::diagram::Diagram;
use crate::machine::Machine;
use crate::raster::{film_size, opaque, Area, Film, Pixel, Scene};
use crate::stage::Stage;
use crate::style::Theme;
use crate::threads;
use crate::timeline::Timeline;
use h264::Coder;
use mux::{Sample, Track, LONGEST};
use picture::Pixels;

/// Seconds from one key picture to the next. A chapter may take up to twice
/// as long, so that the end of a video does not need one of its own.
const CHAPTER: u32 = 4;
/// Stretches in a second. More of them keep more cores busy, but the first
/// picture of each takes a few kilobytes, because it repeats all that has
/// changed since the key picture.
const STRETCHES: u32 = 2;
/// Chapters that are worked on at the same time. Each needs memory for a few
/// whole pictures, so a long video must not have all of them open at once.
const GROUP: usize = 8;

/// The run as an MP4 video. An odd side grows by one pixel, which H.264
/// needs, and that pixel repeats the edge. An error from `check`, which is
/// asked again and again, ends the work early.
#[allow(clippy::too_many_arguments)]
pub fn film<E>(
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
    let film = Film::new(scene, stage, timeline, scale, 1.0 / fps.max(1) as f32);
    let (width, height) = film_size(stage, scale);
    let pictures = pictures(&film, width, height, fps, check)?;
    Ok(file(width, height, fps, film.length(), &pictures))
}

/// Codes the pictures of a film.
fn pictures<E>(
    film: &Film,
    width: u32,
    height: u32,
    fps: u32,
    check: impl Fn() -> Result<(), E>,
) -> Result<Vec<Coded>, E> {
    let most = threads::that_fit(width, height);
    let count = (film.length() / (CHAPTER * fps)).max(1);
    let start = |i: u32| (u64::from(film.length()) * u64::from(i) / u64::from(count)) as u32;
    let chapters: Vec<_> = (0..count).map(|i| (i, start(i)..start(i + 1))).collect();
    let mut pictures = Vec::new();
    for chapters in chapters.chunks(GROUP.min(most)) {
        let keys = threads::try_each(chapters.len(), most, &check, |i| {
            let (number, Range { start, .. }) = chapters[i];
            let reel = film.reel(start..start + 1);
            let mut encoder = Encoder::new(width, height, number);
            let key = encoder.push(start, reel.pixels(), reel.area());
            (encoder, key)
        })?;
        let stretches: Vec<_> = chapters
            .iter()
            .zip(&keys)
            .flat_map(|((_, part), (encoder, _))| {
                film.stretches(part.clone(), fps.div_ceil(STRETCHES))
                    .map(move |stretch| (encoder, stretch))
            })
            .collect();
        let parts = threads::try_each(stretches.len(), most, &check, |i| {
            let (encoder, stretch) = &stretches[i];
            let (mut encoder, mut reel) = (encoder.stretch(), film.reel(stretch.clone()));
            let mut coded = Vec::new();
            while let Some((at, area)) = reel.next() {
                // The key picture may differ in other places too.
                let area = if coded.is_empty() { reel.area() } else { area };
                coded.extend(encoder.push(at, reel.pixels(), area));
            }
            coded
        })?;
        pictures.extend(parts.into_iter().flatten());
        pictures.extend(keys.into_iter().filter_map(|(_, key)| key));
    }
    pictures.sort_unstable_by_key(|picture| picture.at);
    Ok(pictures)
}

/// One coded picture.
struct Coded {
    /// The frame period in which it appears.
    at: u32,
    key: bool,
    unit: Vec<u8>,
    /// What a decoder should make of it.
    #[cfg(test)]
    decoded: u64,
}

/// Joins the pictures of a video that has `length` frame periods.
fn file(width: u32, height: u32, fps: u32, length: u32, pictures: &[Coded]) -> Vec<u8> {
    assert!((1..=LONGEST).contains(&fps), "no video has {fps} frames per second");
    assert!(length <= LONGEST, "a video has at most {LONGEST} frame periods");
    let mut data = Vec::new();
    let mut samples = Vec::with_capacity(pictures.len());
    let mut number = 0;
    for (i, picture) in pictures.iter().enumerate() {
        number = if picture.key { 0 } else { number + 1 };
        let end = pictures.get(i + 1).map_or(length, |next| next.at);
        let size = picture.unit.len() as u32;
        samples.push(Sample { size: size + 4, hold: end - picture.at, key: picture.key });
        data.extend(size.to_be_bytes());
        let start = data.len();
        data.extend_from_slice(&picture.unit);
        h264::set_number(&mut data[start..], number);
    }
    let (width, height) = (width.next_multiple_of(2), height.next_multiple_of(2));
    let level = parameters::level(width, height, fps, &samples);
    let parameters = parameters::parameters(width, height, level);
    mux::file(&Track { width, height, fps, length, parameters, samples: &samples }, &data)
}

/// Codes pictures one by one. The first is a key picture.
#[derive(Clone)]
struct Encoder {
    width: usize,
    height: usize,
    /// Set where the next picture must be coded, even if it looks like the
    /// last one that this encoder has seen.
    fresh: bool,
    changed: Vec<bool>,
    coder: Coder,
}

impl Encoder {
    fn new(width: u32, height: u32, chapter: u32) -> Encoder {
        let sides = 1..=65_534;
        assert!(sides.contains(&width) && sides.contains(&height), "no video is {width}x{height}");
        let (columns, rows) = (width.div_ceil(16) as usize, height.div_ceil(16) as usize);
        Encoder {
            width: width as usize,
            height: height as usize,
            fresh: true,
            changed: vec![false; columns * rows],
            coder: Coder::new(columns, rows, chapter),
        }
    }

    /// Starts a stretch, right after the key picture.
    fn stretch(&self) -> Encoder {
        Encoder { fresh: true, ..self.clone() }
    }

    /// Codes an opaque picture, unless it looks just like the last one. Only
    /// the pixels in `area` may differ.
    fn push(&mut self, at: u32, pixels: &[Pixel], area: Area) -> Option<Coded> {
        assert_eq!(pixels.len(), self.width * self.height);
        let columns = self.width.div_ceil(16);
        self.changed.fill(false);
        let mut fresh = std::mem::take(&mut self.fresh);
        for y in area.top / 16..area.bottom.div_ceil(16) {
            for x in area.left / 16..area.right.div_ceil(16) {
                let changed = self.coder.set(x, y, &convert(&self.cut(pixels, x, y)));
                self.changed[y * columns + x] = changed;
                fresh |= changed;
            }
        }
        fresh.then(|| {
            let (key, unit) = self.coder.encode(&self.changed);
            Coded {
                at,
                key,
                unit,
                #[cfg(test)]
                decoded: tests::hash(&self.decoded()),
            }
        })
    }

    /// The pixels of one macroblock. Those outside repeat the edge.
    fn cut(&self, pixels: &[Pixel], x: usize, y: usize) -> [[Pixel; 16]; 16] {
        let left = x * 16;
        let width = (self.width - left).min(16);
        std::array::from_fn(|dy| {
            let start = (y * 16 + dy).min(self.height - 1) * self.width + left;
            let mut row = [pixels[start + width - 1]; 16];
            row[..width].copy_from_slice(&pixels[start..start + width]);
            row
        })
    }

    /// The last picture exactly as a decoder rebuilds it, in planar 4:2:0.
    #[cfg(test)]
    fn decoded(&self) -> Vec<u8> {
        let (width, height) = (self.width.next_multiple_of(2), self.height.next_multiple_of(2));
        let picture = self.coder.decoded();
        let mut out = Vec::new();
        for (plane, half) in [(&picture.luma, 1), (&picture.chroma[0], 2), (&picture.chroma[1], 2)]
        {
            for row in plane.pixels.chunks(plane.stride).take(height / half) {
                out.extend_from_slice(&row[..width / half]);
            }
        }
        out
    }
}

/// Converts RGBA to BT.709 with limited range, and halves the chroma planes.
fn convert(block: &[[Pixel; 16]; 16]) -> Pixels {
    let mut out = Pixels { luma: [[0; 16]; 16], chroma: [[[0; 8]; 8]; 2] };
    // Four pixels each, one channel after the other: the compiler turns loops
    // over whole channels into wide steps.
    let mut sums = [[[0; 8]; 8]; 3];
    for (y, row) in block.iter().enumerate() {
        let channel = |shift: u32| row.map(|p| (u32::from_le_bytes(p) >> shift & 255) as i32);
        let [r, g, b] = [channel(0), channel(8), channel(16)];
        for (x, luma) in out.luma[y].iter_mut().enumerate() {
            let sum = 11966 * r[x] + 40254 * g[x] + 4064 * b[x];
            *luma = ((sum + (16 << 16) + (1 << 15)) >> 16) as u8;
        }
        for (sums, channel) in sums.iter_mut().zip([r, g, b]) {
            for (x, sum) in sums[y / 2].iter_mut().enumerate() {
                *sum += channel[2 * x] + channel[2 * x + 1];
            }
        }
    }
    let [r, g, b] = sums;
    let half = (128 << 18) + (1 << 17);
    for y in 0..8 {
        for x in 0..8 {
            let (r, g, b) = (r[y][x], g[y][x], b[y][x]);
            out.chroma[0][y][x] = ((half - 6596 * r - 22188 * g + 28784 * b) >> 18) as u8;
            out.chroma[1][y][x] = ((half + 28784 * r - 26145 * g - 2639 * b) >> 18) as u8;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::raster::tests::{sample, staged};

    pub fn hash(bytes: &[u8]) -> u64 {
        bytes.iter().fold(0xcbf2_9ce4_8422_2325, |sum, &byte| {
            (sum ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
        })
    }

    /// Codes whole frames one after the other, in a single stretch.
    struct Video {
        encoder: Encoder,
        fps: u32,
        length: u32,
        pictures: Vec<Coded>,
    }

    impl Video {
        fn new(width: u32, height: u32, fps: u32) -> Video {
            Video { encoder: Encoder::new(width, height, 0), fps, length: 0, pictures: Vec::new() }
        }

        fn push(&mut self, rgba: &[u8], hold: u32) {
            let (right, bottom) = (self.encoder.width, self.encoder.height);
            let area = Area { left: 0, top: 0, right, bottom };
            self.pictures.extend(self.encoder.push(self.length, rgba.as_chunks().0, area));
            self.length = self.length.saturating_add(hold);
        }

        fn finish(&self) -> Vec<u8> {
            let (width, height) = (self.encoder.width as u32, self.encoder.height as u32);
            file(width, height, self.fps, self.length, &self.pictures)
        }
    }

    /// A light page with thin dark lines and a red square that moves in from
    /// the left, all in whole numbers.
    fn page(width: usize, height: usize, step: usize) -> Vec<u8> {
        let mut out = Vec::with_capacity(width * height * 4);
        for y in 0..height {
            for x in 0..width {
                let line = [0, 90, 200, 90, 0][(x + 2 * y) % 40 / 4 % 5] * u8::from(x % 3 > 0);
                let mut pixel = [250 - line, 250 - line, 252 - line, 255];
                if x.abs_diff(3 * step) < 9 && y.abs_diff(height / 2) < 9 {
                    pixel = [229, 72, 77, 255];
                }
                out.extend(pixel);
            }
        }
        out
    }

    fn noise(width: usize, height: usize, seed: &mut u32) -> Vec<u8> {
        let mut next = || {
            *seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (*seed >> 24) as u8
        };
        (0..width * height * 4).map(|_| next()).collect()
    }

    /// Mean squared error of the luma plane after coding.
    fn luma_error(encoder: &Encoder, rgba: &[u8]) -> f64 {
        let (width, height) = (encoder.width, encoder.height);
        let stride = width.next_multiple_of(2);
        let decoded = encoder.decoded();
        let mut sum = 0.0;
        for (i, p) in rgba.chunks_exact(4).enumerate() {
            let [r, g, b] = [p[0], p[1], p[2]].map(|v| f64::from(v) * 219.0 / 255.0);
            let luma = 16.0 + 0.2126 * r + 0.7152 * g + 0.0722 * b;
            sum += (luma - f64::from(decoded[i / width * stride + i % width])).powi(2);
        }
        sum / (width * height) as f64
    }

    /// Finds a box by its path and returns what is inside.
    fn find<'a>(mut data: &'a [u8], path: &[&str]) -> &'a [u8] {
        let Some((name, rest)) = path.split_first() else { return data };
        loop {
            let size = u32::from_be_bytes(data[..4].try_into().unwrap()) as usize;
            if &data[4..8] == name.as_bytes() {
                return find(&data[8..size], rest);
            }
            data = &data[size..];
        }
    }

    fn table(video: &[u8], name: &str) -> Vec<u32> {
        let path = ["moov", "trak", "mdia", "minf", "stbl", name];
        let words = find(video, &path).chunks_exact(4);
        words.skip(1).map(|w| u32::from_be_bytes(w.try_into().unwrap())).collect()
    }

    #[test]
    fn pictures_stay_close_to_the_source() {
        for (width, height) in [(1, 1), (2, 5), (17, 33), (64, 48), (97, 31)] {
            let mut encoder = Video::new(width as u32, height as u32, 30);
            for step in 0..12 {
                let frame = page(width, height, step);
                encoder.push(&frame, 1);
                let error = luma_error(&encoder.encoder, &frame);
                assert!(error < 4.1, "{width}x{height}, step {step}: {error}"); // 42 dB
            }
        }
    }

    #[test]
    fn noise_stays_close_too() {
        let mut encoder = Video::new(50, 40, 30);
        let mut seed = 1;
        for _ in 0..4 {
            let frame = noise(50, 40, &mut seed);
            encoder.push(&frame, 1);
            assert!(luma_error(&encoder.encoder, &frame) < 5.2); // 41 dB
        }
    }

    #[test]
    fn flat_colours_are_exact() {
        for color in [[255, 255, 255, 255], [0, 0, 0, 255], [37, 99, 235, 255]] {
            let mut encoder = Video::new(48, 48, 30);
            encoder.push(&color.repeat(48 * 48), 1);
            let expected = convert(&[[color; 16]; 16]);
            let decoded = encoder.encoder.decoded();
            assert!(decoded[..48 * 48].iter().all(|&y| y == expected.luma[0][0]));
            let chroma = decoded[48 * 48..].chunks(24 * 24).zip(expected.chroma);
            chroma.for_each(|(plane, c)| assert!(plane.iter().all(|&v| v.abs_diff(c[0][0]) <= 1)));
        }
    }

    #[test]
    fn faint_lines_keep_some_tint() {
        let on = |i: usize| (i % 64 + i / 64 * 2) % 23 < 2;
        let frame: Vec<u8> =
            (0..64 * 64).flat_map(|i| if on(i) { [32, 39, 51, 255] } else { [255; 4] }).collect();
        let mut encoder = Video::new(64, 64, 30);
        encoder.push(&frame, 1);
        let blue = &encoder.encoder.decoded()[64 * 64..][..32 * 32];
        let (mut kept, mut whole) = (0, 0);
        for (i, &value) in blue.iter().enumerate() {
            let corner = i / 32 * 128 + i % 32 * 2;
            let inked = [0, 1, 64, 65].iter().filter(|&at| on(corner + at)).count();
            if inked > 1 {
                kept += i32::from(value) - 128;
                whole += 7 * inked as i32 / 4;
            }
        }
        assert!(8 * kept > whole, "{kept} of {whole}");
    }

    #[test]
    fn colours_cover_the_limited_range() {
        let of = |r, g, b| {
            let pixels = convert(&[[[r, g, b, 255]; 16]; 16]);
            [pixels.luma[5][5], pixels.chroma[0][2][2], pixels.chroma[1][2][2]]
        };
        assert_eq!(of(0, 0, 0), [16, 128, 128]);
        assert_eq!(of(255, 255, 255), [235, 128, 128]);
        assert_eq!(of(255, 0, 0), [63, 102, 240]);
        assert_eq!(of(0, 0, 255), [32, 240, 118]);
    }

    #[test]
    fn a_frame_that_repeats_costs_nothing() {
        let frame = page(64, 48, 0);
        let mut once = Video::new(64, 48, 30);
        once.push(&frame, 6);
        let mut often = Video::new(64, 48, 30);
        often.push(&frame, 1);
        often.push(&frame, 3);
        often.push(&frame, 2);
        assert_eq!(once.finish(), often.finish());
    }

    #[test]
    fn the_index_matches_the_data() {
        let mut encoder = Video::new(64, 48, 10);
        for step in 0..100 {
            if step == 50 {
                encoder.encoder = Encoder::new(64, 48, 1);
            }
            encoder.push(&page(64, 48, step % 20), if step % 7 == 3 { 5 } else { 1 });
        }
        let video = encoder.finish();
        assert_eq!(&video[4..8], b"ftyp");

        // The samples fill the data from end to end, one unit each.
        let sizes = table(&video, "stsz");
        assert_eq!(sizes[..2], [0, 100]);
        let place = table(&video, "stco")[1] as usize;
        let data = find(&video, &["mdat"]);
        assert_eq!(place, video.len() - data.len());
        let keys: Vec<u32> = table(&video, "stss")[1..].to_vec();
        let mut at = place;
        for (number, &size) in (1..).zip(&sizes[2..]) {
            let unit = u32::from_be_bytes(video[at..at + 4].try_into().unwrap());
            assert_eq!(unit + 4, size);
            assert_eq!(video[at + 4] == 0x65, keys.contains(&number));
            at += size as usize;
        }
        assert_eq!(at, video.len());

        // Times add up.
        let times = table(&video, "stts");
        let spans = times[1..].chunks(2).flat_map(|row| vec![row[1] / 512; row[0] as usize]);
        assert_eq!(spans.sum::<u32>(), 100 + 14 * 4);
        assert_eq!(keys, [1, 51]);
    }

    #[test]
    fn a_video_may_be_long() {
        let mut encoder = Video::new(16, 16, LONGEST);
        encoder.push(&[0; 1024], LONGEST - 1);
        encoder.push(&[9; 1024], 1);
        let video = encoder.finish();
        assert_eq!(table(&video, "stts"), [2, 1, (LONGEST - 1) * 512, 1, 512]);
        let clock = find(&video, &["moov", "trak", "mdia", "mdhd"]);
        assert_eq!(clock[12..16], clock[16..20]);
        assert!(clock[12] < 128, "a signed reader sees {clock:?}");
    }

    #[test]
    #[should_panic(expected = "at most 4194303 frame periods")]
    fn a_video_may_not_be_too_long() {
        let mut encoder = Video::new(16, 16, 60);
        encoder.push(&[0; 1024], 1);
        encoder.push(&[0; 1024], u32::MAX);
        encoder.finish();
    }

    #[test]
    #[should_panic(expected = "no video has 4194304 frames per second")]
    fn a_video_may_not_be_too_fast() {
        Video::new(16, 16, LONGEST + 1).finish();
    }

    #[test]
    fn a_video_without_frames_is_still_a_file() {
        let video = Video::new(10, 10, 30).finish();
        assert_eq!(table(&video, "stsz"), [0, 0]);
        assert!(find(&video, &["mdat"]).is_empty());
    }

    /// Lets ffmpeg decode a video and compares every picture, bit for bit, with
    /// what the encoder expects, and its place in time too.
    fn check(name: &str, (width, height): (u32, u32), fps: u32, length: u32, coded: &[Coded]) {
        let run = |tool: &str, arguments: &str, path: &std::path::Path| {
            let mut command = std::process::Command::new(tool);
            let words = arguments.split_whitespace();
            let output = command
                .args(
                    words.map(|word| if word == "FILE" { path.as_os_str() } else { word.as_ref() }),
                )
                .output();
            let output = output.expect("ffmpeg and ffprobe are installed");
            let complaints = String::from_utf8_lossy(&output.stderr);
            assert!(output.status.success() && complaints.is_empty(), "{name}: {complaints}");
            output.stdout
        };
        let path =
            std::env::temp_dir().join(format!("finiteautomata-{}-{name}.mp4", std::process::id()));
        std::fs::write(&path, file(width, height, fps, length, coded)).unwrap();
        let pictures = run(
            "ffmpeg",
            "-v error -xerror -err_detect explode -i FILE -fps_mode passthrough -f rawvideo -pix_fmt yuv420p -",
            &path,
        );
        let packets = run(
            "ffprobe",
            "-v error -show_entries packet=pts,duration,flags -of csv=p=0 FILE",
            &path,
        );
        std::fs::remove_file(&path).unwrap();

        let size = (width.next_multiple_of(2) * height.next_multiple_of(2) * 3 / 2) as usize;
        assert_eq!(pictures.len(), size * coded.len(), "{name}");
        for (picture, coded) in pictures.chunks_exact(size).zip(coded) {
            assert_eq!(hash(picture), coded.decoded, "{name}, at {}", coded.at);
        }
        let packets = String::from_utf8(packets).unwrap();
        assert_eq!(packets.lines().count(), coded.len(), "{name}");
        let ends = coded.iter().skip(1).map(|next| next.at).chain([length]);
        for ((packet, coded), end) in packets.lines().zip(coded).zip(ends) {
            let expected = format!("{},{},", coded.at * 512, (end - coded.at) * 512);
            assert!(packet.starts_with(&expected), "{name}: {packet} is not {expected}");
            assert_eq!(packet.contains('K'), coded.key, "{name}, at {}", coded.at);
        }
    }

    #[test]
    fn stretches_join_without_a_seam() {
        let machine = sample();
        staged(&machine, &"aab".repeat(8), |diagram, stage, timeline| {
            let theme = Theme::named("paper").unwrap();
            let scene = Scene { machine: &machine, diagram, theme };
            let film = Film::new(scene, stage, timeline, 0.5, 0.1);
            let (width, height) = film_size(stage, 0.5);
            let coded = pictures(&film, width, height, 10, || Ok::<_, ()>(())).unwrap();

            let mut reel = film.reel(0..film.length());
            let numbers = std::iter::once(0).chain(std::iter::from_fn(|| Some(reel.next()?.0)));
            assert!(numbers.eq(coded.iter().map(|picture| picture.at)));

            let keys = coded.iter().filter(|picture| picture.key).map(|picture| picture.at);
            let keys: Vec<u32> = keys.chain([film.length()]).collect();
            assert!(keys.len() > 4);
            assert!(keys.windows(2).all(|pair| (40..80).contains(&(pair[1] - pair[0]))));
        });
    }

    #[test]
    #[ignore = "needs ffmpeg"]
    fn ffmpeg_decodes_what_the_encoder_expects() {
        let machine = sample();
        let mut chapters = 0;
        for (i, (input, scale, fps)) in
            [("", 1.0, 60), ("aab", 0.77, 30), ("ba", 2.0, 60), (&*"aab".repeat(9), 0.61, 25)]
                .into_iter()
                .enumerate()
        {
            let theme = Theme::named(Theme::NAMES[i]).unwrap();
            staged(&machine, input, |diagram, stage, timeline| {
                let scene = Scene { machine: &machine, diagram, theme };
                let film = Film::new(scene, stage, timeline, scale, 1.0 / fps as f32);
                let (width, height) = film_size(stage, scale);
                let coded = pictures(&film, width, height, fps, || Ok::<_, ()>(())).unwrap();
                chapters += coded.iter().filter(|picture| picture.key).count();
                check(&format!("run{i}"), (width, height), fps, film.length(), &coded);
            });
        }
        assert!(chapters > 6);

        // Loud pictures, in two chapters of three stretches.
        let mut seed = 5;
        for (width, height) in [(1, 1), (16, 16), (33, 17), (300, 1), (97, 61)] {
            let area = Area { left: 0, top: 0, right: width as usize, bottom: height as usize };
            let mut coded = Vec::new();
            for chapter in 0..2 {
                let mut key = Encoder::new(width, height, chapter);
                let mut frame = noise(width as usize, height as usize, &mut seed);
                coded.extend(key.push(coded.len() as u32, frame.as_chunks().0, area));
                for _ in 0..3 {
                    let mut encoder = key.stretch();
                    for step in 0..5 {
                        let other = noise(width as usize, height as usize, &mut seed);
                        frame
                            .iter_mut()
                            .zip(other)
                            .skip(step * 7)
                            .step_by(2 * step + 1)
                            .for_each(|(a, b)| *a = if b > 127 { 255 } else { b / 4 });
                        coded.extend(encoder.push(coded.len() as u32, frame.as_chunks().0, area));
                    }
                }
            }
            check(&format!("noise{width}"), (width, height), 24, coded.len() as u32, &coded);
        }
    }

    /// The previous test compares videos with what ffmpeg decodes. This one only
    /// notices that the stream changed, so that the other is run again.
    #[test]
    fn the_stream_is_the_one_that_was_checked() {
        let mut encoder = Video::new(97, 61, 5);
        let mut seed = 9;
        for step in 0..30 {
            let mut frame = page(97, 61, step);
            if step % 10 == 9 {
                // As loud as it gets, so that raw macroblocks turn up too.
                let loud = noise(97, 61, &mut seed);
                for (i, p) in frame.chunks_exact_mut(4).enumerate() {
                    let (x, y) = (i % 97, i / 97);
                    let tint = (y / 2 * 97 + x / 2) * 4;
                    let on = [loud[tint] > 127, loud[i * 4 + 1] > 127, loud[tint + 2] > 127];
                    p[..3].copy_from_slice(&on.map(|on| u8::from(on) * 255));
                }
            }
            encoder.push(&frame, 1);
        }
        let (decoded, file) = (hash(&encoder.encoder.decoded()), hash(&encoder.finish()));
        assert_eq!((decoded, file), (16_813_038_610_209_733_222, 11_018_377_492_130_447_240));
    }
}
