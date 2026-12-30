module free_shipping : any
use checkout.total

patch waive_shipping on total at call shipping {
    around(items) -> i32 {
        if host.subtotal >= 100 { 0 } else { next(items) }
    }
}
