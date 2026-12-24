module t : sim; use std.game.*
phase p
struct V { n: i32 }
struct OutState { n: i32 }; var out: OutState = default
fn box() -> V { V { n: 4 } }
system s in p { out.n = box().n }
