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
pub use splines_api::{Curve, CurveAlgorithm, RegisteredSplinePoint, SplinePoint};

pub const SPLINE_CLASS_NAME: &str = "SplineComponent";

/// Most control points a curve may hold.
pub const MAX_SPLINE_POINTS: usize = 4096;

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

    /// The curve, as the api crate evaluates it.
    pub fn curve(&self) -> Curve<'_> {
        Curve {
            points: &self.points,
            algorithm: self.algorithm,
            closed: self.closed,
            tension: self.tension,
        }
    }

    pub fn segment_count(&self) -> usize {
        self.curve().segment_count()
    }

    fn position(&self, index: isize) -> Vec3 {
        self.curve().position(index)
    }

    /// The point at `t` in `[0, 1]` along the whole curve, in local space.
    pub fn evaluate(&self, t: f32) -> [f32; 3] {
        self.curve().evaluate(t)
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

    /// Puts a copy of the point at `index` right after it. `false` if there is
    /// no such point or the curve is full.
    pub fn duplicate_point(&mut self, index: usize) -> bool {
        if self.points.len() >= MAX_SPLINE_POINTS {
            return false;
        }
        let Some(point) = self.points.get(index).cloned() else {
            return false;
        };
        self.points.insert(index + 1, point);
        true
    }

    /// Removes the point at `index`. `false` if there is no such point.
    pub fn delete_point(&mut self, index: usize) -> bool {
        if index >= self.points.len() {
            return false;
        }
        self.points.remove(index);
        true
    }

    /// Makes the incoming handle of the point at `index` match its outgoing
    /// one, so the curve passes through it without a corner. `false` if there
    /// is no such point.
    pub fn mirror_handles(&mut self, index: usize) -> bool {
        let Some(point) = self.points.get_mut(index) else {
            return false;
        };
        point.arrive = point.leave;
        true
    }

    /// Clears both handles of the point at `index`. `false` if there is no
    /// such point.
    pub fn zero_handles(&mut self, index: usize) -> bool {
        let Some(point) = self.points.get_mut(index) else {
            return false;
        };
        point.arrive = [0.; 3];
        point.leave = [0.; 3];
        true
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
