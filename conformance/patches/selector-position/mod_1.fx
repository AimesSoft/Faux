module m : sim
use t.*
patch a on damage at @5:5 { add 1 }
