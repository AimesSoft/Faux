module t : sim; use std.game.*
phase p
struct H { n: i32 }; impl Component for H {}
struct OutState { e: Entity, phase: i32 }; var out: OutState = default
task watcher() { for (e,h) in query1::<&H>() { yield; h.n = 9 } }
fn begin() { out.e = spawn(H { n: 1 }); start watcher() }
system s in p { if out.phase == 1 { out.e.remove::<H>(); out.e.add(H { n: 3 }) }; out.phase += 1 }
