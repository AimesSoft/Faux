module m : sim
use t.*
patch a on change { before { world.out.n = 1; yield } }
