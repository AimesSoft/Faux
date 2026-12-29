#[allow(dead_code)]
#[path = "../examples/history.rs"]
mod history;

#[test]
fn previous_sum_does_not_invent_a_median_before_the_new_window() {
    history::verify().unwrap();
}
