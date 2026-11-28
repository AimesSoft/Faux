module t : sim
phase p
interface Ordered { fn less(self, other: Self) -> bool }
impl Ordered for i32 as IntOrder {
    fn less(self, other: Self) -> bool { self < other }
}
fn less<T: Ordered>(left: T, right: T) -> bool { left.less(right) }
resource out { concrete: bool, specialized: bool }
system s in p {
    let left: i32 = 1
    world.out.concrete = left.less(2)
    world.out.specialized = less(1, 2)
}
