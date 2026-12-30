//! What other plugins use of the splines plugin (`pulsar.splines`).
//!
//! - The values a spline is made of ([`SplinePoint`], [`CurveAlgorithm`]).
//! - The curve itself ([`Curve`]): evaluating it, without the component.
//! - Its arc length ([`ArcTable`]): where a distance along the curve is.
//! - A spline object in the world ([`SplineFrame`]), measured once for all who
//!   ride it, and holding an object on it ([`SplineFrame::place`]).
//! - The component's properties ([`SplineCurve`]), read at the cost of one's
//!   own component.
//!
//! A user that rides a spline object asks for its [`SplineFrame`]. One that
//! needs the points themselves reads them through [`SplineCurve`] and borrows
//! them as a [`Curve`].

use engine_class_derive::engine_class;
use glam::Vec3;
use pulsar_reflection::{ReflectError, ReflectResult, Reflectable, pulsar_type};
use serde::{Deserialize, Deserializer, Serialize};

mod arc;
pub use arc::ArcTable;
mod frame;
pub use frame::{SplineFrame, SplineOrient};

pulsar_world_registry::component_api! {
    /// A spline's curve, in its object's local space.
    pub struct SplineCurve for "SplineComponent" {
        pub points: Vec<SplinePoint>,
        pub algorithm: CurveAlgorithm,
        pub closed: bool,
        pub resolution: u32,
        pub tension: f32,
    }
}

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

/// A borrowed curve: what evaluating a spline needs.
#[derive(Clone, Copy, Debug)]
pub struct Curve<'a> {
    pub points: &'a [SplinePoint],
    pub algorithm: CurveAlgorithm,
    pub closed: bool,
    pub tension: f32,
}

impl Curve<'_> {
    pub fn segment_count(&self) -> usize {
        if self.points.len() < 2 {
            0
        } else if self.closed {
            self.points.len()
        } else {
            self.points.len() - 1
        }
    }

    /// The control point at `index`, wrapped or clamped as the curve is.
    pub fn position(&self, index: isize) -> Vec3 {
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
}
