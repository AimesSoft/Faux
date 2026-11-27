module t : sim
phase p
resource out { n:i32,x:i32?,xs:Map<i32,i32> }
system s in p {
world.out.n = world.out.xs[7]? ?? 4
world.out.x = 3
world.out.n += world.out.x!
}
