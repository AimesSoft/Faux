module m : sim
use t.*
patch skip on damage at defer #1 { replace() { out.n += 10 } }
patch keep on damage at defer #2 { after { out.n *= 2 } }
