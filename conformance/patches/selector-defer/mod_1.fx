module m : sim
use t.*
patch skip on damage at defer #1 { replace() { world.out.n += 10 } }
patch keep on damage at defer #2 { after { world.out.n *= 2 } }
