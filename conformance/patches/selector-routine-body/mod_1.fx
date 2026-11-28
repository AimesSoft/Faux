module m : sim
use t.*
patch a on damage at body { after { world.out.n += 4 } }
