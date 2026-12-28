//! Wraps coded pictures in an MP4 file.

use super::parameters::COLOURS;

/// Time units per frame period.
const TICKS: u32 = 512;
/// The most frame periods in a video, and in one second of it. Beyond this,
/// players that read times as signed numbers lose their way.
pub const LONGEST: u32 = i32::MAX as u32 / TICKS;

/// One coded picture.
pub struct Sample {
    pub size: u32,
    /// How many frame periods it stays on screen.
    pub hold: u32,
    pub key: bool,
}

pub struct Track<'a> {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    /// Frame periods from start to end.
    pub length: u32,
    /// The sequence and picture parameter sets.
    pub parameters: [Vec<u8>; 2],
    pub samples: &'a [Sample],
}

/// A file that grows by whole boxes.
#[derive(Default)]
struct File(Vec<u8>);

impl File {
    fn bytes(&mut self, bytes: &[u8]) {
        self.0.extend_from_slice(bytes);
    }

    fn u16(&mut self, value: u32) {
        self.bytes(&(value as u16).to_be_bytes());
    }

    fn u32(&mut self, value: u32) {
        self.bytes(&value.to_be_bytes());
    }

    fn zeros(&mut self, count: usize) {
        self.0.resize(self.0.len() + count, 0);
    }

    /// Adds a box and fills in its size once `content` has written the rest.
    fn atom(&mut self, name: &[u8; 4], content: impl FnOnce(&mut File)) {
        let start = self.0.len();
        self.u32(0);
        self.bytes(name);
        content(self);
        let size = u32::try_from(self.0.len() - start).expect("a video stays under 4 GB");
        self.0[start..start + 4].copy_from_slice(&size.to_be_bytes());
    }

    /// Adds a box that starts with a version and flags.
    fn full(&mut self, name: &[u8; 4], flags: u32, content: impl FnOnce(&mut File)) {
        self.atom(name, |f| {
            f.u32(flags);
            content(f);
        });
    }

    /// Adds a table: its length, then its rows.
    fn table(&mut self, name: &[u8; 4], rows: &[impl AsRef<[u32]>]) {
        self.full(name, 0, |f| {
            f.u32(rows.len() as u32);
            rows.iter().flat_map(|row| row.as_ref()).for_each(|&v| f.u32(v));
        });
    }

    /// The matrix that leaves a picture where it is.
    fn upright(&mut self) {
        [1 << 16, 0, 0, 0, 1 << 16, 0, 0, 0, 1 << 30].iter().for_each(|&v| self.u32(v));
    }
}

/// Builds the whole file. `data` holds the samples back to back.
pub fn file(track: &Track, data: &[u8]) -> Vec<u8> {
    let mut out = File(Vec::with_capacity(data.len() + 1024 + 16 * track.samples.len()));
    out.atom(b"ftyp", |f| {
        f.bytes(b"isom");
        f.u32(512);
        f.bytes(b"isomiso2avc1mp41");
    });
    // The index gives the place of the data, which follows the index itself.
    let start = out.0.len();
    movie(&mut out, track, 0);
    let place = out.0.len() + 8;
    out.0.truncate(start);
    movie(&mut out, track, place as u32);
    out.atom(b"mdat", |f| f.bytes(data));
    out.0
}

fn movie(out: &mut File, track: &Track, place: u32) {
    let (scale, length) = (track.fps * TICKS, track.length * TICKS);
    out.atom(b"moov", |f| {
        f.full(b"mvhd", 0, |f| {
            f.zeros(8);
            f.u32(scale);
            f.u32(length);
            f.u32(1 << 16); // normal speed
            f.u16(1 << 8); // full volume
            f.zeros(10);
            f.upright();
            f.zeros(24);
            f.u32(2); // the next free track number
        });
        f.atom(b"trak", |f| {
            f.full(b"tkhd", 3, |f| {
                f.zeros(8);
                f.u32(1);
                f.zeros(4);
                f.u32(length);
                f.zeros(16);
                f.upright();
                f.u32(track.width << 16);
                f.u32(track.height << 16);
            });
            f.atom(b"mdia", |f| {
                f.full(b"mdhd", 0, |f| {
                    f.zeros(8);
                    f.u32(scale);
                    f.u32(length);
                    f.u16(0x55c4); // no language
                    f.zeros(2);
                });
                f.full(b"hdlr", 0, |f| {
                    f.zeros(4);
                    f.bytes(b"vide");
                    f.zeros(12);
                    f.bytes(b"video\0");
                });
                f.atom(b"minf", |f| {
                    f.full(b"vmhd", 1, |f| f.zeros(8));
                    f.atom(b"dinf", |f| {
                        f.full(b"dref", 0, |f| {
                            f.u32(1);
                            f.full(b"url ", 1, |_| {}); // this very file
                        });
                    });
                    f.atom(b"stbl", |f| samples(f, track, place));
                });
            });
        });
    });
}

fn samples(f: &mut File, track: &Track, place: u32) {
    f.full(b"stsd", 0, |f| {
        f.u32(1);
        f.atom(b"avc1", |f| {
            f.zeros(6);
            f.u16(1);
            f.zeros(16);
            f.u16(track.width);
            f.u16(track.height);
            f.u32(72 << 16);
            f.u32(72 << 16);
            f.zeros(4);
            f.u16(1);
            f.zeros(32);
            f.u16(24);
            f.u16(0xffff);
            f.atom(b"avcC", |f| {
                let [sequence, picture] = &track.parameters;
                f.bytes(&[1]);
                f.bytes(&sequence[1..4]); // profile and level
                f.bytes(&[0xff]); // four bytes give the length of a unit
                f.bytes(&[0xe1]);
                f.u16(sequence.len() as u32);
                f.bytes(sequence);
                f.bytes(&[1]);
                f.u16(picture.len() as u32);
                f.bytes(picture);
            });
            f.atom(b"colr", |f| {
                f.bytes(b"nclx");
                COLOURS.iter().for_each(|&c| f.u16(c.into()));
                f.bytes(&[0]); // limited range
            });
        });
    });

    // Neighbours with the same length share a row.
    let mut times: Vec<[u32; 2]> = Vec::new();
    for time in track.samples.iter().map(|s| s.hold * TICKS) {
        match times.last_mut() {
            Some(row) if row[1] == time => row[0] += 1,
            _ => times.push([1, time]),
        }
    }
    f.table(b"stts", &times);
    let keys = (1..).zip(track.samples).filter(|(_, s)| s.key);
    f.table(b"stss", &keys.map(|(number, _)| [number]).collect::<Vec<_>>());
    let count = track.samples.len() as u32;
    let chunks = usize::from(count > 0);
    f.table(b"stsc", &[[1, count, 1]][..chunks]);
    f.full(b"stsz", 0, |f| {
        f.u32(0);
        f.u32(count);
        track.samples.iter().for_each(|s| f.u32(s.size));
    });
    f.table(b"stco", &[[place]][..chunks]);
}
