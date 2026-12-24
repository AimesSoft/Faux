module t : sim; use std.game.*
phase p
interface Ordered { fn less(self, other: Self) -> bool }
fn keep<T: Ordered>(value: T) -> T { value }
system s in p { keep(0) }
