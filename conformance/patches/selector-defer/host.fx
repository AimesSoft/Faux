module t : sim; use std.game.*
phase p
struct OutState { n: i32 }; var out: OutState = default
fn damage() {
    defer { out.n += 80 }
    defer { out.n *= 4 }
    out.n += 1
}
system s in p { damage() }
