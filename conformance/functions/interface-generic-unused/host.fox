module t : sim; use std.game.*
phase p
interface Score { fn score(self: ref Self) -> i32 }
impl<T> Score for [T] { fn score(self: ref Self) -> i32 { 3 } }
impl Score for [i32] { fn score(self: ref Self) -> i32 { 5 } }
struct OutState { value: i32 }; var out: OutState = default
system s in p { let values: [bool] = []; out.value = values.score() }
