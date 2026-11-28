module t : sim
phase p
interface Score { fn score(self: ref Self) -> i32 }
impl<T> Score for [T] { fn score(self: ref Self) -> i32 { 3 } }
impl Score for [i32] { fn score(self: ref Self) -> i32 { 5 } }
resource out { value: i32 }
system s in p { let values: [bool] = []; world.out.value = values.score() }
