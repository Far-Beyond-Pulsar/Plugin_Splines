//! What the splines plugin registers for a game that draws (and the editor). A
//! dedicated server is built without it.

use engine_backend::subsystems::render::EditorLinesRegistration;

pub(crate) fn build(p: &mut pulsar_plugins::PluginBuilder) {
    // Every visible curve in the renderer's editor debug lines.
    p.add(EditorLinesRegistration {
        origin: p.origin(),
        name: "splines",
        new: splines_component::new_spline_lines,
    });
}
