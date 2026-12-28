//! Compresses rows of pixels into a zlib stream. It only looks for repeats
//! where flat pictures have them: along the row, in the previous row, and at
//! the last place that held the same four bytes.

const LONGEST: usize = 258;
const FURTHEST: usize = 32768;
/// A repeat of this length ends the search for a better one.
const LONG_ENOUGH: usize = 32;
const END: usize = 256;
/// The order in which the lengths of the length codes are written.
const ORDER: [usize; 19] = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];

/// Compresses one part of the data: some rows of `stride` bytes each. The
/// stream is made of all parts, one after the other, and of their sum.
pub fn part(data: &[u8], stride: usize, first: bool, last: bool) -> (Vec<u8>, Sum) {
    let bytes = if first { vec![0x78, 0x01] } else { Vec::new() };
    let mut out = Bits { bytes, ..Bits::default() };
    block(&mut out, &tokens(data, stride), last);
    if !last {
        // An empty block without compression brings the next part to the
        // start of a byte.
        out.put(0, 3);
    }
    let mut bytes = out.finish();
    if !last {
        bytes.extend([0, 0, 0xff, 0xff]);
    }
    (bytes, Sum::new(data))
}

/// The Adler-32 checksum of some data.
#[derive(Clone, Copy)]
pub struct Sum {
    a: u32,
    b: u32,
    length: usize,
}

impl Sum {
    const BASE: u32 = 65521;

    fn new(data: &[u8]) -> Sum {
        const BLOCK: usize = 32;
        let (mut a, mut b) = (1u32, 0u32);
        // The sums stay below 2^32 for this many blocks.
        for chunk in data.chunks(BLOCK * 128) {
            let blocks = chunk.chunks_exact(BLOCK);
            let rest = blocks.remainder();
            for block in blocks {
                // Most of a flat picture is background.
                if block == [0; BLOCK] {
                    b += a * BLOCK as u32;
                    continue;
                }
                // Each byte counts once in `a`, and in `b` once for itself and
                // for every byte after it.
                let weighted = |sum, (i, &byte)| sum + (BLOCK - i) as u32 * byte as u32;
                b += a * BLOCK as u32 + block.iter().enumerate().fold(0, weighted);
                a += block.iter().fold(0, |sum, &byte| sum + byte as u32);
            }
            for &byte in rest {
                a += byte as u32;
                b += a;
            }
            (a, b) = (a % Sum::BASE, b % Sum::BASE);
        }
        Sum { a, b, length: data.len() }
    }

    /// The sum of this data and some more after it.
    pub fn join(self, next: Sum) -> Sum {
        let base = Sum::BASE as u64;
        let before = (self.a + Sum::BASE - 1) as u64;
        let a = (before + next.a as u64) % base;
        let b = (before * (next.length as u64 % base) + (self.b + next.b) as u64) % base;
        Sum { a: a as u32, b: b as u32, length: self.length + next.length }
    }

    pub fn bytes(self) -> [u8; 4] {
        (self.b << 16 | self.a).to_be_bytes()
    }
}

/// One byte, or a repeat of earlier bytes.
#[derive(Clone, Copy)]
enum Token {
    Byte(u8),
    Repeat { length: u16, distance: u16 },
}

fn tokens(data: &[u8], stride: usize) -> Vec<Token> {
    let mut tokens = Vec::with_capacity(data.len() / 16 + 64);
    let mut places = vec![0u32; 1 << 13];
    let word = |at: usize| Some(u32::from_le_bytes(*data.get(at..)?.first_chunk()?));
    let mut at = 0;
    while at < data.len() {
        let (mut length, mut distance) = (0, 0);
        if let Some(next) = word(at) {
            let slot = (next.wrapping_mul(0x9e37_79b1) >> 19) as usize;
            let last = std::mem::replace(&mut places[slot], at as u32) as usize;
            for (attempt, enough) in [(1, LONGEST), (stride, LONGEST), (at - last, LONG_ENOUGH)] {
                let fits = (1..=at.min(FURTHEST)).contains(&attempt) && length < enough;
                if fits && word(at - attempt) == Some(next) {
                    let common = common(data, at - attempt, at);
                    if common > length {
                        (length, distance) = (common, attempt);
                    }
                }
            }
        }
        if distance > 0 {
            tokens.push(Token::Repeat { length: length as u16, distance: distance as u16 });
            at += length;
        } else {
            tokens.push(Token::Byte(data[at]));
            at += 1;
        }
    }
    tokens
}

/// How many bytes from `at` on repeat those from `from` on.
fn common(data: &[u8], from: usize, at: usize) -> usize {
    let end = data.len().min(at + LONGEST);
    let (old, new) = (&data[from..], &data[at..end]);
    let mut length = 0;
    for (a, b) in old.chunks_exact(8).zip(new.chunks_exact(8)) {
        let word = |bytes: &[u8]| u64::from_le_bytes(bytes.try_into().expect("eight bytes"));
        let differs = word(a) ^ word(b);
        if differs != 0 {
            return length + differs.trailing_zeros() as usize / 8;
        }
        length += 8;
    }
    length + new[length..].iter().zip(&old[length..]).take_while(|(a, b)| a == b).count()
}

/// The code of a repeat length, with the value and number of its extra bits.
fn length_code(length: u16) -> (usize, u32, u32) {
    match length as u32 - 3 {
        255 => (285, 0, 0),
        n if n < 4 => (257 + n as usize, 0, 0),
        n => {
            let extra = n.ilog2() - 2;
            (257 + (extra * 4 + (n >> extra)) as usize, n & ((1 << extra) - 1), extra)
        }
    }
}

/// The same for a distance.
fn distance_code(distance: u16) -> (usize, u32, u32) {
    match distance as u32 - 1 {
        n if n < 2 => (n as usize, 0, 0),
        n => {
            let extra = n.ilog2() - 1;
            ((extra * 2 + (n >> extra)) as usize, n & ((1 << extra) - 1), extra)
        }
    }
}

/// Writes all tokens as one block with codes made to measure.
fn block(out: &mut Bits, tokens: &[Token], last: bool) {
    let (mut bytes, mut distances) = ([0u32; 286], [0u32; 30]);
    bytes[END] = 1;
    for token in tokens {
        match *token {
            Token::Byte(byte) => bytes[byte as usize] += 1,
            Token::Repeat { length, distance } => {
                bytes[length_code(length).0] += 1;
                distances[distance_code(distance).0] += 1;
            }
        }
    }
    let bytes = Codes::new(&bytes, 15);
    let distances = Codes::new(&distances, 15);

    // The code lengths, with runs of zeros shortened.
    let used = |lengths: &[u8], least: usize| {
        lengths.iter().rposition(|&l| l > 0).map_or(least, |i| least.max(i + 1))
    };
    let counts = (used(&bytes.lengths, 257), used(&distances.lengths, 1));
    let lengths = [&bytes.lengths[..counts.0], &distances.lengths[..counts.1]].concat();
    let mut words: Vec<(usize, u32, u32)> = Vec::new();
    for run in lengths.chunk_by(|a, b| a == b) {
        let mut left = run.len();
        while run[0] == 0 && left >= 3 {
            let take = left.min(138);
            words.push(if take < 11 {
                (17, take as u32 - 3, 3)
            } else {
                (18, take as u32 - 11, 7)
            });
            left -= take;
        }
        words.extend(std::iter::repeat_n((run[0] as usize, 0, 0), left));
    }
    let mut frequencies = [0u32; 19];
    words.iter().for_each(|word| frequencies[word.0] += 1);
    let codes = Codes::new(&frequencies, 7);
    let kept = ORDER.iter().rposition(|&i| codes.lengths[i] > 0).map_or(4, |i| (i + 1).max(4));

    out.put(last.into(), 1);
    out.put(2, 2);
    out.put(counts.0 as u32 - 257, 5);
    out.put(counts.1 as u32 - 1, 5);
    out.put(kept as u32 - 4, 4);
    ORDER[..kept].iter().for_each(|&i| out.put(codes.lengths[i] as u32, 3));
    words.into_iter().for_each(|word| out.extended(&codes, word));
    for token in tokens {
        match *token {
            Token::Byte(byte) => out.code(&bytes, byte as usize),
            Token::Repeat { length, distance } => {
                out.extended(&bytes, length_code(length));
                out.extended(&distances, distance_code(distance));
            }
        }
    }
    out.code(&bytes, END);
}

/// Huffman codes: frequent symbols get short ones.
struct Codes {
    lengths: Vec<u8>,
    bits: Vec<u16>,
}

impl Codes {
    fn new(frequencies: &[u32], longest: u8) -> Codes {
        let mut frequencies = frequencies.to_vec();
        let mut lengths = code_lengths(&frequencies);
        // Flatter frequencies give shorter codes.
        while lengths.iter().any(|&l| l > longest) {
            frequencies.iter_mut().filter(|f| **f > 0).for_each(|f| *f = *f / 2 + 1);
            lengths = code_lengths(&frequencies);
        }
        let mut next = 0u16;
        let mut bits = vec![0; lengths.len()];
        for length in 1..=longest {
            for (symbol, _) in lengths.iter().enumerate().filter(|(_, &l)| l == length) {
                bits[symbol] = next.reverse_bits() >> (16 - length);
                next += 1;
            }
            next <<= 1;
        }
        Codes { lengths, bits }
    }
}

/// Builds a Huffman tree and returns the depth of each symbol.
fn code_lengths(frequencies: &[u32]) -> Vec<u8> {
    let mut lengths = vec![0; frequencies.len()];
    let mut leaves: Vec<usize> = (0..frequencies.len()).filter(|&i| frequencies[i] > 0).collect();
    if let [only] = leaves[..] {
        lengths[only] = 1;
    }
    if leaves.len() < 2 {
        return lengths;
    }
    leaves.sort_by_key(|&i| frequencies[i]);
    // Joined nodes come out in ascending order, so the two lightest nodes
    // are always at the front of one of the two queues.
    let count = leaves.len();
    let mut weights: Vec<u32> = leaves.iter().map(|&i| frequencies[i]).collect();
    let mut parents = vec![0; 2 * count - 1];
    let (mut leaf, mut joined) = (0, count);
    for node in count..2 * count - 1 {
        let mut weight = 0;
        for _ in 0..2 {
            let lightest = if joined == node || leaf < count && weights[leaf] <= weights[joined] {
                &mut leaf
            } else {
                &mut joined
            };
            weight += weights[*lightest];
            parents[*lightest] = node;
            *lightest += 1;
        }
        weights.push(weight);
    }
    let mut depths = vec![0u8; 2 * count - 1];
    for node in (0..2 * count - 2).rev() {
        depths[node] = depths[parents[node]] + 1;
    }
    leaves.iter().zip(depths).for_each(|(&symbol, depth)| lengths[symbol] = depth);
    lengths
}

/// Packs bits into bytes, lowest bit first.
#[derive(Default)]
struct Bits {
    bytes: Vec<u8>,
    pending: u64,
    count: u32,
}

impl Bits {
    fn put(&mut self, value: u32, count: u32) {
        self.pending |= (value as u64) << self.count;
        self.count += count;
        if self.count >= 32 {
            self.bytes.extend_from_slice(&(self.pending as u32).to_le_bytes());
            self.pending >>= 32;
            self.count -= 32;
        }
    }

    fn code(&mut self, codes: &Codes, symbol: usize) {
        self.put(codes.bits[symbol] as u32, codes.lengths[symbol] as u32);
    }

    /// Writes the code of a symbol and some more bits.
    fn extended(&mut self, codes: &Codes, (symbol, value, extra): (usize, u32, u32)) {
        let length = codes.lengths[symbol] as u32;
        self.put(codes.bits[symbol] as u32 | value << length, length + extra);
    }

    fn finish(mut self) -> Vec<u8> {
        let bytes = self.count.div_ceil(8) as usize;
        self.bytes.extend_from_slice(&self.pending.to_le_bytes()[..bytes]);
        self.bytes
    }
}
