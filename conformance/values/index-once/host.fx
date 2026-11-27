module t : sim
phase p
resource out { n:i32,xs:[i32] }
fn index() -> i32 { world.out.n += 1; 0 }
fn rhs() -> i32 { world.out.xs[0] = 9; 2 }
system s in p {
world.out.xs = [4,8]; world.out.xs[index()] += rhs()
}
