module t : sim; use std.game.*
phase p
struct OutState { n: i32 }; var out: OutState = default
struct Ping { n:i32 }; impl Event for Ping {}
system s in p {
emit(Ping { n:5 }); for e in events::<Ping>() { out.n += e.n }
}
