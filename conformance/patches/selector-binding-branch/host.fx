module t : sim; use std.game.*
phase p
struct OutState { n: i32 }; var out: OutState = default
system s in p {
    var value = 2
    alias location = value
    location += 4
    out.n += value
}
