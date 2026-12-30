module t : sim
stage p
struct Item { n:i32 }
registry Stock: Item
define Stock.coin = Item { n:2 }
generate gen in p after optional absent.p { define Stock["extra"] = Item { n:5 } }
