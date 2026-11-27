module m : sim
use t.*
patch a on bump { around(x,y) { let i = world.out.n; next(&world.out.xs[0], &world.out.xs[i]) } }
