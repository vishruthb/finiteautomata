//! What a decoder must know before the first picture.

use super::bits::{Bits, Sink};
use super::mux::Sample;
use super::transform::QP;

/// Primaries, transfer curve and matrix, by their numbers in H.273: BT.709
/// with the sRGB curve, because that is what screen colours and PNG files
/// use. Claiming the BT.709 curve would make players shift the mid-tones.
pub const COLOURS: [u8; 3] = [1, 13, 1];

/// The sequence and picture parameter sets, as NAL units. Both sides must be
/// even.
pub fn parameters(width: u32, height: u32, level: u8) -> [Vec<u8>; 2] {
    let (columns, rows) = (width.div_ceil(16), height.div_ceil(16));
    let mut sps = Bits::default();
    // Constrained Baseline profile, which every decoder can read.
    sps.put(66, 8);
    sps.put(0b1100_0000, 8);
    sps.put(level.into(), 8);
    sps.ue(0);
    sps.ue(4); // picture numbers have 8 bits
    sps.ue(2); // pictures are shown in the order they are coded
    sps.ue(2); // two pictures to refer to
    sps.put(0, 1);
    sps.ue(columns - 1);
    sps.ue(rows - 1);
    // No interlacing.
    sps.put(0b11, 2);
    // Crop on the right and at the bottom, in steps of two pixels.
    sps.put(1, 1);
    sps.ue(0);
    sps.ue((columns * 16 - width) / 2);
    sps.ue(0);
    sps.ue((rows * 16 - height) / 2);
    // How to show the video.
    sps.put(1, 1);
    sps.put(1, 1);
    sps.put(1, 8); // square pixels
    sps.put(0, 1);
    sps.put(1, 1);
    sps.put(5, 3); // no particular broadcast standard
    sps.put(0b01, 2); // limited range, and these colours
    COLOURS.iter().for_each(|&c| sps.put(c.into(), 8));
    sps.put(1, 1);
    sps.ue(1); // chroma lies in the middle of its four pixels
    sps.ue(1);
    sps.put(0b0000, 4);
    sps.put(0b11, 2);
    [0, 0, 0, 0, 0, 2].iter().for_each(|&v| sps.ue(v)); // no picture waits for another

    let mut pps = Bits::default();
    pps.ue(0);
    pps.ue(0);
    pps.put(0b00, 2); // CAVLC
    pps.ue(0);
    pps.ue(1); // two references, unless a picture says otherwise
    pps.ue(0);
    pps.put(0b000, 3);
    pps.se(QP - 26);
    pps.se(0);
    pps.se(0);
    pps.put(0b100, 3); // pictures choose whether to smooth block edges

    let mut out = [Vec::new(), Vec::new()];
    sps.finish(0x67, &mut out[0]);
    pps.finish(0x68, &mut out[1]);
    out
}

/// Level number, then the most macroblocks per second, macroblocks per
/// picture and kilobits per second it allows.
const LEVELS: [(u8, u64, u64, u64); 19] = [
    (10, 1_485, 99, 64),
    (11, 3_000, 396, 192),
    (12, 6_000, 396, 384),
    (13, 11_880, 396, 768),
    (20, 11_880, 396, 2_000),
    (21, 19_800, 792, 4_000),
    (22, 20_250, 1_620, 4_000),
    (30, 40_500, 1_620, 10_000),
    (31, 108_000, 3_600, 14_000),
    (32, 216_000, 5_120, 20_000),
    (40, 245_760, 8_192, 20_000),
    (41, 245_760, 8_192, 50_000),
    (42, 522_240, 8_704, 50_000),
    (50, 589_824, 22_080, 135_000),
    (51, 983_040, 36_864, 240_000),
    (52, 2_073_600, 36_864, 240_000),
    (60, 4_177_920, 139_264, 240_000),
    (61, 8_355_840, 139_264, 480_000),
    (62, 16_711_680, 139_264, 800_000),
];

/// The lowest level that allows a video, or the highest one there is.
pub fn level(width: u32, height: u32, fps: u32, samples: &[Sample]) -> u8 {
    // The most bits that begin within any one second.
    let (mut most, mut bits, mut time, mut tail) = (0, 0, 0, 0);
    for sample in samples {
        while time >= u64::from(fps) {
            bits -= u64::from(samples[tail].size) * 8;
            time -= u64::from(samples[tail].hold);
            tail += 1;
        }
        bits += u64::from(sample.size) * 8;
        time += u64::from(sample.hold);
        most = most.max(bits);
    }
    let (columns, rows) = (u64::from(width.div_ceil(16)), u64::from(height.div_ceil(16)));
    let (area, side) = (columns * rows, columns.max(rows));
    let fits = |&&(_, speed, size, rate): &&(u8, u64, u64, u64)| {
        area * u64::from(fps) <= speed
            && area <= size
            && side * side <= 8 * size
            && most <= rate * 1000
    };
    LEVELS.iter().find(fits).map_or(62, |level| level.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_follow_size_and_rate() {
        let light = [Sample { size: 100, hold: 1, key: true }];
        assert_eq!(level(176, 144, 15, &light), 10);
        assert_eq!(level(1280, 720, 30, &light), 31);
        assert_eq!(level(1920, 1080, 30, &light), 40);
        assert_eq!(level(3840, 2160, 60, &light), 52);
        // Wide strips need a level that allows long sides.
        assert_eq!(level(4096, 16, 1, &light), 40);
        // Half a second of large pictures counts as much as they weigh.
        let heavy = |hold| (0..30).map(move |_| Sample { size: 100_000, hold, key: false });
        assert_eq!(level(1280, 720, 30, &heavy(1).collect::<Vec<_>>()), 41);
        assert_eq!(level(1280, 720, 30, &heavy(30).collect::<Vec<_>>()), 31);
    }
}
