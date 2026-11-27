module t : sim
phase p
resource out { a: [i32] }
system s in p { world.out.a = [1]
alias old = world.out.a[0]
world.out.a = [2]
old = 9 }
