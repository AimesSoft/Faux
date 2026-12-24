module t : sim; use std.game.*
phase p
struct OutState { ok: bool, calls: i32 }; var out: OutState = default
fn f(x: bool) -> bool { out.calls += 1; x }
system s in p { out.ok = f(true) }
