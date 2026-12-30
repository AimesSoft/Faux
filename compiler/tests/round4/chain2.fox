module outer : sim
use t.*
patch b on f { around(x) { next(x) + next(x + 3) } }
