module t : sim; use std.game.*
phase p
interface Step { type Item; fn step(self: ref Self) -> Item }
impl Step for i32 { type Item = i32; fn step(self: ref Self) -> Item { self } }
fn repeat<T: Step, U>(value: ref T, item: ref U) {
    let next_item = value.step()
    repeat(&value, &next_item)
}
system s in p { let n = 0; repeat(&n, &n) }
