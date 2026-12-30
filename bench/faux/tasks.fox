module kernel : sim
use std.game.*
use bench.*
task worker(value:i32, last:bool) {
    let saved = value * 3
    out.partial += value
    yield
    out.partial += saved
    if last { finish(out.partial) }
}
system tick in update {
    if not out.pending {
        out.partial = 0
        let start_value = seed()
        for index in 0..64 { start worker(start_value + index, index == 63) }
    }
    out.pending = not out.pending
}
