module m : sim
use t.*
patch a on one at call add { around(a) { next(if a > 1 { a } else { a * 2 }) } }
patch b on two at call add {
    around(a) {
        next(match a { 3 => a, _ => a + 1 })
        next(match a { 4 => a + 1, _ => a })
    }
}
patch c on three at call add {
    around(a) {
        next(if a > 1 { a * 2 } else { a })
        next(a)
    }
}
patch d on give { around(a) { let v = next(a); if v > 3 { v } else { a } } }
