//! Bits, exp-Golomb codes and the CAVLC code for blocks of coefficients.

/// Takes bits: either stores them or only counts them.
pub trait Sink {
    /// Adds the low `len` bits of `value`, which must have no higher bits.
    fn put(&mut self, value: u32, len: u32);

    /// Adds an unsigned exp-Golomb code.
    fn ue(&mut self, value: u32) {
        let len = 32 - (value + 1).leading_zeros();
        self.put(0, len - 1);
        self.put(value + 1, len);
    }

    /// Adds a signed exp-Golomb code.
    fn se(&mut self, value: i32) {
        self.ue(if value > 0 { 2 * value as u32 - 1 } else { 2 * value.unsigned_abs() });
    }
}

/// Counts bits without storing them.
#[derive(Default)]
pub struct Counter(pub u32);

impl Sink for Counter {
    fn put(&mut self, _: u32, len: u32) {
        self.0 += len;
    }
}

/// The payload of one NAL unit, written bit by bit.
#[derive(Default)]
pub struct Bits {
    bytes: Vec<u8>,
    pending: u64,
    count: u32,
}

impl Sink for Bits {
    fn put(&mut self, value: u32, len: u32) {
        self.pending = self.pending << len | u64::from(value);
        self.count += len;
        if self.count >= 32 {
            self.count -= 32;
            self.bytes.extend(((self.pending >> self.count) as u32).to_be_bytes());
        }
    }
}

impl Bits {
    /// Fills the last byte with zeros and adds whole bytes.
    pub fn bytes(&mut self, bytes: &[u8]) {
        self.align();
        self.bytes.extend_from_slice(bytes);
    }

    /// Fills the last byte with zeros.
    fn align(&mut self) {
        self.put(0, self.count.wrapping_neg() % 8);
        while self.count > 0 {
            self.count -= 8;
            self.bytes.push((self.pending >> self.count) as u8);
        }
    }

    /// Closes the payload and appends the NAL unit to `out`, with a 3 after
    /// any two zero bytes that could look like a start code.
    pub fn finish(mut self, header: u8, out: &mut Vec<u8>) {
        self.put(1, 1);
        self.align();
        out.push(header);
        let mut zeros = 0;
        for byte in self.bytes {
            if zeros >= 2 && byte <= 3 {
                out.push(3);
                zeros = 0;
            }
            zeros = if byte == 0 { zeros + 1 } else { 0 };
            out.push(byte);
        }
    }
}

/// The context for the averages of a chroma plane.
pub const CHROMA_DC: u8 = 200;

/// Writes one block of coefficients, given in scan order from low to high.
/// `context` is the usual coefficient count of the nearby blocks.
pub fn block(out: &mut impl Sink, coefs: &[i16], context: u8) {
    // One bit for each level that is not zero, from high to low.
    let mut rest = coefs.iter().fold(0u32, |bits, &level| bits << 1 | u32::from(level != 0));
    let mut levels = [0i16; 16];
    let mut places = [0u8; 16];
    let mut total = 0;
    while rest != 0 {
        let place = coefs.len() - 1 - rest.trailing_zeros() as usize;
        levels[total] = coefs[place];
        places[total] = place as u8;
        total += 1;
        rest &= rest - 1;
    }
    let (levels, places) = (&levels[..total], &places[..total]);
    let ones = levels.iter().take(3).take_while(|level| level.abs() == 1).count();

    let slot = 4 * total + ones;
    let (value, len) = match context {
        0..=1 => (TOKEN_BITS[0][slot], TOKEN_LEN[0][slot]),
        2..=3 => (TOKEN_BITS[1][slot], TOKEN_LEN[1][slot]),
        4..=7 => (TOKEN_BITS[2][slot], TOKEN_LEN[2][slot]),
        CHROMA_DC => (CHROMA_TOKEN_BITS[slot], CHROMA_TOKEN_LEN[slot]),
        _ if total == 0 => (3, 6),
        _ => (slot as u8 - 4, 6),
    };
    out.put(value.into(), len.into());
    if total == 0 {
        return;
    }

    for &level in &levels[..ones] {
        out.put((level < 0).into(), 1);
    }
    let mut suffix = u32::from(total > 10 && ones < 3);
    // The first level is never a one that could have gone above.
    let mut spare = if ones < 3 { 2 } else { 0 };
    for &level in &levels[ones..] {
        let size = u32::from(level.unsigned_abs());
        let code = 2 * size - 2 + u32::from(level < 0) - spare;
        spare = 0;
        let prefix = code >> suffix;
        if prefix < 14 || prefix == 14 && suffix > 0 {
            out.put(1, prefix + 1);
            out.put(code & ((1 << suffix) - 1), suffix);
        } else if suffix == 0 && code < 30 {
            out.put(1, 15);
            out.put(code - 14, 4);
        } else {
            let rest = code - if suffix == 0 { 30 } else { 15 << suffix };
            debug_assert!(rest < 4096, "level {level} is too large");
            out.put(1, 16);
            out.put(rest, 12);
        }
        suffix = suffix.max(1);
        suffix += u32::from(size > 3 << (suffix - 1) && suffix < 6);
    }

    let mut zeros = usize::from(places[0]) + 1 - total;
    if total < coefs.len() {
        let (value, len) = if context == CHROMA_DC {
            (CHROMA_ZEROS_BITS[total - 1][zeros], CHROMA_ZEROS_LEN[total - 1][zeros])
        } else {
            (ZEROS_BITS[total - 1][zeros], ZEROS_LEN[total - 1][zeros])
        };
        out.put(value.into(), len.into());
    }
    for pair in places.windows(2) {
        if zeros == 0 {
            break;
        }
        let run = usize::from(pair[0] - pair[1]) - 1;
        let row = zeros.min(7) - 1;
        out.put(RUN_BITS[row][run].into(), RUN_LEN[row][run].into());
        zeros -= run;
    }
}

// Tables 9-5 and 9-7 to 9-10 of the H.264 standard. Token tables are indexed
// by 4 * coefficients + trailing ones.
#[rustfmt::skip]
const TOKEN_LEN: [[u8; 68]; 3] = [
    [1,0,0,0, 6,2,0,0, 8,6,3,0, 9,8,7,5, 10,9,8,6, 11,10,9,7, 13,11,10,8, 13,13,11,9, 13,13,13,10,
     14,14,13,11, 14,14,14,13, 15,15,14,14, 15,15,15,14, 16,15,15,15, 16,16,16,15, 16,16,16,16, 16,16,16,16],
    [2,0,0,0, 6,2,0,0, 6,5,3,0, 7,6,6,4, 8,6,6,4, 8,7,7,5, 9,8,8,6, 11,9,9,6, 11,11,11,7,
     12,11,11,9, 12,12,12,11, 12,12,12,11, 13,13,13,12, 13,13,13,13, 13,14,13,13, 14,14,14,13, 14,14,14,14],
    [4,0,0,0, 6,4,0,0, 6,5,4,0, 6,5,5,4, 7,5,5,4, 7,5,5,4, 7,6,6,4, 7,6,6,4, 8,7,7,5,
     8,8,7,6, 9,8,8,7, 9,9,8,8, 9,9,9,8, 10,9,9,9, 10,10,10,10, 10,10,10,10, 10,10,10,10],
];
#[rustfmt::skip]
const TOKEN_BITS: [[u8; 68]; 3] = [
    [1,0,0,0, 5,1,0,0, 7,4,1,0, 7,6,5,3, 7,6,5,3, 7,6,5,4, 15,6,5,4, 11,14,5,4, 8,10,13,4,
     15,14,9,4, 11,10,13,12, 15,14,9,12, 11,10,13,8, 15,1,9,12, 11,14,13,8, 7,10,9,12, 4,6,5,8],
    [3,0,0,0, 11,2,0,0, 7,7,3,0, 7,10,9,5, 7,6,5,4, 4,6,5,6, 7,6,5,8, 15,6,5,4, 11,14,13,4,
     15,10,9,4, 11,14,13,12, 8,10,9,8, 15,14,13,12, 11,10,9,12, 7,11,6,8, 9,8,10,1, 7,6,5,4],
    [15,0,0,0, 15,14,0,0, 11,15,13,0, 8,12,14,12, 15,10,11,11, 11,8,9,10, 9,14,13,9, 8,10,9,8, 15,14,13,13,
     11,14,10,12, 15,10,13,12, 11,14,9,12, 8,10,13,8, 13,7,9,12, 9,12,11,10, 5,8,7,6, 1,4,3,2],
];
#[rustfmt::skip]
const CHROMA_TOKEN_LEN: [u8; 20] = [2,0,0,0, 6,1,0,0, 6,6,3,0, 6,7,7,6, 6,8,8,7];
#[rustfmt::skip]
const CHROMA_TOKEN_BITS: [u8; 20] = [1,0,0,0, 7,1,0,0, 4,6,1,0, 3,3,2,5, 2,3,2,0];

const ZEROS_LEN: [&[u8]; 15] = [
    &[1, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 9],
    &[3, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 6, 6, 6, 6],
    &[4, 3, 3, 3, 4, 4, 3, 3, 4, 5, 5, 6, 5, 6],
    &[5, 3, 4, 4, 3, 3, 3, 4, 3, 4, 5, 5, 5],
    &[4, 4, 4, 3, 3, 3, 3, 3, 4, 5, 4, 5],
    &[6, 5, 3, 3, 3, 3, 3, 3, 4, 3, 6],
    &[6, 5, 3, 3, 3, 2, 3, 4, 3, 6],
    &[6, 4, 5, 3, 2, 2, 3, 3, 6],
    &[6, 6, 4, 2, 2, 3, 2, 5],
    &[5, 5, 3, 2, 2, 2, 4],
    &[4, 4, 3, 3, 1, 3],
    &[4, 4, 2, 1, 3],
    &[3, 3, 1, 2],
    &[2, 2, 1],
    &[1, 1],
];
const ZEROS_BITS: [&[u8]; 15] = [
    &[1, 3, 2, 3, 2, 3, 2, 3, 2, 3, 2, 3, 2, 3, 2, 1],
    &[7, 6, 5, 4, 3, 5, 4, 3, 2, 3, 2, 3, 2, 1, 0],
    &[5, 7, 6, 5, 4, 3, 4, 3, 2, 3, 2, 1, 1, 0],
    &[3, 7, 5, 4, 6, 5, 4, 3, 3, 2, 2, 1, 0],
    &[5, 4, 3, 7, 6, 5, 4, 3, 2, 1, 1, 0],
    &[1, 1, 7, 6, 5, 4, 3, 2, 1, 1, 0],
    &[1, 1, 5, 4, 3, 3, 2, 1, 1, 0],
    &[1, 1, 1, 3, 3, 2, 2, 1, 0],
    &[1, 0, 1, 3, 2, 1, 1, 1],
    &[1, 0, 1, 3, 2, 1, 1],
    &[0, 1, 1, 2, 1, 3],
    &[0, 1, 1, 1, 1],
    &[0, 1, 1, 1],
    &[0, 1, 1],
    &[0, 1],
];
const CHROMA_ZEROS_LEN: [&[u8]; 3] = [&[1, 2, 3, 3], &[1, 2, 2], &[1, 1]];
const CHROMA_ZEROS_BITS: [&[u8]; 3] = [&[1, 1, 1, 0], &[1, 1, 0], &[1, 0]];

const RUN_LEN: [&[u8]; 7] = [
    &[1, 1],
    &[1, 2, 2],
    &[2, 2, 2, 2],
    &[2, 2, 2, 3, 3],
    &[2, 2, 3, 3, 3, 3],
    &[2, 3, 3, 3, 3, 3, 3],
    &[3, 3, 3, 3, 3, 3, 3, 4, 5, 6, 7, 8, 9, 10, 11],
];
const RUN_BITS: [&[u8]; 7] = [
    &[1, 0],
    &[1, 1, 0],
    &[3, 2, 1, 0],
    &[3, 2, 1, 1, 0],
    &[3, 2, 3, 2, 1, 0],
    &[3, 0, 1, 3, 2, 5, 4],
    &[7, 6, 5, 4, 3, 2, 1, 1, 1, 1, 1, 1, 1, 1, 1],
];

#[cfg(test)]
mod tests {
    use super::*;

    /// No code may be the start of another one. Returns the share of all bit
    /// strings that the codes cover, in units of 2^-16.
    fn cover(codes: impl Iterator<Item = (u8, u8)>) -> u32 {
        let codes: Vec<(u32, u32)> =
            codes.filter(|c| c.1 > 0).map(|(b, l)| (b.into(), l.into())).collect();
        for (i, &(a, m)) in codes.iter().enumerate() {
            assert!(a < 1 << m);
            for &(b, n) in &codes[..i] {
                let short = m.min(n);
                assert_ne!(a >> (m - short), b >> (n - short), "codes {i} and before clash");
            }
        }
        codes.iter().map(|&(_, len)| 1 << (16 - len)).sum()
    }

    fn zip<'a>(bits: &'a [u8], len: &'a [u8]) -> impl Iterator<Item = (u8, u8)> + 'a {
        assert_eq!(bits.len(), len.len());
        bits.iter().copied().zip(len.iter().copied())
    }

    #[test]
    fn tables_are_prefix_codes() {
        for i in 0..3 {
            assert!(cover(zip(&TOKEN_BITS[i], &TOKEN_LEN[i])) <= 1 << 16);
        }
        cover(zip(&CHROMA_TOKEN_BITS, &CHROMA_TOKEN_LEN));
        for (bits, len) in ZEROS_BITS.iter().zip(ZEROS_LEN) {
            assert!(cover(zip(bits, len)) >= (1 << 16) - (1 << 7));
        }
        for (bits, len) in CHROMA_ZEROS_BITS.iter().zip(CHROMA_ZEROS_LEN) {
            assert_eq!(cover(zip(bits, len)), 1 << 16);
        }
        for (bits, len) in RUN_BITS.iter().zip(RUN_LEN).take(6) {
            assert_eq!(cover(zip(bits, len)), 1 << 16);
        }
    }

    /// The worked example from the Richardson white paper on CAVLC.
    #[test]
    fn block_matches_a_worked_example() {
        let mut bits = Bits::default();
        block(&mut bits, &[0, 3, 0, 1, -1, -1, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0], 0);
        bits.align();
        // 0000100 0 1 1 1 0010 111 10 1 101
        assert_eq!(bits.bytes, [0b0000_1000, 0b1110_0101, 0b1110_1101]);
        let mut count = Counter::default();
        block(&mut count, &[0, 3, 0, 1, -1, -1, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0], 0);
        assert_eq!(count.0, 24);
    }

    #[test]
    fn golomb_codes_and_start_codes() {
        let mut bits = Bits::default();
        for value in [0, 1, 2, 7] {
            bits.ue(value);
        }
        bits.se(-1);
        bits.align();
        // 1 010 011 0001000 011
        assert_eq!(bits.bytes, [0b1010_0110, 0b0010_0001, 0b1000_0000]);

        let mut out = Vec::new();
        let mut bits = Bits::default();
        bits.bytes(&[0, 0, 1, 0, 0, 0, 0]);
        bits.finish(0x65, &mut out);
        assert_eq!(out, [0x65, 0, 0, 3, 1, 0, 0, 3, 0, 0, 0x80]);
    }
}
