//! Points, vectors and cubic curves.

use std::ops::{Add, Mul, Sub};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Point {
    pub x: f32,
    pub y: f32,
}

/// Shorthand for a [`Point`].
pub const fn pt(x: f32, y: f32) -> Point {
    Point { x, y }
}

impl Point {
    /// The unit vector at `angle` radians; y grows downwards.
    pub fn polar(angle: f32) -> Point {
        let (sin, cos) = angle.sin_cos();
        pt(cos, sin)
    }

    pub fn dot(self, other: Point) -> f32 {
        self.x * other.x + self.y * other.y
    }

    pub fn cross(self, other: Point) -> f32 {
        self.x * other.y - self.y * other.x
    }

    pub fn length(self) -> f32 {
        self.dot(self).sqrt()
    }

    pub fn unit(self) -> Point {
        let length = self.length();
        if length > 1e-6 {
            self * (1.0 / length)
        } else {
            pt(1.0, 0.0)
        }
    }

    /// The vector turned a quarter turn: left of travel on screen.
    pub fn normal(self) -> Point {
        pt(self.y, -self.x)
    }

    pub fn angle(self) -> f32 {
        self.y.atan2(self.x)
    }
}

impl Add for Point {
    type Output = Point;
    fn add(self, o: Point) -> Point {
        pt(self.x + o.x, self.y + o.y)
    }
}

impl Sub for Point {
    type Output = Point;
    fn sub(self, o: Point) -> Point {
        pt(self.x - o.x, self.y - o.y)
    }
}

impl Mul<f32> for Point {
    type Output = Point;
    fn mul(self, k: f32) -> Point {
        pt(self.x * k, self.y * k)
    }
}

/// A cubic Bézier curve.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Curve(pub [Point; 4]);

impl Curve {
    pub fn at(&self, t: f32) -> Point {
        let [a, b, c, d] = self.0;
        let u = 1.0 - t;
        a * (u * u * u) + b * (3.0 * u * u * t) + c * (3.0 * u * t * t) + d * (t * t * t)
    }

    pub fn tangent(&self, t: f32) -> Point {
        let [a, b, c, d] = self.0;
        let u = 1.0 - t;
        (b - a) * (3.0 * u * u) + (c - b) * (6.0 * u * t) + (d - c) * (3.0 * t * t)
    }
}

/// An axis-aligned box.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub min: Point,
    pub max: Point,
}

impl Rect {
    pub const EMPTY: Rect = Rect {
        min: pt(f32::INFINITY, f32::INFINITY),
        max: pt(f32::NEG_INFINITY, f32::NEG_INFINITY),
    };

    pub fn centered(center: Point, width: f32, height: f32) -> Rect {
        let half = pt(width / 2.0, height / 2.0);
        Rect { min: center - half, max: center + half }
    }

    pub fn include(&mut self, p: Point) {
        self.min = pt(self.min.x.min(p.x), self.min.y.min(p.y));
        self.max = pt(self.max.x.max(p.x), self.max.y.max(p.y));
    }

    pub fn union(&mut self, other: Rect) {
        self.include(other.min);
        self.include(other.max);
    }

    pub fn grow(self, by: f32) -> Rect {
        Rect { min: self.min - pt(by, by), max: self.max + pt(by, by) }
    }

    pub fn overlaps(&self, o: &Rect) -> bool {
        self.min.x < o.max.x && o.min.x < self.max.x && self.min.y < o.max.y && o.min.y < self.max.y
    }

    pub fn contains(&self, p: Point) -> bool {
        p.x > self.min.x && p.x < self.max.x && p.y > self.min.y && p.y < self.max.y
    }

    pub fn width(&self) -> f32 {
        self.max.x - self.min.x
    }

    pub fn height(&self) -> f32 {
        self.max.y - self.min.y
    }
}
