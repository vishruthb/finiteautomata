//! The house style: one set of measurements, several sets of colours.

/// Radius of a state.
pub const RADIUS: f32 = 26.0;
/// Space between the two rings of an accepting state.
pub const RING_GAP: f32 = 4.5;
/// Line weight of states and arrows.
pub const STROKE: f32 = 1.5;
/// Length and half-width of an arrowhead.
pub const HEAD: (f32, f32) = (9.5, 3.9);
/// Clear space around the whole drawing.
pub const MARGIN: f32 = 28.0;
/// Length of the arrow that points at the start state, and how far its stroke
/// stops from the tip.
pub const ENTRY: f32 = 38.0;
pub const ENTRY_GAP: f32 = 6.0;

pub const NAME_SIZE: f32 = 21.0;
pub const SYMBOL_SIZE: f32 = 15.5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Color {
    pub const fn hex(rgb: u32) -> Color {
        Color { r: (rgb >> 16) as u8, g: (rgb >> 8) as u8, b: rgb as u8 }
    }

    /// Whether this colour needs a dark one behind it.
    pub fn is_light(self) -> bool {
        self.r as u32 * 3 + self.g as u32 * 6 + self.b as u32 > 1280
    }

    /// Reads `#rgb` or `#rrggbb`.
    pub fn parse(text: &str) -> Option<Color> {
        let digits = text.strip_prefix('#')?;
        if !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let value = u32::from_str_radix(digits, 16).ok()?;
        match digits.len() {
            6 => Some(Color::hex(value)),
            3 => {
                let spread = |shift: u32| ((value >> shift) & 15) * 17;
                Some(Color::hex(spread(8) << 16 | spread(4) << 8 | spread(0)))
            }
            _ => None,
        }
    }
}

impl std::fmt::Display for Color {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
    }
}

/// The colours of a drawing. Three of them carry meaning: `accept` marks
/// where a run should end, `active` is the run itself, `reject` is a run
/// that failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Theme {
    /// Behind everything; `None` leaves the drawing transparent.
    pub background: Option<Color>,
    /// Arrows and the outlines of states.
    pub line: Color,
    /// State names and symbols.
    pub text: Color,
    /// Inside a state.
    pub fill: Color,
    /// Rings of an accepting state, and the verdict of a successful run.
    pub accept: Color,
    /// Inside an accepting state.
    pub accept_fill: Color,
    /// The verdict of a failed run.
    pub reject: Color,
    /// Current states and the arrows being taken.
    pub active: Color,
    /// Names written on top of `active`, `accept` or `reject`.
    pub on_active: Color,
    /// Input that has already been read.
    pub muted: Color,
}

impl Theme {
    pub const NAMES: [&'static str; 4] = ["paper", "ink", "night", "blueprint"];

    /// The colour of a verdict.
    pub fn verdict(&self, accepted: bool) -> Color {
        if accepted {
            self.accept
        } else {
            self.reject
        }
    }

    /// Looks up one of [`Theme::NAMES`].
    pub fn named(name: &str) -> Option<Theme> {
        let hex = Color::hex;
        Some(match name {
            "paper" => Theme {
                background: Some(hex(0xffffff)),
                line: hex(0x2b2e36),
                text: hex(0x17181c),
                fill: hex(0xf3f5f9),
                accept: hex(0x0c8a63),
                accept_fill: hex(0xdff5eb),
                reject: hex(0xd13b30),
                active: hex(0x3355e6),
                on_active: hex(0xffffff),
                muted: hex(0xa4a8b3),
            },
            "ink" => Theme {
                background: Some(hex(0xffffff)),
                line: hex(0x000000),
                text: hex(0x000000),
                fill: hex(0xffffff),
                accept: hex(0x000000),
                accept_fill: hex(0xffffff),
                reject: hex(0x000000),
                active: hex(0x000000),
                on_active: hex(0xffffff),
                muted: hex(0xa0a0a0),
            },
            "night" => Theme {
                background: Some(hex(0x131417)),
                line: hex(0xb3b7c2),
                text: hex(0xf3f3f5),
                fill: hex(0x23262d),
                accept: hex(0x5fd6a8),
                accept_fill: hex(0x17382e),
                reject: hex(0xff8073),
                active: hex(0x8fb0ff),
                on_active: hex(0x10131c),
                muted: hex(0x6f7380),
            },
            "blueprint" => Theme {
                background: Some(hex(0x1d4c9f)),
                line: hex(0xdbe7ff),
                text: hex(0xffffff),
                fill: hex(0x2a5db6),
                accept: hex(0xffffff),
                accept_fill: hex(0x3f74d1),
                reject: hex(0xffb8a8),
                active: hex(0xffe27a),
                on_active: hex(0x163c80),
                muted: hex(0x8fb0e6),
            },
            _ => return None,
        })
    }
}
