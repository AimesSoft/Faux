module t : sim
phase p
interface Ordered { fn less(self, other: Self) -> bool }
impl Ordered for i32 { fn less(self, other: Self) -> bool { self < other } }
