module t : sim
phase p
event Ping { n: i32 }
resource out { n: i32 }
system a in p { emit Ping { n: 5 } }
system b in p after a { for x in events(Ping) { world.out.n = x.n } }
