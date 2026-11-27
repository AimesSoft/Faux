module t : sim
phase p
struct Item { n:i32 }
registry Stock: Item
define Stock.coin = Item { n:2 }
resource out { n:i32 }
system s in p { world.out.n = Stock[Stock.coin].n }
