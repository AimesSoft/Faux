module t : sim
phase p
resource out { n: i32 }
struct In { n:i32 }
system s in p {
for item in inputs(In) { world.out.n = 1 / item.n }
}
