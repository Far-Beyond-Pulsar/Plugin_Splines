//! A spline object in the world, and holding another object on it.

use std::sync::Arc;

use glam::{DMat4, DQuat, DVec3, Mat3};
use pulsar_reflection::Reflectable;
use pulsar_scene_model::{
    SceneWorldExt as _, Transform,
    angles::{angles, rotation, yaw_pitch_to},
    hierarchy_transform::{parent_matrix, world_matrix_of},
    motion::ensure_can_move,
};
use pulsar_scenedb::{Entity, World};
use serde::{Deserialize, Deserializer, Serialize};

use crate::{ArcTable, Curve, SplineCurve};

/// How an object held on a spline is turned.
#[derive(Clone, Copy, Debug, Default, Serialize, PartialEq, Eq, Reflectable)]
pub enum SplineOrient {
    /// Left as it is.
    Keep,
    /// Along the curve.
    #[default]
    Forward,
    /// Along the curve, level with the spline's object.
    Level,
}

/// Accepts the variant name and the variant index (the reflection JSON form).
impl<'de> Deserialize<'de> for SplineOrient {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Repr {
            Name(String),
            Index(u64),
        }
        match Repr::deserialize(deserializer)? {
            Repr::Name(name) if name == "Keep" => Ok(Self::Keep),
            Repr::Name(name) if name == "Forward" => Ok(Self::Forward),
            Repr::Name(name) if name == "Level" => Ok(Self::Level),
            Repr::Index(0) => Ok(Self::Keep),
            Repr::Index(1) => Ok(Self::Forward),
            Repr::Index(2) => Ok(Self::Level),
            _ => Err(serde::de::Error::custom("unknown spline orientation")),
        }
    }
}

/// The arc length of a spline, kept beside its component so that everyone who
/// asks shares one table.
struct Measured(Arc<ArcTable>);

/// A spline object where it is now: its arc length under its own rotation and
/// scale, and its world matrix. Distances are world metres.
#[derive(Clone, Debug)]
pub struct SplineFrame {
    pub table: Arc<ArcTable>,
    pub matrix: DMat4,
}

impl SplineFrame {
    /// The frame of the spline on `object`, or of `object` itself when it is
    /// the spline's component. The table is built again only when the curve or
    /// the object's rotation or scale changed; asking costs a comparison of
    /// the control points. `None` when there is no spline there.
    pub fn of(world: &mut World, splines: &SplineCurve, object: Entity) -> Option<Self> {
        let spline = splines.on(world, object)?;
        let owner = pulsar_scene_model::attachments::owner_of(world, spline).unwrap_or(spline);
        let matrix = world_matrix_of(world, owner)?;
        let linear = Mat3::from_mat4(matrix.as_mat4());
        let curve = Curve {
            points: splines.points.get(world, spline)?,
            algorithm: *splines.algorithm.get(world, spline)?,
            closed: *splines.closed.get(world, spline)?,
            tension: *splines.tension.get(world, spline)?,
        };
        let resolution = *splines.resolution.get(world, spline)?;
        if let Some(measured) = world.get::<Measured>(spline)
            && measured.0.is_of(&curve, resolution, linear)
        {
            return Some(Self {
                table: measured.0.clone(),
                matrix,
            });
        }
        let table = Arc::new(ArcTable::new(&curve, resolution, linear));
        world.insert(spline, Measured(table.clone()));
        Some(Self { table, matrix })
    }

    /// The curve's length in metres.
    pub fn length(&self) -> f32 {
        self.table.length()
    }

    /// The world position `distance` metres along the curve and the direction
    /// of travel there, zero when the curve has no length. `None` for a curve
    /// with no points.
    pub fn at(&self, distance: f32) -> Option<(DVec3, DVec3)> {
        let (offset, direction) = self.table.at(distance)?;
        Some((
            self.matrix.w_axis.truncate() + offset.as_dvec3(),
            direction.as_dvec3(),
        ))
    }

    /// How far along the curve its nearest point to the world position `point`
    /// is. `None` for a curve with no points.
    pub fn closest(&self, point: DVec3) -> Option<f32> {
        self.table
            .closest((point - self.matrix.w_axis.truncate()).as_vec3())
    }

    /// The world rotation of something looking along `direction`, level with
    /// the spline's object when `level`. `None` for no direction.
    pub fn facing(&self, direction: DVec3, level: bool) -> Option<DQuat> {
        let (_, base, _) = self.matrix.to_scale_rotation_translation();
        let (yaw, pitch) = yaw_pitch_to(base.inverse() * direction)?;
        Some(base * rotation(if level { 0.0 } else { pitch }, yaw, 0.0))
    }

    /// Moves `object` to `distance` metres along the curve and turns it as
    /// `orient` says. Fails if the object may not move.
    pub fn place(
        &self,
        world: &mut World,
        object: Entity,
        distance: f32,
        orient: SplineOrient,
    ) -> Result<(), String> {
        ensure_can_move(world, object)?;
        let (position, direction) = self.at(distance).ok_or("the spline has no points")?;
        let parent = parent_matrix(world, world.parent_of(object));
        let transform = world
            .get::<Transform>(object)
            .ok_or_else(|| format!("{object:?} has no Transform"))?
            .load();
        let mut moved = transform;
        moved.position = parent.inverse().transform_point3(position).to_array();
        if orient != SplineOrient::Keep
            && let Some(turned) = self.facing(direction, orient == SplineOrient::Level)
        {
            let (_, parent_rotation, _) = parent.to_scale_rotation_translation();
            moved.rotation = angles(parent_rotation.inverse() * turned);
        }
        // Within a tenth of a micrometre it has not moved.
        if moved.rotation != transform.rotation
            || DVec3::from(moved.position).distance(DVec3::from(transform.position)) > 1e-7
        {
            world
                .shared_view()
                .write::<Transform>(object, moved)
                .map_err(|_| format!("{object:?} has no Transform"))?;
        }
        Ok(())
    }
}
