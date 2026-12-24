module t : sim; use std.game.*
phase p
struct OutState { n: i32 }; var out: OutState = default
system s in p {
for i in 0..8 {
 guard i != 1 else { continue }
 if i == 4 { break }
 out.n += i
}
}
