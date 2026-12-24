module t : sim; use std.game.*

phase p
enum Kind { Plain, Heavy(i32) }
struct Item { price: i32, weight: fix, tags: [i32], kind: Kind, next: Id<Items>? = none }
registry Items: Item
const base: i32 = 3
fn price(rank: i32, bonus: i32 = 2) -> i32 {
    if rank > 5 { return 100 }
    var sum = 0
    for step in [1, 2, 3] {
        if step == 2 { continue }
        sum += step * rank
    }
    sum - bonus
}
fn heavy(kind: Kind) -> i32 { match kind { Kind.Plain => 1, Kind.Heavy(n) => n * 2 } }
fn countdown(n: i32) -> i32 { var left = n; var turns = 0; while left > 0 { left -= 2; turns += 1 }; turns }
fn make(rank: i32) -> Item {
    var item = Item { price: price(rank), weight: fix(rank) / 4.0 + 0.5, tags: [rank, heavy(Kind.Heavy(rank))], kind: Kind.Heavy(-rank) }
    item.tags[0] += countdown(5)
    if rank >= base and not (rank == 4) { item.next = Items.small }
    item
}
define Items.small = make(1)
define Items.large = make(4)
define Items.huge = make(6)
stage extra
generate doubled in extra {
    for (id, item) in Items {
        if item.price > 50 { define Items["bulk"] = Item { price: max(item.price, 7) * 2, weight: min(item.weight, 1.25), tags: [], kind: Kind.Plain, next: id } }
    }
}
struct OutState { small: i32, large: i32, huge: i32, tags: i32, linked: i32, weight: fix, kind: i32, count: i32, bulk: i32 }; var out: OutState = default
system s in p {
    out.small = Items[Items.small].price
    out.large = Items[Items.large].price
    out.huge = Items[Items.huge].price
    out.tags = Items[Items.large].tags[0] * 100 + Items[Items.large].tags[1]
    out.weight = Items[Items.large].weight
    out.kind = heavy(Items[Items.huge].kind)
    if let next = Items[Items.huge].next { out.linked = Items[next].price }
    out.count = 0
    for (_, item) in Items { out.count += 1; if let from = item.next, item.price > 110 { out.bulk = Items[from].price } }
}
