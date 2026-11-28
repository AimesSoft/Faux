module m : sim
use t.*
patch a on damage at .. > lit 1 { add 1 }
