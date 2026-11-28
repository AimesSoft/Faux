module m : sim
use t.*
patch a on damage at assign { after { world.out.n += host.n } }
