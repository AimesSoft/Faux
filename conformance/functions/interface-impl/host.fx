module t : sim
phase p
struct Mote { n: i32 }
interface Iterator { type Item; fn next(self: inout Self) -> Item? }
resource out { n: i32 }
fn keep<T: Iterator>(value: T) -> T { value }
fn forward<T: Iterator>(value: T) -> T { keep(value) }
fn advance<T: Iterator>(value: inout T) -> T.Item? { value.next() }
system s in p {
    var mote = forward(Mote { n: 3 })
    world.out.n = advance(&mote) ?? 0
}
