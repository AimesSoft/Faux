module base : sim
stage content
phase p
struct Item { n: i32 }
registry Stock: Item
define Stock.coin = Item { n: 2 }
resource out { total: i32, coin: i32, ticks: i32 }
fn total() -> i32 {
    var sum = 0
    for (_, item) in Stock { sum += item.n }
    sum
}
system count in p { world.out.total = total() }
system price in p { world.out.coin = Stock[Stock.coin].n }
system tick in p { world.out.ticks += 1 }
