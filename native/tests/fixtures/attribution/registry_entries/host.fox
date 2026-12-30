module base : sim; use std.game.*
stage content
phase p
struct Item { n: i32 }
registry Stock: Item
define Stock.coin = Item { n: 2 }
struct OutState { total: i32, coin: i32, ticks: i32 }; var out: OutState = default
fn total() -> i32 {
    var sum = 0
    for (_, item) in Stock { sum += item.n }
    sum
}
system count in p { out.total = total() }
system price in p { out.coin = Stock[Stock.coin].n }
system tick in p { out.ticks += 1 }
