module t : sim
phase p
struct In { small: u8, big: u64, arr: [i32; 2] }
resource out { small: u8, big: u64, arr: [i32; 2] }
system s in p { for x in inputs(In) { world.out.small = x.small
world.out.big = x.big
world.out.arr = x.arr } }
