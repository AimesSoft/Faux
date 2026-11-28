module t : sim
phase p
interface Ordered { fn less(self, other: Self) -> bool }
fn keep<T: Ordered>(value: T) -> T { value }
system s in p { keep(0) }
