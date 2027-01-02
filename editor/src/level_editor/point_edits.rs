//! Single points and their handles, as the spline tools take them: the points
//! of a call and its steps on one point each. The edits themselves are the
//! component's, which the panel's buttons call too.

use anyhow::{Result, anyhow, bail};
use serde::Deserialize;
use serde_json::Value;

use super::state::{SplineData, SplinePoint};
use splines_component::MAX_SPLINE_POINTS;

/// A point as a call gives it: a handle that is `None` was not given.
#[derive(Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct NewPoint {
    position: [f32; 3],
    #[serde(default)]
    arrive: Option<[f32; 3]>,
    #[serde(default)]
    leave: Option<[f32; 3]>,
}

/// The points of the argument `name`, each `[x, y, z]` or
/// `{position, arrive, leave}`.
pub(super) fn parse_points(name: &str, values: Vec<Value>) -> Result<Vec<NewPoint>> {
    values
        .into_iter()
        .enumerate()
        .map(|(i, value)| {
            let point = if value.is_array() {
                serde_json::from_value(value).map(|position| NewPoint {
                    position,
                    arrive: None,
                    leave: None,
                })
            } else {
                serde_json::from_value(value)
            };
            point.map_err(|e| {
                anyhow!(
                    "`{name}[{i}]` is not a point ({e}). Give [x, y, z] or \
                     {{\"position\": [x, y, z], \"arrive\": [x, y, z], \"leave\": [x, y, z]}}. \
                     Nothing was changed."
                )
            })
        })
        .collect()
}

/// Replaces the curve's points with `replace` and adds `append` after them.
///
/// With `tangents`, automatic tangents follow: over every point when the call
/// gives no handle, as drawing by click does on the panel, and otherwise only
/// for the handles that the new points leave out.
pub(super) fn add_points(
    curve: &mut SplineData,
    replace: Option<Vec<NewPoint>>,
    append: Option<Vec<NewPoint>>,
    tangents: bool,
) {
    let replaced = replace.is_some();
    let mut new = replace.unwrap_or_default();
    new.extend(append.unwrap_or_default());
    if !replaced && new.is_empty() {
        return;
    }
    if replaced {
        curve.points.clear();
    }
    let first = curve.points.len();
    curve.points.extend(new.iter().map(|p| SplinePoint {
        position: p.position,
        arrive: p.arrive.unwrap_or_default(),
        leave: p.leave.unwrap_or_default(),
    }));
    if !tangents {
        return;
    }
    if new.iter().all(|p| p.arrive.is_none() && p.leave.is_none()) {
        curve.auto_tangents();
        return;
    }
    let mut automatic = curve.clone();
    automatic.auto_tangents();
    let points = curve.points.iter_mut().zip(automatic.points).skip(first);
    for ((point, automatic), given) in points.zip(&new) {
        if given.arrive.is_none() {
            point.arrive = automatic.arrive;
        }
        if given.leave.is_none() {
            point.leave = automatic.leave;
        }
    }
}

/// One step of `point_edits`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum PointEdit {
    Set {
        index: usize,
        #[serde(default)]
        position: Option<[f32; 3]>,
        #[serde(default)]
        arrive: Option<[f32; 3]>,
        #[serde(default)]
        leave: Option<[f32; 3]>,
    },
    Insert {
        segment: usize,
        share: f32,
    },
    Duplicate {
        index: usize,
    },
    Delete {
        index: usize,
    },
    MirrorHandles {
        index: usize,
    },
    ZeroHandles {
        index: usize,
    },
}

/// Runs the steps in order. On an error `curve` is left half edited, so the
/// caller stores it only after `Ok`.
pub(super) fn apply(curve: &mut SplineData, steps: Vec<Value>) -> Result<()> {
    for (i, step) in steps.into_iter().enumerate() {
        serde_json::from_value(step)
            .map_err(|e| {
                anyhow!(
                    "not a step ({e}). A step is one of set, insert, duplicate, delete, \
                     mirror_handles or zero_handles"
                )
            })
            .and_then(|step| apply_one(curve, step))
            .map_err(|e| anyhow!("`point_edits[{i}]`: {e}. Nothing was changed."))?;
    }
    Ok(())
}

fn apply_one(curve: &mut SplineData, step: PointEdit) -> Result<()> {
    let count = curve.points.len();
    let full = || anyhow!("a spline holds at most {MAX_SPLINE_POINTS} points");
    let no_point = |index: usize| {
        anyhow!("there is no point {index}; the curve has {count} points at this step, from 0")
    };
    let done = match step {
        PointEdit::Set {
            index,
            position,
            arrive,
            leave,
        } => {
            if position.is_none() && arrive.is_none() && leave.is_none() {
                bail!("`set` needs `position`, `arrive` or `leave`");
            }
            let point = curve.points.get_mut(index).ok_or_else(|| no_point(index))?;
            point.position = position.unwrap_or(point.position);
            point.arrive = arrive.unwrap_or(point.arrive);
            point.leave = leave.unwrap_or(point.leave);
            return Ok(());
        }
        PointEdit::Insert { segment, share } => {
            let segments = curve.segment_count();
            if segment >= segments {
                bail!(
                    "there is no segment {segment}; the curve has {segments} segments at this \
                     step, from 0"
                );
            }
            if !(0.001..=0.999).contains(&share) {
                bail!("`share` is between 0.001 and 0.999");
            }
            let t = (segment as f32 + share) / segments as f32;
            return curve.insert_at(t).map(drop).ok_or_else(full);
        }
        PointEdit::Duplicate { index } => {
            if index < count && count >= MAX_SPLINE_POINTS {
                return Err(full());
            }
            (curve.duplicate_point(index), index)
        }
        PointEdit::Delete { index } => (curve.delete_point(index), index),
        PointEdit::MirrorHandles { index } => (curve.mirror_handles(index), index),
        PointEdit::ZeroHandles { index } => (curve.zero_handles(index), index),
    };
    match done {
        (true, _) => Ok(()),
        (false, index) => Err(no_point(index)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::level_editor::state::CurveAlgorithm;
    use serde_json::json;

    fn points(value: Value) -> Vec<NewPoint> {
        parse_points("points", value.as_array().unwrap().clone()).unwrap()
    }

    fn bezier() -> SplineData {
        let mut curve = SplineData {
            algorithm: CurveAlgorithm::Bezier,
            ..SplineData::default()
        };
        add_points(
            &mut curve,
            Some(points(json!([[0, 0, 0], [6, 0, 0], [6, 0, 6]]))),
            None,
            true,
        );
        curve
    }

    fn steps(curve: &mut SplineData, value: Value) -> Result<()> {
        apply(curve, value.as_array().unwrap().clone())
    }

    #[test]
    fn a_point_is_three_numbers_or_an_object() {
        let parsed = points(json!([[1, 2, 3], {"position": [1, 2, 3], "leave": [4, 5, 6]}]));
        assert_eq!(parsed[0].leave, None);
        assert_eq!(parsed[1].leave, Some([4., 5., 6.]));
        assert_eq!(parsed[1].arrive, None);
        for wrong in [
            json!([1, 2]),
            json!({"leave": [1, 2, 3]}),
            json!({"position": [1, 2, 3], "tangent": [1, 2, 3]}),
        ] {
            assert!(parse_points("points", vec![wrong]).is_err());
        }
    }

    #[test]
    fn given_handles_stay_and_the_missing_ones_are_computed() {
        let mut curve = bezier();
        let before = curve.points.clone();
        add_points(
            &mut curve,
            None,
            Some(points(
                json!([{"position": [0, 0, 6], "arrive": [9, 0, 0]}]),
            )),
            true,
        );
        assert_eq!(curve.points[..3], before[..]);
        assert_eq!(curve.points[3].arrive, [9., 0., 0.]);
        assert_ne!(curve.points[3].leave, [0.; 3]);

        // Without a handle in the call every tangent is computed anew.
        curve.points[0].leave = [7.; 3];
        add_points(&mut curve, None, Some(points(json!([[0, 0, 9]]))), true);
        assert_ne!(curve.points[0].leave, [7.; 3]);

        // Appending nothing changes no handle.
        curve.points[0].leave = [7.; 3];
        add_points(&mut curve, None, Some(Vec::new()), true);
        assert_eq!(curve.points[0].leave, [7.; 3]);
    }

    #[test]
    fn steps_count_the_points_left_by_the_steps_before() {
        let mut curve = bezier();
        steps(
            &mut curve,
            json!([
                {"duplicate": {"index": 0}},
                {"set": {"index": 1, "position": [1, 0, 0], "arrive": [1, 1, 1]}},
                {"mirror_handles": {"index": 1}},
                {"delete": {"index": 3}},
                {"zero_handles": {"index": 2}},
            ]),
        )
        .unwrap();
        assert_eq!(curve.points.len(), 3);
        assert_eq!(curve.points[1].position, [1., 0., 0.]);
        // Mirror copies leave onto arrive, as the button does.
        assert_eq!(curve.points[1].arrive, curve.points[1].leave);
        assert_eq!(curve.points[2].position, [6., 0., 0.]);
        assert_eq!(curve.points[2].leave, [0.; 3]);
    }

    #[test]
    fn insert_keeps_the_handles_on_the_other_sides() {
        let mut curve = bezier();
        steps(
            &mut curve,
            json!([{"set": {"index": 0, "arrive": [2, 2, 2]}},
                   {"set": {"index": 1, "leave": [3, 3, 3]}}]),
        )
        .unwrap();
        let middle = curve.evaluate(0.25);
        steps(
            &mut curve,
            json!([{"insert": {"segment": 0, "share": 0.5}}]),
        )
        .unwrap();
        assert_eq!(curve.points.len(), 4);
        let inserted = glam::Vec3::from(curve.points[1].position);
        assert!(inserted.distance(middle.into()) < 1e-4, "{inserted}");
        assert_eq!(curve.points[0].arrive, [2., 2., 2.]);
        assert_eq!(curve.points[2].leave, [3., 3., 3.]);
    }

    #[test]
    fn a_wrong_step_is_named() {
        for wrong in [
            json!({"delete": {"index": 3}}),
            json!({"duplicate": {"index": 3}}),
            json!({"set": {"index": 0}}),
            json!({"insert": {"segment": 2, "share": 0.5}}),
            json!({"insert": {"segment": 0, "share": 1.0}}),
            json!({"delete": {"index": 0, "segment": 0}}),
            json!({"flip": {"index": 0}}),
        ] {
            let error = steps(
                &mut bezier(),
                json!([{"zero_handles": {"index": 0}}, wrong]),
            )
            .unwrap_err()
            .to_string();
            assert!(error.starts_with("`point_edits[1]`"), "{error}");
        }
    }

    #[test]
    fn a_full_curve_takes_no_more_points() {
        let mut curve = SplineData::default();
        curve
            .points
            .resize(MAX_SPLINE_POINTS, SplinePoint::new([0.; 3]));
        for step in [
            json!({"duplicate": {"index": 0}}),
            json!({"insert": {"segment": 0, "share": 0.5}}),
        ] {
            assert!(steps(&mut curve, json!([step])).is_err());
        }
    }
}
