module t : sim
phase p
resource out { value: i32 }
system s in p { world.out.value = 3 }
interface Ordered { fn less(self, other: Self) -> bool }
impl Ordered for i32 { fn less(self, other: Self) -> bool { self < other } }
