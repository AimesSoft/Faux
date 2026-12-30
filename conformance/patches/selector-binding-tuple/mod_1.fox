module m : sim
use t.*
patch tuple_binding on s at let _ #1 {
    around {
        out.side = 1
        next()
        out.side = out.side * 10 + 3
    }
}
patch discarded_binding on s at let _ #2 {
    around {
        next()
        out.side = out.side * 10 + 4
    }
}
