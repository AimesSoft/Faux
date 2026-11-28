module t : sim
interface A {}
interface Score {}
impl A for i32 {}
impl<T: A> A for [T] {}
impl<T: A> Score for [T] {}
fn need<T: Score>(value: ref T) {}
fn use_score() { let values: [[i32]] = []; need(&values) }
