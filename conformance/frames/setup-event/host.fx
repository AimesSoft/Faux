module t : sim; use std.game.*
phase p
struct Ping { n: i32 }; impl Event for Ping {}
fn begin() { emit(Ping { n: 5 }) }
