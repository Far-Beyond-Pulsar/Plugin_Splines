//! What the splines plugin registers for a game (and the editor): every
//! runtime contribution, grouped by the engine seam it plugs into.

use engine_backend::scene::{ClassSpec, ComponentsBuilder};
use pulsar_world_registry::ComponentEventRegistration;
use splines_component::{
    FOLLOWER_CLASS_NAME, SplineComponent, SplineFollowerComponent,
    follow::{FOLLOW, reached_end_declaration, reached_end_descriptor},
};

// What a follower tells the game. Class-scoped, so a link-time registration.
pulsar_world_registry::inventory::submit! {
    ComponentEventRegistration {
        class_name: FOLLOWER_CLASS_NAME,
        descriptor: reached_end_descriptor,
        declaration: reached_end_declaration,
    }
}

/// Everything the splines plugin registers for a game.
pub(crate) fn build(p: &mut pulsar_plugins::PluginBuilder) {
    // ── Component classes ───────────────────────────────────────────────────

    let mut components = p.components();
    components.class::<SplineComponent>(ClassSpec::default());
    // Followers move in a game only: an editor that moved them would save them
    // wherever they had got to.
    components.class::<SplineFollowerComponent>(ClassSpec {
        systems: &[FOLLOW],
        ..ClassSpec::default()
    });

    // Copied with its spline, it follows the copy.
    p.add(pulsar_world_registry::ObjectReferenceRegistration {
        origin: p.origin(),
        class_name: "SplineFollowerComponent",
        visit: |value, visit| {
            if let Some(it) = value.downcast_mut::<SplineFollowerComponent>() {
                visit(&mut it.spline);
            }
        },
    });

    #[cfg(feature = "gpu")]
    crate::rendering::build(p);
}

#[cfg(test)]
mod tests {
    #[cfg(feature = "gpu")]
    use engine_backend::subsystems::render::EditorLinesRegistration;

    #[test]
    fn registers_its_editor_lines() {
        assert!(
            pulsar_plugins::registered::<EditorLinesRegistration>()
                .any(|registration| registration.name == "splines")
        );
    }

    /// Every registration of the plugin names this root, so it resolves to
    /// the plugin's id.
    #[test]
    fn every_registration_resolves_to_the_plugin() {
        let ours: Vec<_> = pulsar_plugins::contributions()
            .into_iter()
            .filter(|summary| summary.origin == pulsar_plugins::origin!())
            .collect();
        assert!(
            ours.iter()
                .any(|summary| summary.category == "component.class")
        );
        for summary in &ours {
            assert_eq!(
                pulsar_plugins::plugin_of(summary.origin).map(|plugin| plugin.id.as_str()),
                Some("pulsar.splines"),
                "{summary:?}"
            );
        }
    }
}
