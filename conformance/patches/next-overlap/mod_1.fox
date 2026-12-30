module m : sim
use t.*
patch a on bump { around(x,y) { let i = out.n; next(&out.xs[0], &out.xs[i]) } }
