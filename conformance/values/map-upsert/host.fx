module t : sim
phase p
resource out { n:i32, xs:Map<i32,i32> }
system s in p {
world.out.xs[3] = 2
alias x = world.out.xs[3]
x += 5
world.out.xs[3] = x + 1
world.out.n = world.out.xs[3]
}
