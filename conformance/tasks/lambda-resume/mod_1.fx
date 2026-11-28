module m : sim
use t.*
patch add_bonus on make at .. > fn > body > .. > lit 3 { add 10 }
