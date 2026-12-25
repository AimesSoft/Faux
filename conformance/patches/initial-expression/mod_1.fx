module m : sim
use t.*
const more: i32 = k + 1
extend Start { extra: i32 = more * 10 }
patch bigger on k { scale 2 }
patch up on double { map(n) { n + 1 } }
