module m : sim
use t.*
extend Item { bonus:i32 = 5 }
patch a on value { around(x) { next(x) + x.bonus } }
