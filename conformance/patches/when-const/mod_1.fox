module m : sim
use t.*
const on_: bool = true
const off: bool = false
patch a when on_ and not off on f { map(r) { r + 1 } }
patch b when off on g { add 5 }
patch c when on_ on h { add 5 }
