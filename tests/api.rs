//! The contract other plugins use (`splines_api`) resolves against the class
//! as the plugin registers it.

use splines_api::SplineCurve;
use splines_plugin as _;

#[test]
fn the_api_resolves_with_the_class_registered() {
    assert!(SplineCurve::resolve().is_some());
}
