//! The check tool: one HTML file in which people type input and watch the
//! machine run on it. The file loads nothing, so it works from disk, in a
//! notebook and offline.

use std::fmt::Write;

use crate::diagram::Diagram;
use crate::machine::{Machine, EPSILON};
use crate::stage::{CELL, DOT, LANDING, PULSE, RISE};
use crate::style::{Theme, STROKE};
use crate::svg::{self, escape, Ink};
use crate::timeline;

const PAGE: &str = include_str!("player/page.html");
const STYLE: &str = include_str!("player/page.css");
const SCRIPT: &str = concat!(include_str!("player/run.js"), "\n", include_str!("player/page.js"));

/// Family, style and file of every typeface on the page. The files hold
/// ASCII and a few signs; other characters fall back to a system font.
const FONTS: [(&str, &str, &[u8]); 3] = [
    ("STIX Two", "italic", include_bytes!("../assets/fonts/ui-italic.woff2")),
    ("STIX Two", "normal", include_bytes!("../assets/fonts/ui-roman.woff2")),
    ("JetBrains Mono", "normal", include_bytes!("../assets/fonts/ui-mono.woff2")),
];

/// A single-file page for running inputs through a machine by hand.
pub fn page(
    machine: &Machine,
    diagram: &Diagram,
    theme: &Theme,
    inputs: &[Vec<&str>],
    title: &str,
) -> Vec<u8> {
    let mut page = String::with_capacity(96 * 1024);
    for part in PAGE.split("{{") {
        let Some((slot, rest)) = part.split_once("}}") else {
            page += part;
            continue;
        };
        match slot {
            "title" => page += &escape(title),
            "icon" => page += &icon(theme),
            "fonts" => fonts(&mut page),
            "theme" => colors(&mut page, theme),
            "style" => page += STYLE,
            "drawing" => page += &drawing(machine, diagram, theme),
            "data" => data(&mut page, machine, inputs),
            "script" => page += SCRIPT,
            _ => unreachable!("the page has no slot named {slot}"),
        }
        page += rest;
    }
    page.into_bytes()
}

/// An accepting state in the colours of the theme.
fn icon(theme: &Theme) -> String {
    let icon = format!(
        "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 16 16' fill='{}' stroke='{}' stroke-width='1.5'>\
         <circle cx='8' cy='8' r='7'/><circle cx='8' cy='8' r='4'/></svg>",
        theme.accept_fill, theme.accept
    );
    icon.replace('#', "%23").replace('<', "%3C").replace('>', "%3E")
}

fn fonts(page: &mut String) {
    for (family, style, file) in FONTS {
        let _ = write!(
            page,
            "@font-face {{ font-family: \"{family}\"; font-style: {style}; src: url(data:font/woff2;base64,"
        );
        base64(page, file);
        *page += ") format(\"woff2\"); }\n";
    }
}

fn base64(out: &mut String, bytes: &[u8]) {
    const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    for chunk in bytes.chunks(3) {
        let group =
            chunk.iter().fold(0, |sum, &byte| sum << 8 | byte as usize) << (8 * (3 - chunk.len()));
        for i in 0..4 {
            out.push(if i <= chunk.len() {
                DIGITS[group >> (18 - 6 * i) & 63] as char
            } else {
                '='
            });
        }
    }
}

fn colors(page: &mut String, theme: &Theme) {
    // Light text means a dark page, also when the page is transparent.
    let scheme = if theme.text.is_light() { "dark" } else { "light" };
    let background = theme.background.map_or("transparent".into(), |c| c.to_string());
    let _ = write!(
        page,
        ":root {{ color-scheme: {scheme}; --background: {background}; --cell: {CELL}px; --rise: {RISE}px;"
    );
    for (name, color) in [
        ("line", theme.line),
        ("text", theme.text),
        ("fill", theme.fill),
        ("accept", theme.accept),
        ("reject", theme.reject),
        ("active", theme.active),
        ("on-active", theme.on_active),
        ("muted", theme.muted),
    ] {
        let _ = write!(page, " --{name}: {color};");
    }
    for (name, share) in [("edge", 50), ("wash", 9)] {
        let _ =
            write!(page, " --{name}: color-mix(in srgb, {} {share}%, transparent);", theme.line);
    }
    *page += " }";
}

/// The still drawing, plus layers for the script: the pulse of every line
/// and a lit copy of every state.
fn drawing(machine: &Machine, diagram: &Diagram, theme: &Theme) -> String {
    let (w, h) = (diagram.width, diagram.height);
    let mut ink = Ink::with_capacity(8192 + diagram.nodes.len() * 600 + diagram.lines.len() * 300);
    ink.str(&format!(
        "<svg id=\"drawing\" viewBox=\"0 0 {w} {h}\" style=\"--width:{w};--height:{h}\" role=\"img\" aria-label=\"{}\">\n",
        svg::describe(diagram)
    ));
    ink.shapes(diagram.type_.glyphs.iter());
    svg::arrows(&mut ink, diagram, theme);
    ink.str(&format!(
        "<g id=\"pulses\" fill=\"none\" stroke=\"{}\" stroke-width=\"{PULSE}\" stroke-linecap=\"round\">\n",
        theme.active
    ));
    for line in &diagram.lines {
        ink.str("<path pathLength=\"1\" d=\"");
        ink.curve(line);
        ink.str("\"/>\n");
    }
    ink.str("</g>\n");
    svg::states(&mut ink, machine, diagram, theme);
    ink.str(&format!("<g id=\"glow\" stroke-width=\"{STROKE}\">\n"));
    for (state, &accepts) in machine.accepting.iter().enumerate() {
        ink.str(if accepts { "<g class=\"accepting\">" } else { "<g>" });
        svg::lit(&mut ink, diagram, state, accepts, theme);
        ink.str("</g>\n");
    }
    ink.str("</g>\n</svg>");
    String::from_utf8(ink.finish()).expect("drawings are text")
}

/// Everything the script needs to know, as JSON.
fn data(page: &mut String, machine: &Machine, inputs: &[Vec<&str>]) {
    let long = |symbol: &str| symbol.chars().nth(1).is_some();
    let words = machine.symbols.iter().any(long) || inputs.iter().flatten().any(|s| long(s));
    *page += "{\"machine\":";
    machine_json(page, machine);
    *page += ",\"inputs\":";
    list(page, inputs, |page, input| list(page, input, |page, symbol| string(page, symbol)));
    let _ = write!(page, ",\"words\":{words},\"timing\":");
    timing_json(page);
    page.push('}');
}

fn machine_json(page: &mut String, machine: &Machine) {
    *page += "{\"states\":";
    list(page, machine.states.iter(), string);
    *page += ",\"symbols\":";
    list(page, machine.symbols.iter(), string);
    let start = machine.start.map_or("null".into(), |s| s.to_string());
    let _ = write!(page, ",\"start\":{start},\"accepting\":");
    let accepting = machine.accepting.iter().enumerate().filter(|(_, &accepts)| accepts);
    list(page, accepting, |page, (state, _)| *page += &state.to_string());
    *page += ",\"wires\":";
    list(page, machine.wires(), |page, wire| {
        let _ = write!(page, "[{},{},", wire.from, wire.to);
        list(page, wire.symbols.iter(), |page, &symbol| {
            *page += &if symbol == EPSILON { "-1".into() } else { symbol.to_string() };
        });
        page.push(']');
    });
    page.push('}');
}

fn timing_json(page: &mut String) {
    let _ = write!(
        page,
        "{{\"opening\":{},\"travel\":{},\"rest\":{},\"closing\":{},\"longest\":{},\"fadeOut\":{},\"fadeIn\":{},\
         \"tailLag\":{},\"verdict\":{},\"dot\":{DOT},\"landing\":{LANDING}}}",
        timeline::OPENING,
        timeline::TRAVEL,
        timeline::REST,
        timeline::CLOSING,
        timeline::LONGEST,
        timeline::FADE_OUT,
        timeline::FADE_IN,
        timeline::TAIL_LAG,
        timeline::VERDICT,
    );
}

fn list<T>(
    page: &mut String,
    items: impl IntoIterator<Item = T>,
    mut write: impl FnMut(&mut String, T),
) {
    page.push('[');
    for (i, item) in items.into_iter().enumerate() {
        if i > 0 {
            page.push(',');
        }
        write(page, item);
    }
    page.push(']');
}

/// Writes a JSON string that is also safe inside a script element.
fn string(page: &mut String, text: &str) {
    page.push('"');
    for c in text.chars() {
        match c {
            '"' | '\\' | '<' | '>' | '&' | '\u{2028}' | '\u{2029}' | '\0'..='\x1f' => {
                let _ = write!(page, "\\u{:04x}", c as u32);
            }
            _ => page.push(c),
        }
    }
    page.push('"');
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;
    use std::process::{Command, Stdio};

    use super::*;
    use crate::animate::tests::assert_well_formed;
    use crate::timeline::Timeline;
    use crate::trace::Trace;

    fn show(machine: &Machine, inputs: &[Vec<&str>], title: &str) -> String {
        let theme = Theme::named("paper").unwrap();
        String::from_utf8(page(machine, &Diagram::new(machine), &theme, inputs, title)).unwrap()
    }

    /// The part of `page` between two markers.
    fn between<'a>(page: &'a str, open: &str, close: &str) -> &'a str {
        let (_, rest) = page.split_once(open).unwrap();
        rest.split_once(close).unwrap().0
    }

    #[test]
    fn hostile_names_stay_text() {
        let evil = "</script><!--<img src=x onerror=alert(1)>\u{2028}\"\\{{data}}";
        let mut machine = Machine::default();
        machine.set_start(evil);
        machine.arrow(evil, evil, evil);
        let page = show(&machine, &[vec![evil]], evil);
        assert_eq!(page.matches("</script>").count(), 2);
        assert!(!page.contains("<!--") && !page.contains("<img"));
        let data = between(&page, "id=\"data\">", "</script>");
        assert!(!data.contains('\u{2028}'));
        assert!(data.contains(r#"\u003c/script\u003e\u003c!--"#));
        // What the title says about slots is left alone.
        assert!(between(&page, "<h1>", "</h1>").ends_with("{{data}}"));
    }

    #[test]
    fn loads_nothing() {
        let mut machine = Machine::default();
        machine.set_start("a");
        machine.arrow("a", "x", "b");
        let page = show(&machine, &[], "").replace("http://www.w3.org/2000/svg", "");
        assert!(!page.contains("http:") && !page.contains("https:") && !page.contains("@import"));
        assert_eq!(page.matches("url(").count(), page.matches("url(data:").count());
        assert_eq!(
            page.matches("href=\"").count(),
            page.matches("href=\"#").count() + 1,
            "only the icon"
        );
    }

    #[test]
    fn odd_machines_make_pages() {
        let mut stranded = Machine::default();
        stranded.arrow("a", "x", "b");
        for machine in [Machine::default(), stranded] {
            let page = show(&machine, &[vec![], vec!["x"]], "");
            assert_well_formed(&format!(
                "<svg{}</svg>",
                between(&page, "<svg id=\"drawing\"", "</svg>")
            ));
            assert!(page.contains("\"start\":null"));
        }
    }

    #[test]
    fn encodes_base64() {
        for (bytes, text) in
            [("", ""), ("f", "Zg=="), ("fo", "Zm8="), ("foo", "Zm9v"), ("foob", "Zm9vYg==")]
        {
            let mut out = String::new();
            base64(&mut out, bytes.as_bytes());
            assert_eq!(out, text);
        }
    }

    /// The script on the page repeats [`Trace`] and [`Timeline`]. This runs
    /// both on random machines; it needs `node` and passes without it.
    #[test]
    fn script_agrees_with_engine() {
        let mut seed = 20u32;
        let mut below = |n: u32| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed % n
        };
        let mut cases = String::new();
        for _ in 0..2000 {
            let mut machine = Machine::default();
            let states = 1 + below(7);
            for s in 0..states {
                machine.state(&format!("q{s}"));
                if below(3) == 0 {
                    machine.set_accepting(&format!("q{s}"));
                }
            }
            if below(20) > 0 {
                machine.set_start(&format!("q{}", below(states)));
            }
            for _ in 0..below(4 * states) {
                let symbol = ["a", "b", "c", "ε"][below(4) as usize];
                machine.arrow(
                    &format!("q{}", below(states)),
                    symbol,
                    &format!("q{}", below(states)),
                );
            }
            let input: Vec<&str> =
                (0..below(9)).map(|_| ["a", "b", "c", "a", "b", "z"][below(6) as usize]).collect();
            let ids: Vec<Option<u32>> = input.iter().map(|s| machine.symbols.get(s)).collect();
            case(&mut cases, &machine, &input, &Trace::new(&machine, &machine.wires(), &ids));
        }

        let script = concat!(env!("CARGO_MANIFEST_DIR"), "/src/player/check.mjs");
        let Ok(mut node) = Command::new("node").arg(script).stdin(Stdio::piped()).spawn() else {
            eprintln!("skipped: node is not installed");
            return;
        };
        node.stdin.take().unwrap().write_all(cases.as_bytes()).unwrap();
        assert!(node.wait().unwrap().success());
    }

    /// Writes one run, and its frames at moments that sit well inside the
    /// opening, every move and the closing.
    fn case(out: &mut String, machine: &Machine, input: &[&str], trace: &Trace) {
        *out += "{\"machine\":";
        machine_json(out, machine);
        *out += ",\"timing\":";
        timing_json(out);
        *out += ",\"input\":";
        list(out, input, |out, symbol| string(out, symbol));
        let _ = write!(out, ",\"expected\":{{\"start\":{:?},\"moves\":", trace.start);
        list(out, &trace.moves, |out, step| {
            let reads = step.reads.map_or("null".into(), |i| i.to_string());
            let _ = write!(
                out,
                "{{\"reads\":{reads},\"taken\":{:?},\"states\":{:?}}}",
                step.taken, step.states
            );
        });
        let _ =
            write!(out, ",\"read\":{},\"accepted\":{}}},\"moments\":", trace.read, trace.accepted);
        let timeline = Timeline::new(trace, 1.0);
        let step = timeline::TRAVEL + timeline::REST;
        let end = timeline.begin(trace.moves.len());
        let moves =
            (0..trace.moves.len() * 7).map(|i| timeline::OPENING + step * (i as f32 + 0.5) / 7.0);
        let moments =
            [0.0, timeline::OPENING / 2.0].into_iter().chain(moves).chain([end + 0.1, end + 1.0]);
        list(out, moments, |out, time| {
            let frame = timeline.frame(time);
            let _ = write!(out, "{{\"time\":{time},\"glow\":");
            list(out, &frame.glow, |out, (state, amount)| {
                let _ = write!(out, "[{state},{amount}]");
            });
            *out += ",\"pulses\":";
            list(out, &frame.pulses, |out, (wire, tail, head)| {
                let _ = write!(out, "[{wire},{tail},{head}]");
            });
            let _ = write!(out, ",\"head\":{},\"verdict\":{}}}", frame.head, frame.verdict);
        });
        *out += "}\n";
    }
}
