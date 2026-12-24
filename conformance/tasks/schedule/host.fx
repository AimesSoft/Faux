module t : sim; use std.game.*
phase p
struct OutState { n: i32 }; var out: OutState = default
action add_digit(x:i32) { out.n = out.n * 10 + x }
system s in p {
out.n = out.n * 10 + 1
schedule(add_digit(2), frames:1)
}
