//! When things happen in an animated run. Every painter — raster frames,
//! animated SVG and the browser player — follows these rules.
//!
//! The run opens on the start state. In each move, current states fade out
//! while a pulse runs along every wire that is taken, and the next states
//! light up as the pulses land. The read head then slides on. At the end the
//! states that decide the verdict take its colour.

use crate::trace::Trace;

/// Seconds at normal speed.
pub const OPENING: f32 = 0.6;
pub const TRAVEL: f32 = 0.6;
pub const REST: f32 = 0.25;
pub const CLOSING: f32 = 2.0;
/// Longer runs speed up until they fit.
pub const LONGEST: f32 = 60.0;

/// Fractions of the travel time.
pub const FADE_OUT: f32 = 0.35;
pub const FADE_IN: f32 = 0.72;
/// The pulse is a stretch of wire whose tail starts this much later than
/// its head.
pub const TAIL_LAG: f32 = 0.22;
/// Seconds the verdict takes to appear.
pub const VERDICT: f32 = 0.3;

/// Everything that differs from the still drawing at one moment. All
/// amounts run from 0 to 1.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Frame {
    /// How brightly each current state glows; states not listed are idle.
    pub glow: Vec<(u32, f32)>,
    /// Wires that carry a pulse, with the positions of its tail and head.
    pub pulses: Vec<(u32, f32, f32)>,
    /// Position of the read head in symbols; whole numbers are at rest.
    pub head: f32,
    /// How far the verdict has appeared.
    pub verdict: f32,
}

#[derive(Clone, Debug)]
pub struct Timeline<'a> {
    trace: &'a Trace,
    /// Seconds per second of normal speed.
    pace: f32,
}

/// Slow, fast, slow.
pub fn ease(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

impl<'a> Timeline<'a> {
    pub fn new(trace: &'a Trace, speed: f32) -> Timeline<'a> {
        let natural = OPENING + trace.moves.len() as f32 * (TRAVEL + REST) + CLOSING;
        let pace = 1.0 / speed.max(natural / LONGEST);
        Timeline { trace, pace }
    }

    pub fn trace(&self) -> &'a Trace {
        self.trace
    }

    /// Length of the whole run in seconds.
    pub fn length(&self) -> f32 {
        self.begin(self.trace.moves.len()) + CLOSING * self.pace
    }

    /// When move number `index` sets off.
    pub fn begin(&self, index: usize) -> f32 {
        (OPENING + index as f32 * (TRAVEL + REST)) * self.pace
    }

    /// When the pulses of move number `index` have landed.
    pub fn land(&self, index: usize) -> f32 {
        self.begin(index) + TRAVEL * self.pace
    }

    /// Whether a final state takes the colour of the verdict. All of them
    /// share a rejection, but only accepting states make an input accepted.
    pub fn decides(&self, accepting: bool) -> bool {
        accepting || !self.trace.accepted
    }

    pub fn pace(&self) -> f32 {
        self.pace
    }

    /// The picture at `time` seconds.
    pub fn frame(&self, time: f32) -> Frame {
        let moves = &self.trace.moves;
        let time = time / self.pace;
        let since = time - OPENING;
        let index = (since / (TRAVEL + REST)).floor();
        if since < 0.0 || index as usize >= moves.len() {
            let done = since >= 0.0;
            let states = if done { self.trace.end() } else { &self.trace.start };
            let closing = since - moves.len() as f32 * (TRAVEL + REST);
            return Frame {
                glow: states.iter().map(|&s| (s, 1.0)).collect(),
                head: if done { self.trace.read as f32 } else { 0.0 },
                verdict: if done { ease(closing / VERDICT) } else { 0.0 },
                ..Frame::default()
            };
        }
        let index = index as usize;
        let step = &moves[index];
        let before = if index == 0 { &self.trace.start } else { &moves[index - 1].states };
        let spent = since - index as f32 * (TRAVEL + REST);
        let t = (spent / TRAVEL).min(1.0);

        // An ε-step adds states without leaving the old ones.
        let stays = |s: &u32| step.reads.is_none() && before.contains(s);
        let mut frame = Frame::default();
        for &state in before {
            let left = if stays(&state) { 1.0 } else { 1.0 - ease(t / FADE_OUT) };
            if left > 0.0 {
                frame.glow.push((state, left));
            }
        }
        let arriving = ease((t - FADE_IN) / (1.0 - FADE_IN));
        if arriving > 0.0 {
            for state in step.states.iter().filter(|s| !stays(s)) {
                match frame.glow.iter_mut().find(|(s, _)| s == state) {
                    Some(glow) => glow.1 = glow.1.max(arriving),
                    None => frame.glow.push((*state, arriving)),
                }
            }
        }
        if t < 1.0 {
            let head = ease(t / (1.0 - TAIL_LAG));
            let tail = ease((t - TAIL_LAG) / (1.0 - TAIL_LAG));
            frame.pulses = step.taken.iter().map(|&wire| (wire, tail, head)).collect();
        }
        let read = moves[..index].iter().filter(|m| m.reads.is_some()).count() as f32;
        let slide = if step.reads.is_some() { ease((spent - TRAVEL) / REST) } else { 0.0 };
        frame.head = read + slide;
        frame
    }
}
