module base : sim; use std.game.*
phase p
const step: i32 = 2
struct OutState { n: i32, m: i32 }; var out: OutState = default
fn leaf() -> i32 { step }
fn middle() -> i32 { leaf() + 1 }
system top in p { out.n += middle() }
system other in p { out.m += 5 }
