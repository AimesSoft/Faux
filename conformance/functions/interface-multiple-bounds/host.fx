module t : sim; use std.game.*
phase p
interface Ordered { fn less(self, other: Self) -> bool }
interface Positive { fn positive(self) -> bool }
impl Ordered for i32 { fn less(self, other: Self) -> bool { self < other } }
impl Positive for i32 { fn positive(self) -> bool { self > 0 } }
fn between<T: Ordered + Positive>(left: T, right: T) -> bool { left.positive() and left.less(right) }
fn forward<T: Positive + Ordered>(left: T, right: T) -> bool { between(left, right) }
struct OutState { ok: bool }; var out: OutState = default
system s in p { out.ok = forward(1, 2) }
