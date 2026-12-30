module m : sim
use t.*
patch bind_value on s at let value {
    around {
        out.side += 2
        next()
        out.side *= 2
    }
}
patch bind_alias on s at alias {
    around {
        next()
        out.side += 3
    }
}
