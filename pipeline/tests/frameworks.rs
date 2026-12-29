#[allow(dead_code)]
#[path = "../examples/frameworks.rs"]
mod examples;

#[test]
fn service_preserves_one_connection_across_two_releases() {
    examples::service().unwrap();
}

#[test]
fn ui_rebuilds_explicitly_and_rejects_stale_events() {
    examples::panel().unwrap();
}
