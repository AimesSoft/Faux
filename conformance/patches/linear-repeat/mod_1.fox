module m : sim
use t.*
patch a on f {
    linear around(x) {
        var n = x
        while n > 0 {
            n = next(n - 1)
        }
        next(n)
    }
}
