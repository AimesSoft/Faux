module t : sim
phase p
resource out { n: i32 }
struct Item { n:i32 }
fn value(x:Item) -> i32 { x.n }
system s in p {
let item = Item { n:2 }; world.out.n = value(item)
}
