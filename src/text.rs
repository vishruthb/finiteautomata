//! Typesetting: state names in math italic with real subscripts, symbols in
//! mono. Text becomes glyph outlines, so a drawing looks the same everywhere.

use std::sync::OnceLock;

use ttf_parser::{Face, GlyphId, OutlineBuilder};

use crate::geom::{pt, Point};
use crate::machine::{Names, EPSILON};
use crate::notation::quote;
use crate::style::{NAME_SIZE, SYMBOL_SIZE};

const ITALIC: &[u8] = include_bytes!("../assets/fonts/names-italic.ttf");
const ROMAN: &[u8] = include_bytes!("../assets/fonts/names-roman.ttf");
const MONO: &[u8] = include_bytes!("../assets/fonts/symbols.ttf");

const SUBSCRIPT: f32 = 0.7;
const SUBSCRIPT_DROP: f32 = 0.2;
/// Runs of at least this many letters or digits are written as a range.
const RANGE: usize = 4;
/// Symbols per line before a label wraps.
const LINE: usize = 6;
const LEADING: f32 = 1.25;

/// A typeface at a size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Cut {
    Italic,
    Roman,
    SubItalic,
    SubRoman,
    Symbol,
    Greek,
}

const CUTS: usize = Cut::Greek as usize + 1;

impl Cut {
    fn data(self) -> &'static [u8] {
        match self {
            Cut::Italic | Cut::SubItalic | Cut::Greek => ITALIC,
            Cut::Roman | Cut::SubRoman => ROMAN,
            Cut::Symbol => MONO,
        }
    }

    fn size(self) -> f32 {
        match self {
            Cut::Italic | Cut::Roman => NAME_SIZE,
            Cut::SubItalic | Cut::SubRoman => NAME_SIZE * SUBSCRIPT,
            Cut::Symbol => SYMBOL_SIZE,
            Cut::Greek => SYMBOL_SIZE * 1.25,
        }
    }
}

/// One step of a glyph outline, in pixels with y growing downwards.
#[derive(Clone, Copy, Debug)]
pub enum Step {
    Move(Point),
    Line(Point),
    Quad(Point, Point),
    Close,
}

#[derive(Debug)]
pub struct Outline {
    pub steps: Vec<Step>,
    /// The same outline as SVG path data.
    pub path: String,
}

struct Font {
    face: Face<'static>,
    scale: f32,
    /// Glyph id and advance for ASCII, looked up once.
    ascii: [(u16, f32); 128],
    outlines: Box<[OnceLock<Outline>]>,
}

fn font(cut: Cut) -> &'static Font {
    static FONTS: [OnceLock<Font>; CUTS] = [const { OnceLock::new() }; CUTS];
    FONTS[cut as usize].get_or_init(|| {
        let face = Face::parse(cut.data(), 0).expect("bundled font");
        let scale = cut.size() / face.units_per_em() as f32;
        let mut ascii = [(0, 0.0); 128];
        for (code, slot) in ascii.iter_mut().enumerate() {
            if let Some(id) = face.glyph_index(code as u8 as char) {
                *slot = (id.0, face.glyph_hor_advance(id).unwrap_or(0) as f32 * scale);
            }
        }
        let outlines = (0..face.number_of_glyphs()).map(|_| OnceLock::new()).collect();
        Font { face, scale, ascii, outlines }
    })
}

impl Font {
    fn glyph(&self, c: char) -> (u16, f32) {
        if let Some(&found) = self.ascii.get(c as usize) {
            return found;
        }
        let id = self.face.glyph_index(c).unwrap_or(GlyphId(0));
        (id.0, self.face.glyph_hor_advance(id).unwrap_or(0) as f32 * self.scale)
    }
}

struct Tracer {
    scale: f32,
    steps: Vec<Step>,
}

impl Tracer {
    fn map(&self, x: f32, y: f32) -> Point {
        let snap = |v: f32| (v * self.scale * 100.0).round() / 100.0;
        pt(snap(x), snap(-y))
    }
}

impl OutlineBuilder for Tracer {
    fn move_to(&mut self, x: f32, y: f32) {
        self.steps.push(Step::Move(self.map(x, y)));
    }

    fn line_to(&mut self, x: f32, y: f32) {
        self.steps.push(Step::Line(self.map(x, y)));
    }

    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        self.steps.push(Step::Quad(self.map(x1, y1), self.map(x, y)));
    }

    fn curve_to(&mut self, _: f32, _: f32, _: f32, _: f32, _: f32, _: f32) {
        unreachable!("bundled fonts hold quadratic outlines only");
    }

    fn close(&mut self) {
        self.steps.push(Step::Close);
    }
}

/// An outline as SVG path data. Relative steps take half the space of absolute
/// ones.
fn path(steps: &[Step]) -> String {
    let mut path = String::new();
    let mut last = Point::default();
    let mut write = |op: char, numbers: &[f32]| {
        path.push(op);
        for (i, &number) in numbers.iter().enumerate() {
            let hundredths = (number * 100.0).round() as i32;
            if hundredths < 0 {
                path.push('-');
            } else if i > 0 {
                path.push(' ');
            }
            let digits = format!("{:.2}", hundredths.unsigned_abs() as f32 / 100.0);
            let digits = digits.trim_end_matches('0').trim_end_matches('.');
            path.push_str(if digits == "0" { digits } else { digits.trim_start_matches('0') });
        }
    };
    for &step in steps {
        match step {
            Step::Move(p) => write('M', &[p.x, p.y]),
            Step::Line(p) if p.y == last.y => write('h', &[p.x - last.x]),
            Step::Line(p) if p.x == last.x => write('v', &[p.y - last.y]),
            Step::Line(p) => write('l', &[p.x - last.x, p.y - last.y]),
            Step::Quad(c, p) => {
                write('q', &[c.x - last.x, c.y - last.y, p.x - last.x, p.y - last.y])
            }
            Step::Close => write('z', &[]),
        }
        if let Step::Move(p) | Step::Line(p) | Step::Quad(_, p) = step {
            last = p;
        }
    }
    path
}

#[derive(Clone, Copy, Debug)]
pub struct Glyph {
    pub cut: Cut,
    pub id: u16,
    pub at: Point,
}

impl Glyph {
    pub fn outline(&self) -> &'static Outline {
        let font = font(self.cut);
        font.outlines[self.id as usize].get_or_init(|| {
            let mut tracer = Tracer { scale: font.scale, steps: Vec::new() };
            font.face.outline_glyph(GlyphId(self.id), &mut tracer);
            Outline { path: path(&tracer.steps), steps: tracer.steps }
        })
    }

    /// A number that is unique to this glyph at this size.
    pub fn key(&self) -> usize {
        self.id as usize * CUTS + self.cut as usize
    }
}

/// A set piece of text: a range of glyphs positioned around its own centre.
#[derive(Clone, Copy, Debug, Default)]
pub struct Text {
    pub first: u32,
    pub count: u32,
    pub width: f32,
    pub height: f32,
}

/// Sets text into one shared pool of glyphs.
#[derive(Clone, Debug, Default)]
pub struct Typesetter {
    pub glyphs: Vec<Glyph>,
}

impl Typesetter {
    pub fn glyphs(&self, text: Text) -> &[Glyph] {
        &self.glyphs[text.first as usize..(text.first + text.count) as usize]
    }

    /// Sets one character and returns how far the next one is.
    #[inline]
    fn put(&mut self, cut: Cut, c: char, at: Point) -> f32 {
        let (mut cut, mut glyph) = (cut, font(cut).glyph(c));
        if glyph.0 == 0 {
            // Signs such as ∅ and → are not in every typeface.
            for other in [Cut::Roman, Cut::Symbol] {
                let found = font(other).glyph(c);
                if found.0 != 0 {
                    (cut, glyph) = (other, found);
                    break;
                }
            }
        }
        let (id, advance) = glyph;
        if c != ' ' {
            self.glyphs.push(Glyph { cut, id, at });
        }
        advance
    }

    /// Sets a state name. A lone letter followed by digits, or by `_`, takes
    /// a subscript: `q0`, `q_start` and `{q0,q1}` all read as they would on
    /// a blackboard.
    pub fn name(&mut self, name: &str) -> Text {
        let first = self.glyphs.len();
        let mut x = 0.0;
        let mut rest = name;
        let mut in_word = false;
        while let Some(c) = rest.chars().next() {
            rest = &rest[c.len_utf8()..];
            let is_letter = c.is_alphabetic();
            let cut = if is_letter { Cut::Italic } else { Cut::Roman };
            x += self.put(cut, if c == '\'' { '′' } else { c }, pt(x, 0.0));
            if is_letter && !in_word {
                let (sub, after) = rest.split_at(subscript(rest));
                for c in sub.trim_start_matches('_').chars() {
                    let cut = if c.is_alphabetic() { Cut::SubItalic } else { Cut::SubRoman };
                    x += self.put(cut, c, pt(x, NAME_SIZE * SUBSCRIPT_DROP));
                }
                rest = after;
            }
            in_word = is_letter || c.is_numeric() || c == '_';
        }
        let baseline = NAME_SIZE * 0.27;
        self.finish(first, x, NAME_SIZE * 0.66, pt(-x / 2.0, baseline))
    }

    /// Sets one line of text as it is.
    pub fn plain(&mut self, cut: Cut, text: &str) -> Text {
        let first = self.glyphs.len();
        let mut x = 0.0;
        text.chars().for_each(|c| x += self.put(cut, c, pt(x, 0.0)));
        let size = cut.size();
        self.finish(first, x, size * 0.73, pt(-x / 2.0, size * 0.33))
    }

    /// Sets the symbols on one arrow, separated by commas.
    pub fn symbols(&mut self, symbols: &[u32], names: &Names) -> Text {
        let first = self.glyphs.len();
        let items = shorten(symbols, names);
        let lines = items.chunks(LINE);
        let count = lines.len();
        let mut width = 0.0f32;
        for (row, line) in lines.enumerate() {
            let start = self.glyphs.len();
            let mut x = 0.0;
            let y = row as f32 * SYMBOL_SIZE * LEADING;
            for (i, item) in line.iter().enumerate() {
                if i > 0 {
                    x += self.put(Cut::Symbol, ',', pt(x, y)) - SYMBOL_SIZE * 0.12;
                }
                match *item {
                    Item::Epsilon => x += self.put(Cut::Greek, 'ε', pt(x, y)),
                    // A blank symbol needs its quotes to be seen.
                    Item::One(text) if text.trim().is_empty() => {
                        quote(text).chars().for_each(|c| x += self.put(Cut::Symbol, c, pt(x, y)))
                    }
                    Item::One(text) => {
                        text.chars().for_each(|c| x += self.put(Cut::Symbol, c, pt(x, y)))
                    }
                    Item::Range(a, b) => {
                        [a, '–', b].iter().for_each(|&c| x += self.put(Cut::Symbol, c, pt(x, y)))
                    }
                }
            }
            for glyph in &mut self.glyphs[start..] {
                glyph.at.x -= x / 2.0;
            }
            width = width.max(x);
        }
        let extra = count.saturating_sub(1) as f32 * SYMBOL_SIZE * LEADING;
        let baseline = SYMBOL_SIZE * 0.34 - extra / 2.0;
        self.finish(first, width, SYMBOL_SIZE * 0.73 + extra, pt(0.0, baseline))
    }

    fn finish(&mut self, first: usize, width: f32, height: f32, shift: Point) -> Text {
        for glyph in &mut self.glyphs[first..] {
            glyph.at = glyph.at + shift;
        }
        Text { first: first as u32, count: (self.glyphs.len() - first) as u32, width, height }
    }
}

/// How much of `rest` belongs below the line, `_` included.
fn subscript(rest: &str) -> usize {
    let end = |s: &str, keep: fn(char) -> bool| s.find(|c| !keep(c)).unwrap_or(s.len());
    if let Some(tail) = rest.strip_prefix('_') {
        return 1 + end(tail, char::is_alphanumeric);
    }
    let digits = end(rest, |c| c.is_ascii_digit());
    // "q0" is a subscript, "B52s" is a name.
    if rest[digits..].starts_with(char::is_alphanumeric) {
        return 0;
    }
    digits
}

enum Item<'a> {
    Epsilon,
    One(&'a str),
    Range(char, char),
}

/// Replaces long runs such as 0, 1, 2, 3, 4 with a range.
fn shorten<'a>(symbols: &[u32], names: &'a Names) -> Vec<Item<'a>> {
    let single = |id: u32| {
        let mut chars = (id != EPSILON).then(|| names[id].chars())?;
        let c = chars.next()?;
        (chars.next().is_none() && c.is_ascii_alphanumeric()).then_some(c)
    };
    let plain = |id: u32| if id == EPSILON { Item::Epsilon } else { Item::One(&names[id]) };
    if symbols.len() < RANGE {
        return symbols.iter().map(|&id| plain(id)).collect();
    }
    let mut sorted = symbols.to_vec();
    sorted.sort_by_key(|&id| (single(id).is_none(), single(id)));
    let mut items = Vec::new();
    let mut i = 0;
    while i < sorted.len() {
        let mut j = i + 1;
        while let (Some(a), Some(b)) =
            (single(sorted[j - 1]), sorted.get(j).and_then(|&id| single(id)))
        {
            if b as u32 != a as u32 + 1 {
                break;
            }
            j += 1;
        }
        match (single(sorted[i]), single(sorted[j - 1])) {
            (Some(a), Some(b)) if j - i >= RANGE => items.push(Item::Range(a, b)),
            _ => items.extend(sorted[i..j].iter().map(|&id| plain(id))),
        }
        i = j;
    }
    items
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The characters of a name that end up below the line.
    fn lowered(name: &str) -> usize {
        let mut type_ = Typesetter::default();
        let text = type_.name(name);
        let glyphs = type_.glyphs(text);
        glyphs.iter().filter(|g| matches!(g.cut, Cut::SubItalic | Cut::SubRoman)).count()
    }

    #[test]
    fn subscripts() {
        assert_eq!(lowered("q0"), 1);
        assert_eq!(lowered("q12"), 2);
        assert_eq!(lowered("q_start"), 5);
        assert_eq!(lowered("{q0,q1}"), 2);
        assert_eq!(lowered("q0'"), 1);
        for plain in ["even", "room2", "B52s", "SYN_SENT", "0", "", "_", "q"] {
            assert_eq!(lowered(plain), 0, "{plain}");
        }
    }

    #[test]
    fn common_signs_have_a_shape() {
        let mut type_ = Typesetter::default();
        for sign in ["∅", "⊥", "{q0,∅}", "q∞", "→", "⊢", "λ", "Ж"] {
            type_.name(sign);
        }
        let mut names = Names::default();
        let symbols = ["∅", "€", "ϵ", "⊔", " "].map(|symbol| names.intern(symbol));
        type_.symbols(&symbols, &names);
        assert!(type_.glyphs.iter().all(|glyph| glyph.id != 0));
    }

    #[test]
    fn blank_symbols_are_quoted() {
        let mut names = Names::default();
        let mut type_ = Typesetter::default();
        let space = names.intern(" ");
        assert_eq!(type_.symbols(&[space], &names).count, 2);
    }

    #[test]
    fn long_runs_become_ranges() {
        let mut names = Names::default();
        let ids: Vec<u32> = "0123456789".chars().map(|c| names.intern(&c.to_string())).collect();
        let mut type_ = Typesetter::default();
        assert_eq!(type_.symbols(&ids, &names).count, 3);
        assert_eq!(type_.symbols(&ids[..3], &names).count, 5);
        assert_eq!(type_.symbols(&[EPSILON], &names).count, 1);
    }
}
