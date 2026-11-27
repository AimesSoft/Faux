module t : sim
phase p
component H { n: i32 }
resource out { e: Entity, phase: i32 }
task watcher() { for (e,h) in query(&H) { yield; h.n = 9 } }
fn begin() { world.out.e = spawn(H { n: 1 }); start watcher() }
system s in p { if world.out.phase == 1 { world.out.e.remove(H); world.out.e.add(H { n: 3 }) }; world.out.phase += 1 }
