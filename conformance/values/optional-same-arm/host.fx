module t : sim
phase p
resource out { n: i32 }
struct Box { x: i32? }
system s in p { var box = Box { x: 1 }; alias kept = box.x!; box = Box { x: 2 }; world.out.n = kept }
