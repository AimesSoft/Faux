module t : sim; use std.game.*
phase p
interface Ordered { fn less(self, other: Self) -> bool }
impl Ordered for i32 { fn less(self, other: Self) -> bool { self < other } }
impl Ordered for bool { fn less(self, other: Self) -> bool { self and not other } }
fn less<T: Ordered>(left: T, right: T) -> bool { left.less(right) }
struct OutState { first: bool, second: bool }; var out: OutState = default
system s in p {
    out.first = less(1, 2)
    out.second = less(false, true)
}
