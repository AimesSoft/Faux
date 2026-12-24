module t : sim; use std.game.*
phase p
struct OutState { value: i32 }; var out: OutState = default
system s in p { out.value = 3 }
interface Ordered { fn less(self, other: Self) -> bool }
impl Ordered for i32 { fn less(self, other: Self) -> bool { self < other } }
