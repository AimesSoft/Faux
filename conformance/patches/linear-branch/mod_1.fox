module m : sim
use t.*
patch a on f {
    linear around(x) {
        if x > 0 { return next(x + 2) }
        var result = 0
        loop {
            result = next(4)
            break
        }
        result
    }
}
