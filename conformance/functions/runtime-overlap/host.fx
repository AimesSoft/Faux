module t : sim
phase p
resource out { xs:[i32] }
fn bump(a:inout i32,b:inout i32) { a += 2; b += 3 }
system s in p {
world.out.xs = [0,0]
let i = 0
bump(&world.out.xs[0], &world.out.xs[i])
}
