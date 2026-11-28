module m : sim
use t.*
patch bind_alias on s at alias {
    around { next(); next() }
}
