//! A run as a film: pictures at a steady pace. From one to the next, only the
//! parts that change are painted again.

use std::ops::Range;

use super::canvas::{Area, Canvas, Pixel};
use super::drawing::Drawing;
use super::{fit, strip, whole, Moment, Scene};
use crate::geom::Rect;
use crate::stage::{Stage, RISE};
use crate::timeline::Timeline;

pub(crate) struct Film<'a> {
    pub scene: Scene<'a>,
    stage: &'a Stage,
    timeline: &'a Timeline<'a>,
    /// Seconds per picture.
    period: f32,
    /// Everything that never changes, already painted.
    ground: Canvas,
    /// An empty drawing of the right size.
    empty: Drawing,
}

impl<'a> Film<'a> {
    pub fn new(
        scene: Scene<'a>,
        stage: &'a Stage,
        timeline: &'a Timeline<'a>,
        scale: f32,
        period: f32,
    ) -> Film<'a> {
        let scale = fit(stage.width, stage.height, scale);
        let empty = Drawing::new(whole(stage.width, stage.height, scale), scale);
        let mut drawing = empty.clone();
        scene.ground(&mut drawing, stage);
        let mut ground = scene.canvas(empty.clip);
        drawing.strips().for_each(|strip| ground.paint(strip));
        Film { scene, stage, timeline, period, ground, empty }
    }

    /// The number of pictures.
    pub fn length(&self) -> u32 {
        ((self.timeline.length() / self.period).round() as u32).max(1)
    }

    /// Cuts a part of the film into stretches of `step` pictures. A reel stands
    /// on its first picture and goes through the later ones, so each stretch
    /// begins on the last picture of the previous one.
    pub fn stretches(&self, part: Range<u32>, step: u32) -> impl Iterator<Item = Range<u32>> {
        let end = part.end;
        part.step_by(step as usize).map(move |first| first..end.min(first + step + 1))
    }

    /// Paints the first of some pictures, ready to go through the others.
    pub fn reel(&self, pictures: Range<u32>) -> Reel<'_> {
        let (mut canvas, mut drawing) = (self.ground.clone(), self.empty.clone());
        let now = self.moment(pictures.start);
        self.scene.moment(&mut drawing, self.stage, &now);
        drawing.strips().for_each(|strip| canvas.paint(strip));
        Reel { film: self, canvas, drawing, now, pictures, old: Vec::new() }
    }

    fn moment(&self, picture: u32) -> Moment {
        self.scene.at(self.timeline, picture as f32 * self.period)
    }

    /// The areas where two moments may differ.
    pub(super) fn differences(&self, before: &Moment, now: &Moment) -> Vec<Area> {
        let mut areas: Vec<Area> = Vec::new();
        if before.frame == now.frame {
            return areas;
        }
        let (scene, stage) = (&self.scene, self.stage);
        let mut add = |area: Rect| {
            let mut area = self.empty.pixels_of(area.grow(1.0));
            // Areas join where that takes no more work than painting both.
            areas.retain(|&other| {
                let both = area.join(other);
                let apart = both.size() > area.size() + other.size();
                if !apart {
                    area = both;
                }
                apart
            });
            if !area.is_empty() {
                areas.push(area);
            }
        };
        let shift =
            |area: Rect| Rect { min: area.min + stage.origin, max: area.max + stage.origin };
        for (i, node) in scene.diagram.nodes.iter().enumerate() {
            if before.looks[i] != now.looks[i] {
                add(shift(node.bounds()));
            }
        }
        for pulse in before.pulses.iter().chain(&now.pulses) {
            add(shift(pulse.bounds()));
        }
        if before.frame.head != now.frame.head || before.head != now.head {
            add(strip(stage));
        }
        if before.frame.verdict != now.frame.verdict {
            let word = stage.word(now.accepted);
            add(Rect::centered(stage.verdict, word.width, word.height * 2.0).grow(RISE));
        }
        areas
    }
}

/// Goes through the pictures of a film one by one.
pub(crate) struct Reel<'a> {
    film: &'a Film<'a>,
    canvas: Canvas,
    drawing: Drawing,
    now: Moment,
    /// The current picture and the ones to come.
    pictures: Range<u32>,
    /// What an area looked like before it was painted again.
    old: Vec<Pixel>,
}

impl Reel<'_> {
    /// The current picture.
    pub fn pixels(&self) -> &[Pixel] {
        &self.canvas.pixels
    }

    /// All of it.
    pub fn area(&self) -> Area {
        self.canvas.area
    }

    /// Moves on to the next picture that looks different, and returns its
    /// number and the area that has changed.
    pub fn next(&mut self) -> Option<(u32, Area)> {
        while self.pictures.start + 1 < self.pictures.end {
            self.pictures.start += 1;
            let now = self.film.moment(self.pictures.start);
            let before = std::mem::replace(&mut self.now, now);
            let areas = self.film.differences(&before, &self.now);
            let changed = areas.into_iter().filter_map(|area| self.paint(area));
            if let Some(area) = changed.reduce(|a, b| a.join(b)) {
                return Some((self.pictures.start, area));
            }
        }
        None
    }

    /// Paints an area again and returns the part that changed.
    fn paint(&mut self, area: Area) -> Option<Area> {
        let canvas = &mut self.canvas;
        self.old.clear();
        for row in area.rows(canvas.area) {
            self.old.extend_from_slice(&canvas.pixels[row.clone()]);
            canvas.pixels[row.clone()].copy_from_slice(&self.film.ground.pixels[row]);
        }
        self.drawing.begin(area);
        self.film.scene.moment(&mut self.drawing, self.film.stage, &self.now);
        self.drawing.strips().for_each(|strip| canvas.paint(strip));

        let rows = area.rows(canvas.area).zip(self.old.chunks_exact(area.width()));
        let changed = rows.zip(area.top..).filter_map(|((row, old), top)| {
            let new = &canvas.pixels[row];
            let mut differ = old.iter().zip(new).map(|(old, new)| old != new);
            let left = area.left + differ.clone().position(|differs| differs)?;
            let right = area.left + differ.rposition(|differs| differs)? + 1;
            Some(Area { left, top, right, bottom: top + 1 })
        });
        changed.reduce(|a, b| a.join(b))
    }
}
