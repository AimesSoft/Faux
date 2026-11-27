module t : sim
phase p
resource out { n:i32 }
fn bump(x:inout i32, old:ref i32, step:i32) { x += old + step }
system s in p {
world.out.n = 2
let snap = world.out.n
bump(&world.out.n, &snap, snap)
}
