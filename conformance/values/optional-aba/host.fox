module t : sim; use std.game.*
phase p
struct OutState { x: i32? }; var out: OutState = default
system s in p { out.x = 1; alias old = out.x!; out.x = none; out.x = 2; old = 9 }
