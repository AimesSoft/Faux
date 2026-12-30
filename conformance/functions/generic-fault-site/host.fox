module t : sim; use std.game.*
phase p
fn fail<T>(unused:T) -> i32 { let zero = 0; 1 / zero }
fn relay<T>(item:T) -> i32 { fail(item) }
system s in p { relay(7) }
