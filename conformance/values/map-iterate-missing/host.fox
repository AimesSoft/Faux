module t : sim; use std.game.*
phase p

struct Out { keys: [Text], sum: i32 }
var out: Out = default
system s in p {
    var prices: OrderedMap<Text, i32> = OrderedMap()
    var stock: Map<Text, i32> = Map()
    prices["bread"] = 5; prices["apple"] = 3
    stock["apple"] = 2
    for (name, price) in prices {
        out.keys.push(name)
        out.sum += price * stock[name]
    }
}
