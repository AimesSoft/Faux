#[allow(dead_code)]
#[path = "../examples/frameworks.rs"]
mod demo;

use faux_native::delivery::Profile;

#[test]
fn service_changes_on_the_same_connection() {
    for profile in [Profile::Interpreter, Profile::Jit] {
        demo::service(profile).unwrap();
    }
}

#[test]
fn panel_rebuilds_and_rejects_retargeted_input() {
    for profile in [Profile::Interpreter, Profile::Jit] {
        demo::panel(profile).unwrap();
    }
}
