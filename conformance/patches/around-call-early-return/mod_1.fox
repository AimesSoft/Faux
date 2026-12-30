module m : sim
use t.*
patch a on f at call solid {
    around(k) -> bool {
        if k == 2 { return false }
        next(k)
    }
}
