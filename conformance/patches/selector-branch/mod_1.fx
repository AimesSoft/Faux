module m : sim
use t.*
patch a on damage at if > then { add 10 }
