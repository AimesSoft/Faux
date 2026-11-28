module m : sim
use t.*
patch bind_value on s at let value {
    around {
        world.out.side += 2
        next()
        world.out.side *= 2
    }
}
patch bind_alias on s at alias {
    around {
        next()
        world.out.side += 3
    }
}
