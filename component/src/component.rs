//! Authored curves as a SceneDB World component.
//!
//! `SplineComponent` owns the curve: its control points, how they are
//! interpolated, and every edit operation the editor's spline tools perform.
//! It hydrates into a typed World value on its object's entity, so the curve
//! saves, loads and replicates with the level like every other component,
//! and the editor's viewports draw it from the World in the renderer's
//! editor debug lines ([`SplineLines`], registered by the plugin's root crate) instead
//! of the UI painting it over the viewport.

#[cfg(feature = "gpu")]
mod lines;
#[cfg(feature = "gpu")]
pub use lines::*;

use engine_class_derive::{engine_class, world_component};
use glam::Vec3;
use pulsar_reflection::{ReflectError, ReflectResult, Reflectable, pulsar_type};
use serde::{Deserialize, Deserializer, Serialize};

pub const SPLINE_CLASS_NAME: &str = "SplineComponent";

/// Most control points a curve may hold.
pub const MAX_SPLINE_POINTS: usize = 4096;

/// How a curve passes through (or near) its control points.
#[derive(Clone, Copy, Debug, Default, Serialize, PartialEq, Eq, Hash, Reflectable)]
pub enum CurveAlgorithm {
    /// Straight segments between points.
    Linear,
    /// Smooth curve through every point; tangents follow the neighbours.
    #[default]
    CatmullRom,
    /// Cubic Bézier; each point's handles shape the segments beside it.
    Bezier,
    /// Cubic Hermite; each point's tangents are used as authored.
    Hermite,
    /// Uniform cubic B-spline; smooth, approximates rather than touches the
    /// inner points.
    BSpline,
}

impl CurveAlgorithm {
    pub const ALL: [Self; 5] = [
        Self::Linear,
        Self::CatmullRom,
        Self::Bezier,
        Self::Hermite,
        Self::BSpline,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Linear => "Linear",
            Self::CatmullRom => "CatmullRom",
            Self::Bezier => "Bezier",
            Self::Hermite => "Hermite",
            Self::BSpline => "BSpline",
        }
    }
}

/// Accepts the variant name (serde's form) and the variant index (the
/// reflection JSON form), as `ObjectMovability` does.
impl<'de> Deserialize<'de> for CurveAlgorithm {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Repr {
            Name(String),
            Index(u64),
        }
        let parsed = match Repr::deserialize(deserializer)? {
            Repr::Name(name) => Self::ALL
                .into_iter()
                .find(|a| a.name().eq_ignore_ascii_case(&name)),
            Repr::Index(index) => Self::ALL.get(index as usize).copied(),
        };
        parsed.ok_or_else(|| serde::de::Error::custom("unknown curve algorithm"))
    }
}

/// One control point, in the owning object's local space.
#[engine_class(no_register, default, clone, debug, serialize, deserialize)]
pub struct SplinePoint {
    #[property]
    pub position: [f32; 3],
    /// Incoming tangent (Bézier/Hermite).
    #[property]
    #[serde(default)]
    pub arrive: [f32; 3],
    /// Outgoing tangent (Bézier/Hermite).
    #[property]
    #[serde(default)]
    pub leave: [f32; 3],
}

impl SplinePoint {
    pub fn new(position: [f32; 3]) -> Self {
        Self {
            position,
            arrive: [0.; 3],
            leave: [0.; 3],
        }
    }
}

impl PartialEq for SplinePoint {
    fn eq(&self, other: &Self) -> bool {
        self.position == other.position && self.arrive == other.arrive && self.leave == other.leave
    }
}

fn serialize_spline_point_json(value: &SplinePoint) -> ReflectResult<serde_json::Value> {
    serde_json::to_value(value).map_err(|e| ReflectError::SerializationFailed(e.to_string()))
}

fn deserialize_spline_point_json(value: serde_json::Value) -> ReflectResult<SplinePoint> {
    serde_json::from_value(value).map_err(|e| ReflectError::DeserializationFailed(e.to_string()))
}

#[pulsar_type(
    serialize_json_with = serialize_spline_point_json,
    deserialize_json_with = deserialize_spline_point_json
)]
pub type RegisteredSplinePoint = SplinePoint;

/// A curve through control points in its object's local space.
#[engine_class(category = "Gameplay", clone, debug, serialize, deserialize)]
pub struct SplineComponent {
    #[property]
    #[serde(default)]
    pub points: Vec<SplinePoint>,
    #[property]
    #[serde(default)]
    pub algorithm: CurveAlgorithm,
    /// Joins the last point back to the first.
    #[property]
    #[serde(default)]
    pub closed: bool,
    /// Samples per segment when the curve is drawn or measured.
    #[property(min = 4.0, max = 128.0, step = 1.0)]
    #[serde(default = "default_resolution")]
    pub resolution: u32,
    /// Catmull-Rom tightness: 0 is the standard curve, 1 straight lines.
    #[property(min = 0.0, max = 1.0, step = 0.01)]
    #[serde(default)]
    pub tension: f32,
}

fn default_resolution() -> u32 {
    24
}

impl Default for SplineComponent {
    fn default() -> Self {
        Self {
            points: Vec::new(),
            algorithm: CurveAlgorithm::CatmullRom,
            closed: false,
            resolution: default_resolution(),
            tension: 0.,
        }
    }
}

impl PartialEq for SplineComponent {
    fn eq(&self, other: &Self) -> bool {
        self.points == other.points
            && self.algorithm == other.algorithm
            && self.closed == other.closed
            && self.resolution == other.resolution
            && self.tension == other.tension
    }
}

impl SplineComponent {
    /// Whether every value is finite and the point count is within bounds,
    /// so the curve is safe to evaluate and store.
    pub fn is_valid(&self) -> bool {
        self.points.len() <= MAX_SPLINE_POINTS
            && self.tension.is_finite()
            && self.points.iter().all(|p| {
                p.position
                    .iter()
                    .chain(&p.arrive)
                    .chain(&p.leave)
                    .all(|v| v.is_finite())
            })
    }

    pub fn segment_count(&self) -> usize {
        if self.points.len() < 2 {
            0
        } else if self.closed {
            self.points.len()
        } else {
            self.points.len() - 1
        }
    }

    fn position(&self, index: isize) -> Vec3 {
        let n = self.points.len() as isize;
        let i = if self.closed {
            index.rem_euclid(n)
        } else {
            index.clamp(0, n - 1)
        };
        Vec3::from_array(self.points[i as usize].position)
    }

    /// The point at `t` in `[0, 1]` along the whole curve, in local space.
    pub fn evaluate(&self, t: f32) -> [f32; 3] {
        if self.points.is_empty() {
            return [0.; 3];
        }
        if self.points.len() == 1 {
            return self.points[0].position;
        }
        let t = t.clamp(0., 1.);
        if self.algorithm == CurveAlgorithm::BSpline && !self.closed {
            return self.de_boor(t).to_array();
        }
        let count = self.segment_count();
        let scaled = t * count as f32;
        let i = (scaled as usize).min(count - 1);
        let u = scaled - i as f32;
        let a = self.position(i as isize);
        let b = self.position(i as isize + 1);
        let prev = self.position(i as isize - 1);
        let next = self.position(i as isize + 2);
        let u2 = u * u;
        let u3 = u2 * u;
        let value = match self.algorithm {
            CurveAlgorithm::Linear => a.lerp(b, u),
            CurveAlgorithm::Bezier => {
                let p = a + Vec3::from_array(self.points[i].leave);
                let q = b - Vec3::from_array(self.points[(i + 1) % self.points.len()].arrive);
                a * (1. - u).powi(3)
                    + p * 3. * (1. - u).powi(2) * u
                    + q * 3. * (1. - u) * u2
                    + b * u3
            }
            CurveAlgorithm::CatmullRom | CurveAlgorithm::Hermite => {
                let (m0, m1) = if self.algorithm == CurveAlgorithm::CatmullRom {
                    (
                        (b - prev) * (1. - self.tension) * 0.5,
                        (next - a) * (1. - self.tension) * 0.5,
                    )
                } else {
                    (
                        Vec3::from_array(self.points[i].leave),
                        Vec3::from_array(self.points[(i + 1) % self.points.len()].arrive),
                    )
                };
                a * (2. * u3 - 3. * u2 + 1.)
                    + m0 * (u3 - 2. * u2 + u)
                    + b * (-2. * u3 + 3. * u2)
                    + m1 * (u3 - u2)
            }
            CurveAlgorithm::BSpline => {
                (prev * (1. - u).powi(3)
                    + a * (3. * u3 - 6. * u2 + 4.)
                    + b * (-3. * u3 + 3. * u2 + 3. * u + 1.)
                    + next * u3)
                    / 6.
            }
        };
        value.to_array()
    }

    // Open uniform B-spline with clamped end knots, degree capped at cubic.
    // Knots are computed, not stored, and the span is found directly, so a
    // sample costs the same whatever the point count (Pulsar-Native#995:
    // the knot vector and span scan made sampling quadratic in points).
    fn de_boor(&self, t: f32) -> Vec3 {
        let n = self.points.len();
        let degree = 3.min(n - 1);
        let interior = (n - degree) as f32;
        let knot = |i: usize| -> f32 {
            if i <= degree {
                0.
            } else if i >= n {
                1.
            } else {
                (i - degree) as f32 / interior
            }
        };
        // The span k with knot(k) <= t < knot(k + 1), clamped to the last
        // one at t = 1.
        let span = (degree + (t * interior) as usize).min(n - 1);
        let mut d = [Vec3::ZERO; 4];
        for (j, slot) in d.iter_mut().enumerate().take(degree + 1) {
            *slot = self.position((span - degree + j) as isize);
        }
        for r in 1..=degree {
            for j in (r..=degree).rev() {
                let i = span - degree + j;
                let denominator = knot(i + degree - r + 1) - knot(i);
                let alpha = if denominator > 0. {
                    (t - knot(i)) / denominator
                } else {
                    0.
                };
                d[j] = d[j - 1].lerp(d[j], alpha);
            }
        }
        d[degree]
    }

    /// The curve as a polyline: `resolution` samples per segment.
    pub fn samples(&self) -> Vec<[f32; 3]> {
        if self.points.len() < 2 {
            return self.points.iter().map(|p| p.position).collect();
        }
        let count = (self.segment_count() * self.resolution.clamp(4, 128) as usize).min(32768);
        (0..=count)
            .map(|i| self.evaluate(i as f32 / count as f32))
            .collect()
    }

    pub fn total_length_m(&self) -> f32 {
        self.samples()
            .windows(2)
            .map(|p| Vec3::from(p[0]).distance(Vec3::from(p[1])))
            .sum()
    }

    pub fn auto_tangents(&mut self) {
        let factor = if self.algorithm == CurveAlgorithm::Bezier {
            1. / 6.
        } else {
            0.5
        };
        let tangents: Vec<_> = (0..self.points.len())
            .map(|i| {
                ((self.position(i as isize + 1) - self.position(i as isize - 1))
                    * factor
                    * (1. - self.tension))
                    .to_array()
            })
            .collect();
        for (p, t) in self.points.iter_mut().zip(tangents) {
            p.arrive = t;
            p.leave = t;
        }
    }

    pub fn reverse(&mut self) {
        self.points.reverse();
        for p in &mut self.points {
            let arrive = p.arrive;
            p.arrive = p.leave.map(|v| -v);
            p.leave = arrive.map(|v| -v);
        }
    }

    /// Split a segment. Manual cubic curves retain their exact shape.
    pub fn insert_at(&mut self, t: f32) -> Option<usize> {
        let count = self.segment_count();
        if count == 0 || self.points.len() >= MAX_SPLINE_POINTS {
            return None;
        }
        let scaled = t.clamp(0., 1.) * count as f32;
        let i = (scaled as usize).min(count - 1);
        let u = (scaled - i as f32).clamp(0.001, 0.999);
        let j = (i + 1) % self.points.len();
        let mut p = SplinePoint::new(self.evaluate((i as f32 + u) / count as f32));
        if matches!(
            self.algorithm,
            CurveAlgorithm::Bezier | CurveAlgorithm::Hermite
        ) {
            let factor = if self.algorithm == CurveAlgorithm::Hermite {
                3.
            } else {
                1.
            };
            let a = Vec3::from(self.points[i].position);
            let b = Vec3::from(self.points[j].position);
            let h0 = a + Vec3::from(self.points[i].leave) / factor;
            let h1 = b - Vec3::from(self.points[j].arrive) / factor;
            let q0 = a.lerp(h0, u);
            let q1 = h0.lerp(h1, u);
            let q2 = h1.lerp(b, u);
            let r0 = q0.lerp(q1, u);
            let r1 = q1.lerp(q2, u);
            let mid = r0.lerp(r1, u);
            self.points[i].leave = ((q0 - a) * factor).to_array();
            self.points[j].arrive = ((b - q2) * factor).to_array();
            p.position = mid.to_array();
            p.arrive = ((mid - r0) * factor).to_array();
            p.leave = ((r1 - mid) * factor).to_array();
        }
        self.points.insert(i + 1, p);
        Some(i + 1)
    }

    pub fn smooth(&mut self, strength: f32) {
        let positions: Vec<_> = (0..self.points.len())
            .map(|i| {
                let p = self.position(i as isize);
                if !self.closed && (i == 0 || i + 1 == self.points.len()) {
                    p.to_array()
                } else {
                    p.lerp(
                        (self.position(i as isize - 1) + self.position(i as isize + 1)) * 0.5,
                        strength.clamp(0., 1.),
                    )
                    .to_array()
                }
            })
            .collect();
        for (p, v) in self.points.iter_mut().zip(positions) {
            p.position = v;
        }
        self.auto_tangents();
    }

    pub fn resample(&mut self, count: usize) {
        let samples = self.samples();
        if samples.len() < 2 {
            return;
        }
        let mut distance = vec![0.];
        for p in samples.windows(2) {
            distance.push(distance.last().unwrap() + Vec3::from(p[0]).distance(Vec3::from(p[1])));
        }
        let total = *distance.last().unwrap();
        if total <= f32::EPSILON {
            return;
        }
        let count = count.clamp(2, 512);
        let denominator = if self.closed { count } else { count - 1 };
        self.points = (0..count)
            .map(|i| {
                let target = total * i as f32 / denominator as f32;
                let j = distance
                    .partition_point(|d| *d < target)
                    .clamp(1, samples.len() - 1);
                let delta = distance[j] - distance[j - 1];
                let f = if delta > 0. {
                    (target - distance[j - 1]) / delta
                } else {
                    0.
                };
                SplinePoint::new(
                    Vec3::from(samples[j - 1])
                        .lerp(Vec3::from(samples[j]), f)
                        .to_array(),
                )
            })
            .collect();
        self.auto_tangents();
    }
}

// The World value is the curve; nothing is pushed anywhere else. The
// editor's viewports draw it through `SplineLines` (an editor line set the
// plugin's root crate registers).
#[world_component]
impl SplineComponent {}

