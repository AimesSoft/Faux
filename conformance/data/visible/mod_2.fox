module counter : sim
use t.*
generate count in p after optional supplier.p { var n = 0; for (id,item) in Stock { if item.n == 8 { n += 1 } }; define Stock["count"] = Item { n:n } }
