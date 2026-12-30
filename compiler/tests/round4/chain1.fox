module inner : sim
use t.*
patch a on f { around(x) { next(x + 1) + next(x + 2) } }
