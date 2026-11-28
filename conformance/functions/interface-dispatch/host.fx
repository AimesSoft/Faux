module t : sim
phase p
interface Ordered { fn less(self, other: Self) -> bool }
impl Ordered for i32 { fn less(self, other: Self) -> bool { self < other } }
impl Ordered for bool { fn less(self, other: Self) -> bool { self and not other } }
fn less<T: Ordered>(left: T, right: T) -> bool { left.less(right) }
resource out { first: bool, second: bool }
system s in p {
    world.out.first = less(1, 2)
    world.out.second = less(false, true)
}
