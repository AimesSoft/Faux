module t : sim
phase p
resource out { xs:[i32] }
system s in p {
alias x = world.out.xs[0]?
}
