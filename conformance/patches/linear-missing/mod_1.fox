module m : sim
use t.*
patch a on f {
    linear around(x) { if x > 0 { next(x) } else { 0 } }
}
