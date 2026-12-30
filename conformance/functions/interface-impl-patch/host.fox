module t : sim; use std.game.*
phase p
interface Ordered { fn less(self, other: Self) -> bool }
impl Ordered for i32 as IntOrder {
    fn less(self, other: Self) -> bool { self < other }
}
fn less<T: Ordered>(left: T, right: T) -> bool { left.less(right) }
struct OutState { concrete: bool, specialized: bool }; var out: OutState = default
system s in p {
    let left: i32 = 1
    out.concrete = left.less(2)
    out.specialized = less(1, 2)
}
