//! A curve measured: where a distance along it is, and which way it goes there.

use super::{Curve, CurveAlgorithm, SplinePoint};
use glam::{Mat3, Vec3};

/// Most samples a table holds.
const MAX_SAMPLES: usize = 32768;

/// A curve sampled with the distance travelled to each sample, under the
/// linear part (rotation and scale) of the spline object's world matrix, so
/// distances are world metres. Positions are offsets from that object's
/// origin: add its world position to them.
///
/// Building costs one evaluation per sample; [`at`](Self::at) is a binary
/// search. Keep it while [`is_of`](Self::is_of) says it is current.
#[derive(Clone, Debug)]
pub struct ArcTable {
    // What it was built from.
    control: Vec<SplinePoint>,
    algorithm: CurveAlgorithm,
    closed: bool,
    tension: f32,
    resolution: u32,
    linear: Mat3,

    samples: Vec<Vec3>,
    distance: Vec<f32>,
}

impl ArcTable {
    /// `resolution` samples per segment (4 to 128).
    pub fn new(curve: &Curve<'_>, resolution: u32, linear: Mat3) -> Self {
        let count = (curve.segment_count() * resolution.clamp(4, 128) as usize).min(MAX_SAMPLES);
        let samples: Vec<Vec3> = if curve.points.len() < 2 {
            curve
                .points
                .iter()
                .map(|p| linear * Vec3::from_array(p.position))
                .collect()
        } else {
            (0..=count)
                .map(|i| linear * Vec3::from_array(curve.evaluate(i as f32 / count as f32)))
                .collect()
        };
        let mut total = 0.0;
        let distance = samples
            .iter()
            .enumerate()
            .map(|(i, p)| {
                if i > 0 {
                    total += p.distance(samples[i - 1]);
                }
                total
            })
            .collect();
        Self {
            control: curve.points.to_vec(),
            algorithm: curve.algorithm,
            closed: curve.closed,
            tension: curve.tension,
            resolution,
            linear,
            samples,
            distance,
        }
    }

    /// Whether the table is still the one [`new`](Self::new) would build.
    pub fn is_of(&self, curve: &Curve<'_>, resolution: u32, linear: Mat3) -> bool {
        self.algorithm == curve.algorithm
            && self.closed == curve.closed
            && self.tension == curve.tension
            && self.resolution == resolution
            && self.linear == linear
            && self.control == curve.points
    }

    /// The curve's length in metres.
    pub fn length(&self) -> f32 {
        self.distance.last().copied().unwrap_or(0.0)
    }

    /// `distance` brought onto the curve: around it when closed, held at its
    /// ends when open.
    pub fn wrap(&self, distance: f32) -> f32 {
        let length = self.length();
        if !distance.is_finite() || length <= 0.0 {
            0.0
        } else if self.closed {
            distance.rem_euclid(length)
        } else {
            distance.clamp(0.0, length)
        }
    }

    /// The point `distance` metres along the curve ([`wrap`](Self::wrap)ped)
    /// and the direction of travel there, zero when the curve has no length.
    /// `None` for a curve with no points.
    pub fn at(&self, distance: f32) -> Option<(Vec3, Vec3)> {
        let last = self.samples.len().checked_sub(1)?;
        if self.length() <= 0.0 {
            return Some((self.samples[0], Vec3::ZERO));
        }
        let distance = self.wrap(distance);
        let next = self
            .distance
            .partition_point(|d| *d < distance)
            .clamp(1, last);
        let from = next - 1;
        let span = self.distance[next] - self.distance[from];
        let f = if span > 0.0 {
            (distance - self.distance[from]) / span
        } else {
            0.0
        };
        let position = self.samples[from].lerp(self.samples[next], f);
        let tangent = self.tangent(from).lerp(self.tangent(next), f);
        Some((position, tangent.normalize_or_zero()))
    }

    /// How far along the curve its nearest point to `offset` is, measured as
    /// [`at`](Self::at) does. `None` for a curve with no points.
    pub fn closest(&self, offset: Vec3) -> Option<f32> {
        self.samples.first()?;
        let mut best = (0.0, self.samples[0].distance_squared(offset));
        for (i, pair) in self.samples.windows(2).enumerate() {
            let along = pair[1] - pair[0];
            let length = along.length_squared();
            let f = if length > 0.0 {
                ((offset - pair[0]).dot(along) / length).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let away = (pair[0] + along * f).distance_squared(offset);
            if away < best.1 {
                best = (
                    self.distance[i] + (self.distance[i + 1] - self.distance[i]) * f,
                    away,
                );
            }
        }
        Some(best.0)
    }

    /// The direction at a sample: from the one before it to the one after.
    fn tangent(&self, i: usize) -> Vec3 {
        let last = self.samples.len() - 1;
        // A closed curve's first and last samples are the same point.
        let before = match i {
            0 if self.closed && last > 0 => last - 1,
            0 => 0,
            _ => i - 1,
        };
        let after = match i {
            _ if i < last => i + 1,
            _ if self.closed && last > 0 => 1,
            _ => last,
        };
        (self.samples[after] - self.samples[before]).normalize_or_zero()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(points: &[[f32; 3]]) -> Vec<SplinePoint> {
        points.iter().map(|p| SplinePoint::new(*p)).collect()
    }

    fn curve(points: &[SplinePoint], closed: bool) -> Curve<'_> {
        Curve {
            points,
            algorithm: CurveAlgorithm::Linear,
            closed,
            tension: 0.0,
        }
    }

    #[test]
    fn distance_is_arc_length_not_the_parameter() {
        // Two segments of very different lengths.
        let points = line(&[[0.0; 3], [1.0, 0.0, 0.0], [11.0, 0.0, 0.0]]);
        let table = ArcTable::new(&curve(&points, false), 16, Mat3::IDENTITY);
        assert!((table.length() - 11.0).abs() < 1e-4);
        let (position, tangent) = table.at(5.5).unwrap();
        assert!(
            position.abs_diff_eq(Vec3::new(5.5, 0.0, 0.0), 1e-3),
            "{position}"
        );
        assert!(tangent.abs_diff_eq(Vec3::X, 1e-5));
        assert_eq!(table.at(-3.0).unwrap().0, Vec3::ZERO);
        assert!(
            table
                .at(99.0)
                .unwrap()
                .0
                .abs_diff_eq(Vec3::new(11.0, 0.0, 0.0), 1e-4)
        );
    }

    #[test]
    fn a_closed_curve_goes_around_and_scale_counts() {
        let points = line(&[[0.0; 3], [1.0, 0.0, 0.0], [1.0, 0.0, 1.0], [0.0, 0.0, 1.0]]);
        let table = ArcTable::new(
            &curve(&points, true),
            8,
            Mat3::from_diagonal(Vec3::splat(2.0)),
        );
        assert!((table.length() - 8.0).abs() < 1e-4);
        let a = table.at(1.0).unwrap().0;
        assert!(table.at(9.0).unwrap().0.abs_diff_eq(a, 1e-4));
        assert!(table.at(-7.0).unwrap().0.abs_diff_eq(a, 1e-4));
    }

    #[test]
    fn a_table_knows_when_it_is_stale() {
        let mut points = line(&[[0.0; 3], [1.0, 0.0, 0.0]]);
        let table = ArcTable::new(&curve(&points, false), 8, Mat3::IDENTITY);
        assert!(table.is_of(&curve(&points, false), 8, Mat3::IDENTITY));
        assert!(!table.is_of(&curve(&points, true), 8, Mat3::IDENTITY));
        points[1].position[0] = 2.0;
        assert!(!table.is_of(&curve(&points, false), 8, Mat3::IDENTITY));
    }

    #[test]
    fn the_closest_point_is_found_by_distance_along() {
        let points = line(&[[0.0; 3], [4.0, 0.0, 0.0], [4.0, 0.0, 4.0]]);
        let table = ArcTable::new(&curve(&points, false), 8, Mat3::IDENTITY);
        assert!((table.closest(Vec3::new(1.0, 3.0, -1.0)).unwrap() - 1.0).abs() < 1e-4);
        assert!((table.closest(Vec3::new(9.0, 0.0, 3.0)).unwrap() - 7.0).abs() < 1e-4);
        assert_eq!(table.closest(Vec3::new(-5.0, 0.0, 0.0)), Some(0.0));
        assert!(
            ArcTable::new(&curve(&[], false), 8, Mat3::IDENTITY)
                .closest(Vec3::ZERO)
                .is_none()
        );
    }

    #[test]
    fn degenerate_curves_have_no_direction() {
        assert!(
            ArcTable::new(&curve(&[], false), 8, Mat3::IDENTITY)
                .at(0.0)
                .is_none()
        );
        let one = line(&[[1.0, 2.0, 3.0]]);
        let table = ArcTable::new(&curve(&one, false), 8, Mat3::IDENTITY);
        assert_eq!(table.at(5.0), Some((Vec3::new(1.0, 2.0, 3.0), Vec3::ZERO)));
    }
}
