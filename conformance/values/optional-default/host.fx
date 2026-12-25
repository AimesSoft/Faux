module t : sim; use std.game.*
phase p
enum Kind { Plain, Marked(i32?) }
struct Inner { height: fix? = 0.5, missing: i32? = none, pair: (i32?, i32) = (3, 4) }
struct State { seen: i32 = 0, inner: Inner = Inner {}, given: i32? = 7, kind: Kind = Kind.Marked(5) }
var state: State = default
struct OutState { n: i32 }; var out: OutState = default
system s in p {
    if let height = state.inner.height { out.n += i32(height * 2.0) }
    if let missing = state.inner.missing { out.n += 1000 }
    let (first, second) = state.inner.pair
    if let first = first { out.n += first * 10 + second }
    if let given = state.given { out.n += given * 100 }
    match state.kind { Kind.Plain => {}, Kind.Marked(mark) => { if let mark = mark { out.n += mark * 1000 } } }
}
