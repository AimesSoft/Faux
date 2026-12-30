module t : sim; use std.game.*
phase p
struct Item { n: i32 }
registry Stock: Item
define Stock.iron = Item { n: 5 }
define Stock.coin = Item { n: 7 }
struct Hand { held: Id<Stock> = Stock.coin }
var hand: Hand = default
struct OutState { n: i32 }; var out: OutState = default
system s in p { let fresh = Hand { held: Stock.iron }; out.n = Stock[hand.held].n * 10 + Stock[fresh.held].n }
