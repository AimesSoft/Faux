module t : sim; use std.game.*
phase p
struct Mote { n: i32 }
interface Iterator { type Item; fn next(self: inout Self) -> Item? }
struct OutState { n: i32 }; var out: OutState = default
fn keep<T: Iterator>(value: T) -> T { value }
fn forward<T: Iterator>(value: T) -> T { keep(value) }
fn advance<T: Iterator>(value: inout T) -> T.Item? { value.next() }
system s in p {
    var mote = forward(Mote { n: 3 })
    out.n = advance(&mote) ?? 0
}
