module client : sim
use t.*
phase p
resource out { n:i32 }
system s in p { world.out.n = twice(3) }
