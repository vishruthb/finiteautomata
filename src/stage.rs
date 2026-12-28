//! The scene of a run: the diagram, the input tape below it, and the
//! verdict below that.

use crate::diagram::Diagram;
use crate::geom::{pt, Point};
use crate::style::MARGIN;
use crate::text::{Cut, Text, Typesetter};
use crate::timeline::ease;

/// Height of a tape cell, and its width around a short symbol.
pub const CELL: f32 = 34.0;
/// Space between the cells and the edge of the strip they sit on.
pub const STRIP_PAD: f32 = 4.0;
/// Corner radii of the read head and of the strip.
pub const HEAD_RADIUS: f32 = 9.0;
pub const STRIP_RADIUS: f32 = HEAD_RADIUS + STRIP_PAD;
/// Line weight and dot radius of a pulse that runs along an arrow.
pub const PULSE: f32 = 3.0;
pub const DOT: f32 = 5.5;
/// The dot shrinks to nothing over this last part of its way.
pub const LANDING: f32 = 0.1;
/// Distance that the verdict rises while it appears.
pub const RISE: f32 = 4.0;

const NARROWEST: f32 = 320.0;
const VERDICT_GAP: f32 = 30.0;
/// Cells dissolve over this distance at the ends of a tape that scrolls.
const DISSOLVE: f32 = 22.0;

#[derive(Clone, Copy, Debug)]
pub struct Cell {
    /// Left edge, measured from the left end of the tape.
    pub x: f32,
    pub width: f32,
    pub text: Text,
}

#[derive(Clone, Debug)]
pub struct Stage {
    pub width: f32,
    pub height: f32,
    /// Where the diagram's own origin sits.
    pub origin: Point,
    pub cells: Vec<Cell>,
    /// Whether there is no input. The only cell then shows an ε.
    pub empty: bool,
    /// Left end, top and width of the visible part of the tape.
    pub tape: Point,
    pub tape_width: f32,
    /// Width of the whole tape, which scrolls when it exceeds `tape_width`.
    pub tape_length: f32,
    /// Centre of the verdict.
    pub verdict: Point,
    accepted: Text,
    rejected: Text,
    /// Glyphs of the cells and the verdict.
    pub type_: Typesetter,
}

impl Stage {
    pub fn new<'a>(diagram: &Diagram, input: impl IntoIterator<Item = &'a str>) -> Stage {
        let mut type_ = Typesetter::default();
        let mut x = 0.0;
        let mut cells: Vec<Cell> = input
            .into_iter()
            .map(|symbol| {
                let text = type_.plain(Cut::Symbol, symbol);
                let width = CELL.max(text.width + 18.0);
                x += width;
                Cell { x: x - width, width, text }
            })
            .collect();
        let empty = cells.is_empty();
        if empty {
            cells.push(Cell { x: 0.0, width: CELL, text: type_.plain(Cut::Greek, "ε") });
            x = CELL;
        }
        // Wide enough to show any one symbol whole.
        let widest = cells.iter().map(|cell| cell.width).fold(0.0, f32::max);
        let around = 2.0 * (MARGIN + STRIP_PAD);
        let width = diagram.width.max(NARROWEST).max((widest + around).ceil());
        let tape_width = x.min(width - around);
        let top = diagram.height + STRIP_PAD;
        let verdict = pt(width / 2.0, top + CELL + STRIP_PAD + VERDICT_GAP);
        Stage {
            width,
            height: (verdict.y + MARGIN).ceil(),
            origin: pt(((width - diagram.width) / 2.0).round(), 0.0),
            cells,
            empty,
            tape: pt(((width - tape_width) / 2.0).round(), top),
            tape_width,
            tape_length: x,
            verdict,
            accepted: type_.plain(Cut::Italic, "accepted"),
            rejected: type_.plain(Cut::Italic, "rejected"),
            type_,
        }
    }

    /// The verdict in words.
    pub fn word(&self, accepted: bool) -> Text {
        if accepted {
            self.accepted
        } else {
            self.rejected
        }
    }

    /// Left edge and width of the read head, on the tape. The head shrinks
    /// away as it leaves the last cell.
    pub fn head(&self, position: f32) -> (f32, f32) {
        let index = (position.max(0.0) as usize).min(self.cells.len());
        let slide = position - index as f32;
        let Some(here) = self.cells.get(index) else { return (self.tape_length, 0.0) };
        let (x, width) =
            self.cells.get(index + 1).map_or((self.tape_length, 0.0), |next| (next.x, next.width));
        (here.x + (x - here.x) * slide, here.width + (width - here.width) * slide)
    }

    /// How far the tape has moved left to keep the read head in view.
    pub fn scroll(&self, position: f32) -> f32 {
        let (x, width) = self.head(position);
        let spare = (self.tape_length - self.tape_width).max(0.0);
        (x + width / 2.0 - self.tape_width / 2.0).clamp(0.0, spare)
    }

    /// Opacity of a cell once the tape has scrolled by `scroll`.
    pub fn presence(&self, cell: &Cell, scroll: f32) -> f32 {
        let left = cell.x - scroll;
        let right = self.tape_width - left - cell.width;
        ease(1.0 + left.min(right) / DISSOLVE)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::machine::Machine;

    fn stage(input: &[&str]) -> Stage {
        let mut machine = Machine::default();
        machine.arrow("p", "a", "q");
        Stage::new(&Diagram::new(&machine), input.iter().copied())
    }

    #[test]
    fn long_tapes_scroll_to_the_head() {
        let stage = stage(&["a"; 60]);
        assert!(stage.tape_length > stage.tape_width);
        for position in (0..=600).map(|i| i as f32 / 10.0) {
            let (x, width) = stage.head(position);
            let left = x - stage.scroll(position);
            assert!(left >= -0.01 && left + width <= stage.tape_width + 0.01, "at {position}");
        }
    }

    #[test]
    fn wide_symbols_fit() {
        let wide = "w".repeat(80);
        let stage = stage(&["a", &wide, "a"]);
        assert!(stage.cells[1].width <= stage.tape_width);
        assert_eq!(stage.presence(&stage.cells[1], stage.scroll(1.0)), 1.0);
    }

    #[test]
    fn the_empty_word_has_a_tape() {
        assert_eq!(stage(&[]).cells.len(), 1);
    }
}
