//! A run as an animated SVG. All motion is CSS, so the file loops inside an
//! `<img>`. The markup by itself is the last frame, which is what stays on
//! screen where motion is unwelcome or unsupported.

use std::collections::BTreeMap;
use std::fmt::Write;
use std::hash::Hasher;

use rustc_hash::{FxHashMap, FxHasher};

use crate::diagram::Diagram;
use crate::geom::pt;
use crate::machine::Machine;
use crate::stage::{Stage, CELL, DOT, HEAD_RADIUS, LANDING, PULSE, RISE, STRIP_PAD, STRIP_RADIUS};
use crate::style::{Theme, STROKE};
use crate::svg::{self, Ink};
use crate::timeline::{ease, Timeline, FADE_IN, FADE_OUT, TAIL_LAG, VERDICT};

/// [`ease`] in the words of CSS. The two match exactly.
const EASE: &str = "cubic-bezier(.3333,0,.6667,1)";

/// A run as one self-contained SVG that loops.
pub fn animated_svg(
    machine: &Machine,
    diagram: &Diagram,
    stage: &Stage,
    timeline: &Timeline,
    theme: &Theme,
) -> Vec<u8> {
    let trace = timeline.trace();
    let still = svg::render(machine, diagram, theme);
    // The drawing, the colours, the run, the input and the speed settle
    // everything else.
    let mut hasher = FxHasher::default();
    hasher.write(&still);
    hasher.write(format!("{theme:?}{trace:?}").as_bytes());
    stage.cells.iter().for_each(|cell| hasher.write_u32(cell.x.to_bits()));
    stage.type_.glyphs.iter().for_each(|glyph| hasher.write_usize(glyph.key()));
    hasher.write_u32(timeline.pace().to_bits());
    let mut motion = Motion {
        id: format!("r{:07x}", hasher.finish() >> 36),
        length: timeline.length(),
        css: String::new(),
        rules: String::new(),
        known: FxHashMap::default(),
    };

    let mut ink = Ink::with_capacity(still.len() * 2);
    let (w, h) = (stage.width, stage.height);
    let word = if trace.accepted { "accepted" } else { "rejected" };
    ink.str(&format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w}\" height=\"{h}\" viewBox=\"0 0 {w} {h}\" role=\"img\" aria-label=\"{}. This input is {word}.\">\n",
        svg::describe(diagram)
    ));
    let texts = stage.cells.iter().map(|cell| cell.text).chain([stage.word(trace.accepted)]);
    ink.shapes(diagram.type_.glyphs.iter().chain(texts.flat_map(|text| stage.type_.glyphs(text))));
    ink.background(theme);
    ink.str(&format!("<g transform=\"translate({} {})\">\n", stage.origin.x, stage.origin.y));
    svg::arrows(&mut ink, diagram, theme);
    pulses(&mut ink, &mut motion, diagram, timeline, theme);
    svg::states(&mut ink, machine, diagram, theme);
    current(&mut ink, &mut motion, machine, diagram, timeline, theme);
    ink.str("</g>\n");
    tape(&mut ink, &mut motion, stage, timeline, theme);
    outcome(&mut ink, &mut motion, stage, timeline, theme);

    let Motion { id, length, css, rules, .. } = motion;
    ink.str(&format!(
        "<style>\n{css}@media (prefers-reduced-motion:no-preference){{\
         .{id}{{animation:{}s {EASE} infinite}}\
         .{id}c{{animation-timing-function:{EASE},linear}}\
         {rules}}}\n</style>\n</svg>\n",
        short(length, 3)
    ));
    ink.finish()
}

/// Some CSS declarations and the moment they hold.
struct Key {
    at: f32,
    value: String,
    /// The way to the next key, where that is not [`EASE`].
    curve: Option<String>,
}

fn key(at: f32, value: String) -> Key {
    Key { at, value, curve: None }
}

/// The keyframes of the whole file.
struct Motion {
    /// Starts every class and keyframe name, so that several files can share
    /// one page.
    id: String,
    length: f32,
    css: String,
    /// What classes add to the animation they all share.
    rules: String,
    /// Sets of keyframes so far, by content.
    known: FxHashMap<String, usize>,
}

impl Motion {
    /// Defines keyframes and returns their name, or `none` for keys that all
    /// hold one value.
    fn track(&mut self, keys: &[Key]) -> String {
        if keys.windows(2).all(|pair| pair[0].value == pair[1].value) {
            return "none".into();
        }
        let mut body = String::new();
        for run in keys.chunk_by(|a, b| a.value == b.value) {
            let (first, last) = (&run[0], &run[run.len() - 1]);
            body += &self.percent(first.at);
            if run.len() > 1 {
                body.push(',');
                body += &self.percent(last.at);
            }
            let _ = write!(body, "{{{}", last.value);
            if let Some(curve) = &last.curve {
                let _ = write!(body, ";animation-timing-function:{curve}");
            }
            body.push('}');
        }
        let next = self.known.len();
        let number = *self.known.entry(body).or_insert_with_key(|body| {
            let _ = writeln!(self.css, "@keyframes {}{next}{{{body}}}", self.id);
            next
        });
        format!("{}{number}", self.id)
    }

    fn percent(&self, at: f32) -> String {
        short(at / self.length * 100.0, 3) + "%"
    }
}

/// A number with at most `places` decimals and no needless zeros.
fn short(value: f32, places: usize) -> String {
    let scale = 10u64.pow(places as u32);
    let size = (value.abs() as f64 * scale as f64).round() as u64;
    let (whole, part) = (size / scale, size % scale);
    let mut out = String::new();
    if value < 0.0 && size > 0 {
        out.push('-');
    }
    if whole > 0 || part == 0 {
        let _ = write!(out, "{whole}");
    }
    if part > 0 {
        let _ = write!(out, ".{part:0places$}");
        out.truncate(out.trim_end_matches('0').len());
    }
    out
}

/// The CSS curve that follows `f` from `a` to `b`. Exact where `f` is a cubic.
fn follow(f: impl Fn(f32) -> f32, a: f32, b: f32) -> Option<String> {
    const STEP: f32 = 1e-3;
    let slope = |t: f32| (f(t + STEP) - f(t - STEP)) / (2.0 * STEP);
    let third = (b - a) / 3.0 / (f(b) - f(a));
    let (first, second) = (slope(a) * third, 1.0 - slope(b) * third);
    Some(format!("cubic-bezier(.3333,{},.6667,{})", short(first, 3), short(second, 3)))
}

/// The moment at which [`ease`] reaches `value`.
fn unease(value: f32) -> f32 {
    0.5 - ((1.0 - 2.0 * value).asin() / 3.0).sin()
}

/// The pulses: per move and wire, one stretch of the wire and one dot, both
/// made of a single dash. They all share their keyframes and differ in delay.
fn pulses(
    ink: &mut Ink,
    motion: &mut Motion,
    diagram: &Diagram,
    timeline: &Timeline,
    theme: &Theme,
) {
    let moves = &timeline.trace().moves;
    if moves.is_empty() {
        return;
    }
    let mut used: Vec<u32> = moves.iter().flat_map(|step| step.taken.iter().copied()).collect();
    used.sort_unstable();
    used.dedup();
    ink.str("<defs>\n");
    for &wire in &used {
        ink.str(&format!("<path id=\"{}w{wire}\" pathLength=\"1\" d=\"", motion.id));
        ink.curve(&diagram.lines[wire as usize]);
        ink.str("\"/>\n");
    }
    ink.str("</defs>\n");

    // Time in fractions of the way, tail and head in fractions of the wire.
    let way = 1.0 - TAIL_LAG;
    let head = |t: f32| ease(t / way);
    let tail = |t: f32| ease((t - TAIL_LAG) / way);
    let long = |t: f32| head(t) - tail(t);
    let travel = timeline.land(0) - timeline.begin(0);
    let end = motion.length;
    let dash = |t: f32| format!("stroke-dasharray:{} 3", short(long(t), 4));
    let offset = |by: f32| format!("stroke-dashoffset:{}", short(-by, 2));
    let mut stretch: Vec<Key> = [0.0, TAIL_LAG, 0.5, way, 1.0]
        .windows(2)
        .map(|s| Key { at: s[0] * travel, value: dash(s[0]), curve: follow(long, s[0], s[1]) })
        .collect();
    stretch.extend([key(travel, dash(1.0)), key(end, dash(1.0))]);
    let stretch = motion.track(&stretch);
    let trail = motion.track(&[
        key(0.0, offset(0.0)),
        key(TAIL_LAG * travel, offset(0.0)),
        // Waits beyond the end of the wire, where nothing shows.
        Key { at: travel, value: offset(1.0), curve: Some("step-start".into()) },
        key(end, offset(1.5)),
    ]);
    let lead = motion.track(&[
        key(0.0, offset(0.0)),
        key(way * travel, offset(1.0)),
        key(end, offset(1.0)),
    ]);
    let landing = unease(1.0 - LANDING);
    let size = |r: f32| format!("stroke-width:{}", 2.0 * r);
    let shrink = motion.track(&[
        key(0.0, size(DOT)),
        Key { at: landing * way * travel, value: size(DOT), curve: follow(ease, landing, 1.0) },
        key(way * travel, size(0.0)),
        key(end, size(0.0)),
    ]);

    let id = &motion.id;
    let _ = write!(motion.rules, ".{id}s{{animation-name:{stretch},{trail}}}");
    let _ = write!(
        motion.rules,
        ".{id}d{{animation-name:{lead},{shrink}}}.{id}p{{visibility:visible}}"
    );
    ink.str(&format!(
        "<g class=\"{id}p\" visibility=\"hidden\" fill=\"none\" stroke=\"{}\" stroke-width=\"{PULSE}\" stroke-linecap=\"round\" stroke-dasharray=\"0 3\">\n",
        theme.active
    ));
    for (i, step) in moves.iter().enumerate() {
        // Starting in the past keeps the first loop like all others.
        let delay = short(timeline.begin(i) - end, 3);
        for part in ["s", "d"] {
            for wire in &step.taken {
                ink.str(&format!(
                    "<use href=\"#{id}w{wire}\" class=\"{id} {id}{part}\" style=\"animation-delay:{delay}s\"/>\n"
                ));
            }
        }
    }
    ink.str("</g>\n");
}

/// A lit copy of every state that takes part, on top of the still one.
fn current(
    ink: &mut Ink,
    motion: &mut Motion,
    machine: &Machine,
    diagram: &Diagram,
    timeline: &Timeline,
    theme: &Theme,
) {
    let trace = timeline.trace();
    let glow = |amount: u8| format!("opacity:{amount}");
    let mut lit: BTreeMap<u32, Vec<Key>> = BTreeMap::new();
    trace.start.iter().for_each(|&s| lit.entry(s).or_default().push(key(0.0, glow(1))));
    let mut before = &trace.start;
    for (i, step) in trace.moves.iter().enumerate() {
        let (begin, land) = (timeline.begin(i), timeline.land(i));
        let at = |t: f32| begin + (land - begin) * t;
        // An ε-step adds states without leaving the old ones.
        let stays = |s: &u32| step.reads.is_none() && before.binary_search(s).is_ok();
        for state in before.iter().filter(|s| !stays(s)) {
            let keys = lit.entry(*state).or_default();
            keys.extend([key(begin, glow(1)), key(at(FADE_OUT), glow(0))]);
        }
        for state in step.states.iter().filter(|s| !stays(s)) {
            let keys = lit.entry(*state).or_insert_with(|| vec![key(0.0, glow(0))]);
            keys.extend([key(at(FADE_IN), glow(0)), key(land, glow(1))]);
        }
        before = &step.states;
    }

    ink.str(&format!("<g fill=\"{0}\" stroke=\"{0}\" stroke-width=\"{STROKE}\">\n", theme.active));
    let tint = verdict_tint(motion, timeline, theme);
    for (state, mut keys) in lit {
        let last = trace.end().binary_search(&state).is_ok();
        keys.push(key(motion.length, glow(u8::from(last))));
        let track = motion.track(&keys);
        let id = &motion.id;
        let accepts = machine.accepting[state as usize];
        ink.str(&if last && timeline.decides(accepts) {
            let color = theme.verdict(trace.accepted);
            format!("<g class=\"{id}\" style=\"animation-name:{track},{tint}\" fill=\"{color}\" stroke=\"{color}\">")
        } else {
            let hidden = if last { "" } else { " opacity=\"0\"" };
            format!("<g class=\"{id}\" style=\"animation-name:{track}\"{hidden}>")
        });
        svg::lit(ink, diagram, state as usize, accepts, theme);
        ink.str("</g>\n");
    }
    ink.str("</g>\n");
}

/// When the verdict begins to show, and when it is all there.
fn verdict_span(timeline: &Timeline) -> (f32, f32) {
    let begin = timeline.begin(timeline.trace().moves.len());
    (begin, begin + VERDICT * timeline.pace())
}

/// The change from the colour of the run to the colour of its verdict.
fn verdict_tint(motion: &mut Motion, timeline: &Timeline, theme: &Theme) -> String {
    let (begin, done) = verdict_span(timeline);
    let paint = |color| format!("fill:{color};stroke:{color}");
    let color = theme.verdict(timeline.trace().accepted);
    motion.track(&[
        key(0.0, paint(theme.active)),
        key(begin, paint(theme.active)),
        key(done, paint(color)),
        key(motion.length, paint(color)),
    ])
}

fn tape(ink: &mut Ink, motion: &mut Motion, stage: &Stage, timeline: &Timeline, theme: &Theme) {
    let trace = timeline.trace();
    // The read head moves on after every move that reads.
    let slides: Vec<(f32, f32)> = (0..trace.moves.len())
        .filter(|&i| trace.moves[i].reads.is_some())
        .map(|i| (timeline.land(i), timeline.begin(i + 1)))
        .collect();
    let scrolling = scroll(motion, stage, &slides);

    ink.str(&format!(
        "<g transform=\"translate({} {})\">\n<rect x=\"-{STRIP_PAD}\" y=\"-{STRIP_PAD}\" width=\"{}\" height=\"{}\" rx=\"{STRIP_RADIUS}\" fill=\"{}\"/>\n",
        stage.tape.x,
        stage.tape.y,
        stage.tape_width + 2.0 * STRIP_PAD,
        CELL + 2.0 * STRIP_PAD,
        theme.fill
    ));
    ink.str(&format!(
        "<g class=\"{}\" style=\"animation-name:{scrolling}\" transform=\"translate({} 0)\">\n",
        motion.id,
        short(-stage.scroll(trace.read as f32), 2)
    ));
    if stage.empty {
        ink.str(&format!("<g fill=\"{}\">", theme.muted));
        ink.text(stage.type_.glyphs(stage.cells[0].text), pt(CELL / 2.0, CELL / 2.0));
        ink.str("</g>\n");
    } else {
        read_head(ink, motion, stage, timeline, &slides, theme);
        symbols(ink, motion, stage, &slides, theme);
    }
    ink.str("</g>\n</g>\n");
}

fn read_head(
    ink: &mut Ink,
    motion: &mut Motion,
    stage: &Stage,
    timeline: &Timeline,
    slides: &[(f32, f32)],
    theme: &Theme,
) {
    let rests: Vec<(f32, f32)> = (0..=slides.len()).map(|i| stage.head(i as f32)).collect();
    let (x, width) = rests[slides.len()];
    let mut track = |write: fn((f32, f32)) -> String| {
        let mut keys = vec![key(0.0, write(rests[0]))];
        for (i, &(from, to)) in slides.iter().enumerate() {
            keys.extend([key(from, write(rests[i])), key(to, write(rests[i + 1]))]);
        }
        keys.push(key(motion.length, write((x, width))));
        motion.track(&keys)
    };
    let moves = track(|(x, _)| format!("transform:translateX({}px)", short(x, 2)));
    let widens = track(|(_, width)| format!("width:{}px", short(width, 2)));
    // A run that gets stuck leaves the head on the symbol nobody could read.
    let stuck = width > 0.0;
    let (tint, color) = if stuck {
        (verdict_tint(motion, timeline, theme), theme.reject)
    } else {
        ("none".into(), theme.active)
    };
    ink.str(&format!(
        "<rect class=\"{}\" style=\"animation-name:{moves},{widens},{tint}\" transform=\"translate({} 0)\" width=\"{}\" height=\"{CELL}\" rx=\"{HEAD_RADIUS}\" fill=\"{color}\"/>\n",
        motion.id,
        short(x, 2),
        short(width, 2)
    ));
}

/// The input. Each symbol changes colour as the read head arrives and again
/// as it leaves, and dissolves at the ends of a tape that scrolls.
fn symbols(
    ink: &mut Ink,
    motion: &mut Motion,
    stage: &Stage,
    slides: &[(f32, f32)],
    theme: &Theme,
) {
    /// Straight steps per slide that stand in for the curve of a dissolve.
    const STEPS: usize = 6;
    let read = slides.len();
    let rests: Vec<f32> = (0..=read).map(|i| stage.scroll(i as f32)).collect();
    for (i, cell) in stage.cells.iter().enumerate() {
        let mut color = if i == 0 { theme.on_active } else { theme.text };
        let mut colors = vec![(0.0, color)];
        for (slide, after) in [(i.wrapping_sub(1), theme.on_active), (i, theme.muted)] {
            if let Some(&(from, to)) = slides.get(slide) {
                colors.extend([(from, color), (to, after)]);
                color = after;
            }
        }
        colors.push((motion.length, color));
        let colors: Vec<Key> =
            colors.into_iter().map(|(at, c)| key(at, format!("fill:{c}"))).collect();
        let colors = motion.track(&colors);

        let show = |at: f32, scroll: f32| {
            key(at, format!("opacity:{}", short(stage.presence(cell, scroll), 2)))
        };
        // Long before the cell comes into view and long after, nothing changes.
        let hidden = |scroll: f32| stage.presence(cell, scroll) == 0.0;
        let first = rests.partition_point(|&s| s < cell.x && hidden(s)).saturating_sub(1);
        let last = rests.partition_point(|&s| s < cell.x || !hidden(s)).min(read);
        let mut shows = vec![show(0.0, rests[0])];
        for (j, &(from, to)) in slides.iter().enumerate().take(last).skip(first) {
            if stage.presence(cell, rests[j]) != stage.presence(cell, rests[j + 1]) {
                shows.extend((0..=STEPS).map(|k| {
                    let t = k as f32 / STEPS as f32;
                    show(from + (to - from) * t, stage.scroll(j as f32 + ease(t)))
                }));
            }
        }
        shows.push(show(motion.length, rests[read]));
        let shows = motion.track(&shows);

        let id = &motion.id;
        ink.str(&format!("<g fill=\"{color}\""));
        let rest = stage.presence(cell, rests[read]);
        if rest < 1.0 {
            ink.str(&format!(" opacity=\"{}\"", short(rest, 2)));
        }
        if shows != "none" {
            ink.str(&format!(" class=\"{id} {id}c\" style=\"animation-name:{colors},{shows}\">"));
        } else if colors != "none" {
            ink.str(&format!(" class=\"{id}\" style=\"animation-name:{colors}\">"));
        } else {
            ink.str(">");
        }
        ink.text(stage.type_.glyphs(cell.text), pt(cell.x + cell.width / 2.0, CELL / 2.0));
        ink.str("</g>\n");
    }
}

/// The way a long tape moves left. It sets off and stops in the middle of a
/// slide, so those slides are cut in two.
fn scroll(motion: &mut Motion, stage: &Stage, slides: &[(f32, f32)]) -> String {
    let spare = stage.tape_length - stage.tape_width;
    if spare <= 0.0 {
        return "none".into();
    }
    let left =
        |position: f32| format!("transform:translateX({}px)", short(-stage.scroll(position), 2));
    let wanted = |position: f32| {
        let (x, width) = stage.head(position);
        x + width / 2.0 - stage.tape_width / 2.0
    };
    let mut keys = vec![key(0.0, left(0.0))];
    for (i, &(from, to)) in slides.iter().enumerate() {
        let i = i as f32;
        let (a, b) = (wanted(i), wanted(i + 1.0));
        let kinks = [0.0, spare].into_iter().filter(|&edge| a < edge && edge < b);
        let mut stops = vec![0.0];
        stops.extend(kinks.map(|edge| unease((edge - a) / (b - a))));
        stops.push(1.0);
        keys.extend(stops.windows(2).map(|s| Key {
            at: from + (to - from) * s[0],
            value: left(i + ease(s[0])),
            curve: (stops.len() > 2).then(|| follow(ease, s[0], s[1])).flatten(),
        }));
        keys.push(key(to, left(i + 1.0)));
    }
    keys.push(key(motion.length, left(slides.len() as f32)));
    motion.track(&keys)
}

/// The word below the tape.
fn outcome(ink: &mut Ink, motion: &mut Motion, stage: &Stage, timeline: &Timeline, theme: &Theme) {
    let accepted = timeline.trace().accepted;
    let (begin, done) = verdict_span(timeline);
    let show = |amount: u8, rise: f32| format!("opacity:{amount};transform:translateY({rise}px)");
    let track = motion.track(&[
        key(0.0, show(0, RISE)),
        key(begin, show(0, RISE)),
        key(done, show(1, 0.0)),
        key(motion.length, show(1, 0.0)),
    ]);
    ink.str(&format!(
        "<g class=\"{}\" style=\"animation-name:{track}\" fill=\"{}\">",
        motion.id,
        theme.verdict(accepted)
    ));
    ink.text(stage.type_.glyphs(stage.word(accepted)), stage.verdict);
    ink.str("</g>\n");
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::trace::Trace;

    /// Checks that tags nest, attributes are quoted and ids are unique.
    pub(crate) fn assert_well_formed(svg: &str) {
        let mut open = Vec::new();
        let mut ids = Vec::new();
        for part in svg.split('<').skip(1) {
            let (tag, text) = part.split_once('>').expect("a tag that ends");
            assert!(
                !text.contains('>') || open.last() == Some(&"style"),
                "stray bracket in {text}"
            );
            if let Some(name) = tag.strip_prefix('/') {
                assert_eq!(open.pop(), Some(name), "tags nest");
                continue;
            }
            assert_eq!(tag.matches('"').count() % 2, 0, "quotes in {tag}");
            ids.extend(tag.split_once(" id=\"").map(|(_, rest)| rest.split('"').next()));
            if !tag.ends_with('/') {
                open.push(tag.split(' ').next().unwrap());
            }
        }
        assert!(open.is_empty(), "{open:?} stay open");
        let count = ids.len();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), count, "ids are unique");
    }

    fn animate(machine: &Machine, input: &[&str]) -> String {
        let wires = machine.wires();
        let diagram = Diagram::with_wires(machine, &wires);
        let ids: Vec<Option<u32>> = input.iter().map(|s| machine.symbols.get(s)).collect();
        let trace = Trace::new(machine, &wires, &ids);
        let stage = Stage::new(&diagram, input.iter().copied());
        let theme = Theme::named("paper").unwrap();
        String::from_utf8(animated_svg(
            machine,
            &diagram,
            &stage,
            &Timeline::new(&trace, 1.0),
            &theme,
        ))
        .unwrap()
    }

    fn sample() -> Machine {
        let mut machine = Machine::default();
        machine.set_start("s");
        machine.set_accepting("t<&\">");
        machine.arrow("s", "ε", "u");
        machine.arrow("s", "a", "s");
        machine.arrow("u", "b", "t<&\">");
        machine
    }

    #[test]
    fn every_kind_of_run_is_well_formed() {
        let long = ["a"; 40];
        let runs: [&[&str]; 6] =
            [&[], &["b"], &["a", "b"], &["a", "<", "b"], &["a", "long", "b"], &long];
        for input in runs {
            let svg = animate(&sample(), input);
            assert_well_formed(&svg);
            assert!(!svg.replace("http://www.w3.org/2000/svg", "").contains("http"));
            assert!(!svg.contains("NaN") && !svg.replace("infinite", "").contains("inf"));
        }
        assert_well_formed(&animate(&Machine::default(), &["a"]));
        assert_well_formed(&animate(&Machine::default(), &[]));
    }

    #[test]
    fn markup_alone_shows_the_end() {
        let theme = Theme::named("paper").unwrap();
        let accepted = animate(&sample(), &["a", "b"]);
        assert!(accepted.contains("This input is accepted."));
        assert!(accepted.contains(&format!("fill=\"{0}\" stroke=\"{0}\">", theme.accept)));
        assert!(animate(&sample(), &["a"]).contains("This input is rejected."));
    }

    #[test]
    fn names_differ_between_files() {
        let id = |svg: &str| {
            let (_, rest) = svg.split_once("@keyframes ").unwrap();
            rest[..8].to_string()
        };
        assert_ne!(id(&animate(&sample(), &["a"])), id(&animate(&sample(), &["a", "a"])));
        // The fonts draw an empty box for either of these.
        let mut machine = Machine::default();
        machine.set_start("s");
        machine.arrow("s", "中", "t");
        machine.arrow("t", "国", "s");
        let runs = ["中", "国"].map(|symbol| animate(&machine, &[symbol, symbol]));
        assert_ne!(id(&runs[0]), id(&runs[1]));
    }

    #[test]
    fn curves_follow_their_function() {
        assert_eq!(follow(ease, 0.0, 1.0).unwrap().replace(".001", "0").replace(".999", "1"), EASE);
        for value in [0.0, 0.1, 0.5, 0.9, 1.0] {
            assert!((ease(unease(value)) - value).abs() < 1e-5);
        }
        assert_eq!([-0.001, -0.5, 10.0, 0.25].map(|v| short(v, 2)), ["0", "-.5", "10", ".25"]);
    }
}
