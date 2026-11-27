module t : sim
phase p
resource out { n: i32 }
event Ping { n:i32 }
system s in p {
emit Ping { n:5 }; for e in events(Ping) { world.out.n += e.n }
}
