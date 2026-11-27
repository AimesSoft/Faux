module t : sim
phase p
resource out { n:i32, xs:[i32] }
fn bump(a:inout i32,b:inout i32) { a += 1; b += 2 }
system s in p {
let snapshot = world.out.n
world.out.xs = [1,2]
bump(&world.out.xs[0],&world.out.xs[1])
}
