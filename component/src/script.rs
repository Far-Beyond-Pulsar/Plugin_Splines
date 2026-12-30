//! Where things are along a spline, for scripts.

use glam::{DVec3, Vec3};
use pulsar_scene_model::angles::angles;
use pulsar_scenedb::{Entity, World, component_methods};
use splines_api::{SplineCurve, SplineFrame};

use crate::SplineComponent;

fn frame(world: &mut World, spline: Entity) -> Result<SplineFrame, String> {
    let splines = SplineCurve::resolve().ok_or("splines are not available")?;
    SplineFrame::of(world, &splines, spline).ok_or_else(|| "there is no spline here".into())
}

fn at(world: &mut World, spline: Entity, distance: f32) -> Result<(DVec3, DVec3), String> {
    frame(world, spline)?
        .at(distance)
        .ok_or_else(|| "the spline has no points".into())
}

// Distances are metres along the curve in the world: held to the ends of an
// open spline, gone round on a closed one. Positions and directions are in the
// world.
#[component_methods]
impl SplineComponent {
    /// The length of the curve in the world, in metres.
    #[world_method(pure, category = "Spline")]
    fn length(world: &mut World, entity: Entity) -> Result<f32, String> {
        Ok(frame(world, entity)?.length())
    }

    /// The point `distance` metres along the curve.
    #[world_method(pure, category = "Spline")]
    fn position_at_distance(
        world: &mut World,
        entity: Entity,
        distance: f32,
    ) -> Result<Vec3, String> {
        Ok(at(world, entity, distance)?.0.as_vec3())
    }

    /// The direction of travel `distance` metres along the curve, one long.
    #[world_method(pure, category = "Spline")]
    fn direction_at_distance(
        world: &mut World,
        entity: Entity,
        distance: f32,
    ) -> Result<Vec3, String> {
        Ok(at(world, entity, distance)?.1.as_vec3())
    }

    /// The rotation, in degrees as a Transform has it, of something looking
    /// along the curve `distance` metres in.
    #[world_method(pure, category = "Spline")]
    fn rotation_at_distance(
        world: &mut World,
        entity: Entity,
        distance: f32,
    ) -> Result<Vec3, String> {
        let frame = frame(world, entity)?;
        let (_, direction) = frame.at(distance).ok_or("the spline has no points")?;
        let turned = frame.facing(direction, false);
        Ok(turned.map_or(Vec3::ZERO, |turned| Vec3::from(angles(turned))))
    }

    /// How far along the curve its nearest point to `point` is, in metres.
    #[world_method(pure, category = "Spline")]
    fn distance_closest_to(world: &mut World, entity: Entity, point: Vec3) -> Result<f32, String> {
        frame(world, entity)?
            .closest(point.as_dvec3())
            .ok_or_else(|| "the spline has no points".into())
    }
}
