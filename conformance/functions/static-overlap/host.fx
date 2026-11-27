module t : sim
phase p
resource out { n: i32 }
fn bump(a:inout i32,b:inout i32) { a += 2; b += 3 }
system s in p {
bump(&world.out.n,&world.out.n)
}
