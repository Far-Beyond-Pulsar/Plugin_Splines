//! Splines (`pulsar.splines`): the component crate of the plugin that owns
//! authored curves.
//!
//! - The component ([`component`]): `SplineComponent`, the curve and every
//!   edit the editor's spline tools make, as script methods (`reverse`,
//!   `auto_tangents`, `smooth`, `resample`, `insert_at`, `total_length_m`):
//!   the editor calls the same methods scripts do.
//! - Where things are along it (`length`, `position_at_distance`,
//!   `direction_at_distance`, `rotation_at_distance`, `distance_closest_to`),
//!   in the world, as script methods.
//! - Moving an object along it: [`SplineFollowerComponent`] ([`follow`]).
//! - Its editor lines: the engine's viewports draw every visible curve
//!   through the renderer's editor debug lines ([`SplineLines`], an
//!   `engine_backend` editor line set, made by [`new_spline_lines`]).
//!   Splines have no Helio feature.
//!
//! This crate registers nothing itself but its types' script methods: the
//! plugin's root crate (`splines_plugin`) submits the component classes, the
//! follower's system and event and the editor lines, in one place.

pub mod component;
pub mod follow;
mod script;

pub use component::*;
pub use follow::{FOLLOWER_CLASS_NAME, FollowEnd, SplineFollowerComponent};

#[cfg(feature = "gpu")]
impl engine_backend::subsystems::render::EditorLines for SplineLines {
    fn poll(&mut self, world: &pulsar_scenedb::World) -> Option<Vec<helio::WorldVertex>> {
        SplineLines::poll(self, world)
    }
}

/// The splines' editor line set over `world`.
#[cfg(feature = "gpu")]
pub fn new_spline_lines(
    world: &pulsar_scenedb::World,
) -> Box<dyn engine_backend::subsystems::render::EditorLines> {
    Box::new(SplineLines::new(world))
}

fn spline(instance: &mut dyn pulsar_reflection::EngineClass) -> Option<&mut SplineComponent> {
    instance.as_any_mut().downcast_mut::<SplineComponent>()
}

/// The spline's script methods (beside its property accessors).
fn spline_methods() -> Vec<pulsar_reflection::MethodMetadata> {
    use pulsar_reflection::{
        MethodFlags, MethodMetadata, MethodParameter, MethodReturnType, RUNTIME_TYPE_REGISTRY,
    };
    let (Some(f32_info), Some(i32_info)) = (
        RUNTIME_TYPE_REGISTRY.get::<f32>(),
        RUNTIME_TYPE_REGISTRY.get::<i32>(),
    ) else {
        return Vec::new();
    };
    let method = |name: &'static str, display_name: &str| MethodMetadata {
        name,
        display_name: display_name.into(),
        category: Some("Spline"),
        params: Vec::new(),
        return_type: None,
        flags: MethodFlags::NONE,
        caller: Box::new(|_, _| None),
    };
    vec![
        MethodMetadata {
            caller: Box::new(|instance, _| {
                spline(instance)?.reverse();
                Some(Box::new(()))
            }),
            ..method("reverse", "Reverse")
        },
        MethodMetadata {
            caller: Box::new(|instance, _| {
                spline(instance)?.auto_tangents();
                Some(Box::new(()))
            }),
            ..method("auto_tangents", "Auto Tangents")
        },
        MethodMetadata {
            params: vec![MethodParameter {
                name: "strength",
                type_info: f32_info,
            }],
            caller: Box::new(|instance, args| {
                let strength = *args.first()?.downcast_ref::<f32>()?;
                spline(instance)?.smooth(strength);
                Some(Box::new(()))
            }),
            ..method("smooth", "Smooth")
        },
        MethodMetadata {
            params: vec![MethodParameter {
                name: "count",
                type_info: i32_info,
            }],
            caller: Box::new(|instance, args| {
                let count = *args.first()?.downcast_ref::<i32>()?;
                spline(instance)?.resample(count.max(0) as usize);
                Some(Box::new(()))
            }),
            ..method("resample", "Resample")
        },
        MethodMetadata {
            params: vec![MethodParameter {
                name: "t",
                type_info: f32_info,
            }],
            return_type: Some(MethodReturnType {
                type_info: i32_info,
            }),
            caller: Box::new(|instance, args| {
                let t = *args.first()?.downcast_ref::<f32>()?;
                let index = spline(instance)?
                    .insert_at(t)
                    .map_or(-1, |index| index as i32);
                Some(Box::new(index))
            }),
            ..method("insert_at", "Insert At")
        },
        MethodMetadata {
            return_type: Some(MethodReturnType {
                type_info: f32_info,
            }),
            caller: Box::new(|instance, _| Some(Box::new(spline(instance)?.total_length_m()))),
            ..method("total_length_m", "Total Length (m)")
        },
    ]
}

pulsar_reflection::inventory::submit! {
    pulsar_reflection::ComponentMethodRegistration {
        class_name: SPLINE_CLASS_NAME,
        methods: spline_methods,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pulsar_reflection::EngineClass;

    #[test]
    fn the_editors_operations_are_script_methods() {
        let methods = <SplineComponent as EngineClass>::get_methods();
        for name in [
            "reverse",
            "auto_tangents",
            "smooth",
            "resample",
            "insert_at",
            "total_length_m",
        ] {
            assert!(
                methods.iter().any(|method| method.name == name),
                "{name} is not a script method"
            );
        }
        let mut spline = SplineComponent {
            points: vec![
                SplinePoint::new([0.0; 3]),
                SplinePoint::new([4.0, 0.0, 0.0]),
            ],
            ..Default::default()
        };
        let resample = methods
            .iter()
            .find(|method| method.name == "resample")
            .unwrap();
        (resample.caller)(&mut spline, vec![Box::new(5i32)]).unwrap();
        assert_eq!(spline.points.len(), 5);
    }
}
