//! Spline tools: the Spline panel's authoring, driven by data.
//!
//! A spline is an ordinary object carrying a `SplineComponent` (the splines plugin's
//! SceneDB spline component); edits go through `UpdateObject`, so they are
//! undoable like the panel's.

use std::ops::RangeInclusive;

use anyhow::{Result, anyhow, bail};
use serde::Deserialize;
use serde_json::{Value, json};
use tool_registry::ToolContext;
use ui_level_editor::ai_tools::{edit_scene, open_scene, require_object};
use ui_level_editor::commands::{SceneCommand, TypedComponent, execute_command};
use ui_level_editor::scene_edit::{ObjectType, SceneObjectData, Transform};

use super::point_edits::{self, parse_points};
use super::splines;
use super::state::{CurveAlgorithm, DrawingPlane, SplineData, SplineDomain};
use tool_registry_macros::tool;

const ALGORITHMS: &str = "linear, catmull_rom, bezier, hermite, b_spline";

fn parse_algorithm(name: &str) -> Result<CurveAlgorithm> {
    Ok(
        match name.to_ascii_lowercase().replace(['-', ' '], "_").as_str() {
            "linear" => CurveAlgorithm::Linear,
            "catmull_rom" | "catmullrom" => CurveAlgorithm::CatmullRom,
            "bezier" => CurveAlgorithm::Bezier,
            "hermite" => CurveAlgorithm::Hermite,
            "b_spline" | "bspline" => CurveAlgorithm::BSpline,
            other => bail!("Unknown algorithm '{other}'. Use one of: {ALGORITHMS}"),
        },
    )
}

fn parse_plane(name: &str) -> Result<DrawingPlane> {
    Ok(match name.to_ascii_lowercase().as_str() {
        "xz" => DrawingPlane::XZ,
        "xy" => DrawingPlane::XY,
        "yz" => DrawingPlane::YZ,
        other => bail!("Unknown plane '{other}'. Use xz, xy or yz. Nothing was changed."),
    })
}

fn within<T: PartialOrd + std::fmt::Display>(
    name: &str,
    value: T,
    range: RangeInclusive<T>,
) -> Result<T> {
    if !range.contains(&value) {
        bail!(
            "`{name}` is between {} and {}. Nothing was changed.",
            range.start(),
            range.end()
        );
    }
    Ok(value)
}

/// The `shape` argument of `level_editor_create_spline`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Shape {
    kind: String,
    radius: Option<f32>,
    count: Option<usize>,
    height: Option<f32>,
    plane: Option<String>,
    offset: Option<f32>,
}

/// The curve of a `shape` argument; what it leaves out is the panel's default.
fn shape_curve(value: Value) -> Result<SplineData> {
    let shape: Shape = serde_json::from_value(value).map_err(|e| {
        anyhow!(
            "`shape` is not a shape ({e}). Give {{\"kind\": ...}} with any of radius, count, \
             height, plane and offset. Nothing was changed."
        )
    })?;
    let mut preset = splines::PresetShape::from(&SplineDomain::default());
    if let Some(radius) = shape.radius {
        preset.radius = within("shape.radius", radius, splines::RADIUS_RANGE)?;
    }
    if let Some(count) = shape.count {
        preset.count = within("shape.count", count, splines::COUNT_RANGE)?;
    }
    if let Some(height) = shape.height {
        preset.helix_height = within("shape.height", height, splines::HELIX_HEIGHT_RANGE)?;
    }
    if let Some(plane) = shape.plane {
        preset.plane = parse_plane(&plane)?;
    }
    if let Some(offset) = shape.offset {
        preset.plane_offset = within("shape.offset", offset, splines::PLANE_OFFSET_RANGE)?;
    }
    splines::preset(&shape.kind, &preset).ok_or_else(|| {
        anyhow!(
            "Unknown shape '{}'. Use one of: {}. Nothing was changed.",
            shape.kind,
            splines::PRESETS.join(", ")
        )
    })
}

/// The new spline's curve, from `points` or from `shape`.
fn new_curve(
    points: Option<Vec<Value>>,
    shape: Option<Value>,
    closed: Option<bool>,
    algorithm: Option<String>,
    tangents: bool,
) -> Result<SplineData> {
    let (mut curve, points) = match (points, shape) {
        (Some(points), None) => {
            if points.len() < 2 {
                bail!("A spline needs at least 2 points");
            }
            (SplineData::default(), Some(parse_points("points", points)?))
        }
        (None, Some(shape)) => (shape_curve(shape)?, None),
        _ => bail!("Give `points` or `shape`, one of the two. Nothing was changed."),
    };
    if let Some(closed) = closed {
        curve.closed = closed;
    }
    if let Some(algorithm) = algorithm {
        curve.algorithm = parse_algorithm(&algorithm)?;
    }
    match points {
        Some(points) => point_edits::add_points(&mut curve, Some(points), None, tangents),
        None if tangents => curve.auto_tangents(),
        None => {
            for index in 0..curve.points.len() {
                curve.zero_handles(index);
            }
        }
    }
    check_curve(&curve)?;
    Ok(curve)
}

fn spline_json(object: &SceneObjectData, curve: &SplineData) -> Value {
    json!({
        "id": object.id,
        "name": object.name,
        "position": object.transform.position,
        "point_count": curve.points.len(),
        "points": curve.points,
        "closed": curve.closed,
        "algorithm": format!("{:?}", curve.algorithm),
        "resolution": curve.resolution,
        "tension": curve.tension,
        "length_m": curve.total_length_m(),
    })
}

fn check_curve(curve: &SplineData) -> Result<()> {
    if curve.points.len() > 4096 {
        bail!("A spline holds at most 4096 points");
    }
    let finite = curve.points.iter().all(|p| {
        p.position
            .iter()
            .chain(&p.arrive)
            .chain(&p.leave)
            .all(|v| v.is_finite())
    });
    if !finite || !curve.tension.is_finite() {
        bail!("Spline values must be finite numbers");
    }
    Ok(())
}

/// List the level's splines with their points, handles and settings.
///
/// # Arguments
/// * `id` - Read this spline object alone. Default: every spline.
#[tool(category = "level_editor", effect = "read_only")]
pub fn level_editor_list_splines(ctx: &ToolContext, id: Option<String>) -> Result<Value> {
    let state_arc = open_scene(ctx)?;
    let state = state_arc.read();
    if let Some(id) = &id {
        require_object(&state, id)?;
    }
    let rows: Vec<Value> = splines::all(&state)
        .iter()
        .filter(|(object, _)| id.as_ref().is_none_or(|id| &object.id == id))
        .map(|(object, curve)| spline_json(object, curve))
        .collect();
    if let Some(id) = &id
        && rows.is_empty()
    {
        bail!("'{id}' is not a spline. Call level_editor_list_splines without `id`.");
    }
    Ok(json!({ "count": rows.len(), "splines": rows }))
}

/// Create a spline (roads, rails, paths, fences, camera tracks).
///
/// # Arguments
/// * `points` - Control points, in metres relative to `position`. At least 2.
///   Give these or `shape`. Each is `[x, y, z]` or `{"position": [x, y, z], "arrive": [x, y, z],
///   "leave": [x, y, z]}`. `arrive` and `leave` are the handles (tangents) of
///   bezier and hermite curves.
/// * `shape` - One of the Spline panel's shapes, instead of `points`:
///   `{"kind": "circle", "radius": 5, "count": 8, "height": 10, "plane": "xz",
///   "offset": 0}`. `kind` is line, circle, rectangle, arc or helix; the rest
///   may be left out. `radius` in metres is half a line's length or half a
///   rectangle's side. `count` (3 to 128) is the points of a circle, arc or
///   helix, `height` the metres a helix rises. `plane` is xz (flat ground), xy
///   or yz, and `offset` moves the shape along the plane's normal.
/// * `name` - Display name. Default "Spline N".
/// * `position` - The spline object's `[x, y, z]` in metres. Default origin.
/// * `parent_id` - Parent object id; omit for a root object.
/// * `closed` - Join the last point back to the first. Default false, or the
///   shape's own (a circle or rectangle is closed).
/// * `algorithm` - linear, catmull_rom, bezier, hermite, b_spline. Default
///   catmull_rom, or linear for a rectangle.
/// * `auto_tangents` - Compute smooth tangents for the handles that `points`
///   does not give. Default true.
#[tool(category = "level_editor", effect = "writes")]
pub fn level_editor_create_spline(
    ctx: &ToolContext,
    points: Option<Vec<Value>>,
    shape: Option<Value>,
    name: Option<String>,
    position: Option<[f64; 3]>,
    parent_id: Option<String>,
    closed: Option<bool>,
    algorithm: Option<String>,
    auto_tangents: Option<bool>,
) -> Result<Value> {
    let curve = new_curve(
        points,
        shape,
        closed,
        algorithm,
        auto_tangents.unwrap_or(true),
    )?;
    let state_arc = edit_scene(ctx)?;
    let mut state = state_arc.write();
    if let Some(parent) = &parent_id {
        require_object(&state, parent)?;
    }
    let name = name.unwrap_or_else(|| format!("Spline {}", splines::all(&state).len() + 1));
    let object = SceneObjectData {
        id: String::new(),
        name,
        object_type: ObjectType::Empty,
        transform: Transform {
            position: position.unwrap_or_default(),
            ..Transform::default()
        },
        visible: true,
        locked: false,
        parent: parent_id.clone(),
        children: vec![],
        scene_path: String::new(),
        props: Default::default(),
        component_instances: None,
    };
    let result = execute_command(
        &mut state,
        SceneCommand::AddObjectWithComponents {
            data: object,
            parent_id,
            components: vec![TypedComponent::new(curve.clone())],
        },
    );
    let id = result
        .affected_ids
        .first()
        .cloned()
        .ok_or_else(|| anyhow!("Spline could not be added: {}", result.no_op_reason))?;
    let object = require_object(&state, &id)?;
    Ok(spline_json(&object, &curve))
}

/// Edit a spline: change its settings, replace or append points, edit single
/// points and their handles, or run one of the Spline panel's operations.
/// Applied in that order, as one undo step.
///
/// # Arguments
/// * `id` - The spline object's id.
/// * `points` - Replace all control points with these (metres, relative to the
///   spline object). Each is `[x, y, z]` or `{"position": [x, y, z], "arrive":
///   [x, y, z], "leave": [x, y, z]}`.
/// * `append_points` - Add these points to the end, written as in `points`.
///   New tangents are computed for every point, unless `points` or
///   `append_points` gives a handle: then existing handles stay.
/// * `closed` - Join the last point back to the first.
/// * `algorithm` - linear, catmull_rom, bezier, hermite, b_spline.
/// * `resolution` - Samples drawn per segment (1–256).
/// * `tension` - Curve tension, usually -1..1.
/// * `point_edits` - Steps on single points, in order. Indexes start at 0 and
///   count the curve as the steps before left it. Each step is one of
///   `{"set": {"index": 0, "position": [x, y, z], "arrive": [x, y, z],
///   "leave": [x, y, z]}}` (any of the three values),
///   `{"insert": {"segment": 0, "share": 0.5}}` (a point on the curve, `share`
///   0.001..0.999 of the way along segment `segment`, which starts at point
///   `segment`; a bezier or hermite curve keeps its shape),
///   `{"duplicate": {"index": 0}}`, `{"delete": {"index": 0}}`,
///   `{"mirror_handles": {"index": 0}}` (arrive becomes leave) or
///   `{"zero_handles": {"index": 0}}`. One wrong step refuses the whole call.
/// * `operation` - One of: auto_tangents, reverse, smooth, resample, flatten,
///   snap. To clear the spline give `points: []`.
/// * `amount` - For `smooth`: strength 0..1 (default 0.5). For `resample`:
///   the new point count (default: current count).
/// * `plane` - For `flatten`: xz (default), xy or yz, in the level.
/// * `offset` - For `flatten`: where the plane is along its normal, in metres
///   in the level. Default 0. Tangents are computed anew.
/// * `step` - For `snap`: every point goes to the nearest multiple of this
///   many metres in the level (default 1). Handles stay.
#[tool(category = "level_editor", effect = "writes")]
pub fn level_editor_edit_spline(
    ctx: &ToolContext,
    id: String,
    points: Option<Vec<Value>>,
    append_points: Option<Vec<Value>>,
    closed: Option<bool>,
    algorithm: Option<String>,
    resolution: Option<u32>,
    tension: Option<f32>,
    point_edits: Option<Vec<Value>>,
    operation: Option<String>,
    amount: Option<f32>,
    plane: Option<String>,
    offset: Option<f32>,
    step: Option<f32>,
) -> Result<Value> {
    let state_arc = edit_scene(ctx)?;
    let mut state = state_arc.write();
    let object = require_object(&state, &id)?;
    if object.locked {
        bail!("Spline '{id}' is locked; unlock it with level_editor_set_object_flags");
    }
    let mut curve = splines::data(&state.scene.world(), &object)
        .ok_or_else(|| anyhow!("'{id}' is not a spline. Use level_editor_list_splines."))?;
    if let Some(closed) = closed {
        curve.closed = closed;
    }
    if let Some(algorithm) = algorithm {
        curve.algorithm = parse_algorithm(&algorithm)?;
    }
    if let Some(resolution) = resolution {
        curve.resolution = resolution.clamp(1, 256);
    }
    if let Some(tension) = tension {
        curve.tension = tension;
    }
    let points = points.map(|p| parse_points("points", p)).transpose()?;
    let append_points = append_points
        .map(|p| parse_points("append_points", p))
        .transpose()?;
    point_edits::add_points(&mut curve, points, append_points, true);
    point_edits::apply(&mut curve, point_edits.unwrap_or_default())?;
    let operation_name = operation.as_deref();
    if (plane.is_some() || offset.is_some()) && operation_name != Some("flatten") {
        bail!("`plane` and `offset` belong to the operation flatten. Nothing was changed.");
    }
    if step.is_some() && operation_name != Some("snap") {
        bail!("`step` belongs to the operation snap. Nothing was changed.");
    }
    let posed = || splines::in_world(&state.scene.world(), object.clone());
    const NO_SCALE: &str = "The object's scale is zero, so its points have no place in the level. \
                            Nothing was changed.";
    match operation.as_deref() {
        None => {}
        Some("auto_tangents") => curve.auto_tangents(),
        Some("reverse") => curve.reverse(),
        Some("smooth") => curve.smooth(amount.unwrap_or(0.5).clamp(0.0, 1.0)),
        Some("resample") => {
            let count = amount
                .map(|a| a.round() as usize)
                .unwrap_or(curve.points.len());
            curve.resample(count.clamp(2, 4096));
        }
        Some("flatten") => {
            let settings = SplineDomain::default();
            let plane = plane.as_deref().map(parse_plane).transpose()?;
            let offset = within(
                "offset",
                offset.unwrap_or(settings.plane_offset),
                splines::PLANE_OFFSET_RANGE,
            )?;
            if !splines::flatten(
                &posed(),
                &mut curve,
                plane.unwrap_or(settings.plane),
                offset,
            ) {
                bail!(NO_SCALE);
            }
        }
        Some("snap") => {
            let step = within(
                "step",
                step.unwrap_or(SplineDomain::default().snap_step),
                splines::SNAP_STEP_RANGE,
            )?;
            if !splines::snap(&posed(), &mut curve, step) {
                bail!(NO_SCALE);
            }
        }
        Some(other) => {
            bail!(
                "Unknown operation '{other}'. Use auto_tangents, reverse, smooth, resample, \
                 flatten or snap. Nothing was changed."
            )
        }
    }
    check_curve(&curve)?;
    // A curve from an older level moves into its component first, which is two
    // undo steps.
    let migrates = splines::is_legacy(&state, &object);
    let result = splines::write(&mut state, &object, &curve)
        .ok_or_else(|| anyhow!("Spline data could not be stored"))?;
    let object = require_object(&state, &id)?;
    let mut out = spline_json(&object, &curve);
    out["changed"] = json!(result.changed);
    if !result.changed && !result.no_op_reason.is_empty() {
        out["reason"] = json!(result.no_op_reason);
    }
    if result.changed && migrates {
        out["undo_steps"] = json!(2);
    }
    Ok(out)
}

/// The namespace of the tools above: this module's path, under which the
/// `#[tool]` macro lists them (the root registers it as an
/// `ui_level_editor::extend::AiToolNamespace`).
pub const AI_TOOL_NAMESPACE: &str = module_path!();

#[cfg(test)]
mod tests {
    use super::*;

    fn shaped(shape: Value) -> Result<SplineData> {
        new_curve(None, Some(shape), None, None, true)
    }

    #[test]
    fn a_shape_takes_its_arguments_and_the_panel_defaults() {
        let circle = shaped(json!({"kind": "circle"})).unwrap();
        assert_eq!((circle.points.len(), circle.closed), (8, true));
        assert_eq!(circle.points[0].position, [5., 0., 0.]);
        let line = shaped(json!({"kind": "line", "radius": 2, "plane": "XY", "offset": 1}));
        assert_eq!(line.unwrap().points[1].position, [2., 0., 1.]);
        let bare = new_curve(
            None,
            Some(json!({"kind": "circle"})),
            Some(false),
            None,
            false,
        );
        let bare = bare.unwrap();
        assert!(!bare.closed);
        assert!(bare.points.iter().all(|p| p.leave == [0.; 3]));
    }

    #[test]
    fn wrong_shapes_are_refused() {
        for shape in [
            json!({"kind": "star"}),
            json!({"kind": "circle", "count": 2}),
            json!({"kind": "circle", "count": 129}),
            json!({"kind": "circle", "radius": 0}),
            json!({"kind": "circle", "plane": "zz"}),
            json!({"kind": "circle", "size": 1}),
            json!({}),
        ] {
            assert!(shaped(shape.clone()).is_err(), "{shape}");
        }
        let both = new_curve(
            Some(vec![json!([0, 0, 0]), json!([1, 0, 0])]),
            Some(json!({"kind": "line"})),
            None,
            None,
            true,
        );
        assert!(both.is_err());
        assert!(new_curve(None, None, None, None, true).is_err());
    }
}
