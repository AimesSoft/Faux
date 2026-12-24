module t : sim; use std.game.*
phase p
struct Item { n:i32 }
registry Stock: Item
define Stock.coin = Item { n:2 }
struct OutState { n:i32 }; var out: OutState = default
system s in p { out.n = Stock[Stock.coin].n }
