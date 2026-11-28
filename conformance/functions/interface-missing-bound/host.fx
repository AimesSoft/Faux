module t : sim
interface Ordered { fn less(self, other: Self) -> bool }
interface Positive { fn positive(self) -> bool }
fn between<T: Ordered + Positive>(left: T, right: T) -> bool { left.positive() and left.less(right) }
fn forward<T: Ordered>(left: T, right: T) -> bool { between(left, right) }
