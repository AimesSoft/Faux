module t : sim; use std.game.*
phase p
struct Ping { n: i32 }; impl Event for Ping {}
struct OutState { n: i32 }; var out: OutState = default
system a in p { emit(Ping { n: 5 }) }
system b in p after a { for x in events::<Ping>() { out.n = x.n } }
