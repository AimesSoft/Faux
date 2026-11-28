module m : sim
use t.*
patch a on damage at .. > lit 0 { add 1 }
