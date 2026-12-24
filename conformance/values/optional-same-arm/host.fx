module t : sim; use std.game.*
phase p
struct OutState { n: i32 }; var out: OutState = default
struct Box { x: i32? }
system s in p { var box = Box { x: 1 }; alias kept = box.x!; box = Box { x: 2 }; out.n = kept }
