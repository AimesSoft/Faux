module m : sim
use t.*
patch a on damage at body { after { out.n += 4 } }
