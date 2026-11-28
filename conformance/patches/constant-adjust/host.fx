module constants : sim
phase tick
const interval: i32 = 4
resource out { n: i32 }
system read_interval in tick { world.out.n = interval }
