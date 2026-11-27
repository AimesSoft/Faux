module a : sim
use t.*
patch a on f { scale 2
at_least 4 }
