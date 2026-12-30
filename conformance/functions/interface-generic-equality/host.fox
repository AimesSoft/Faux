module t : sim
interface Seed {}
interface Pair {}
interface Result {}
impl Seed for i32 {}
impl<T: Seed> Pair for (T, T) {}
impl<T: Pair> Result for [T] {}
impl<U> Result for [U] {}
fn need<T: Result>(value: ref T) {}
fn use_result() { let values: [(i32, i32)] = []; need(&values) }
