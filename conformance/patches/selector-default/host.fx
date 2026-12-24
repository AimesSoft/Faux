module t : sim; use std.game.*
phase p
struct OutState { omitted: i32, explicit: i32 }; var out: OutState = default
fn score(value: i32 = 3) -> i32 { value }
system s in p {
    out.omitted = score()
    out.explicit = score(3)
}
