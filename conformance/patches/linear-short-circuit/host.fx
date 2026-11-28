module t : sim
phase p
resource out { ok: bool, calls: i32 }
fn f(x: bool) -> bool { world.out.calls += 1; x }
system s in p { world.out.ok = f(true) }
