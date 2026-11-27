module t : sim
phase p
resource out { n:i32, copy:i32 }
system s in p {
world.out.n = 2
let snap = world.out.n
alias live = world.out.n
live = 7
world.out.copy = snap
}
