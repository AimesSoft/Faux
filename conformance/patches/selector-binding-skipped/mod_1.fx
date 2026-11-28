module m : sim
use t.*
patch bind_value on s at let value {
    around { if world.out.n == 0 { next() } }
}
