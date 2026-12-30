module t : sim; use std.game.*
phase p
interface Go { fn go(self: ref Self) }
impl<T> Go for [T] {
    fn go(self: ref Self) { relay(&self) }
}
impl Go for [bool] { fn go(self: ref Self) {} }
fn relay<T: Go>(value: ref T) { value.go() }
system s in p { let values: [i32] = []; relay(&values) }
