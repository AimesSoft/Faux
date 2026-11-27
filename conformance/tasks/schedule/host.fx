module t : sim
phase p
resource out { n: i32 }
action add_digit(x:i32) { world.out.n = world.out.n * 10 + x }
system s in p {
world.out.n = world.out.n * 10 + 1
schedule(add_digit(2), frames:1)
}
