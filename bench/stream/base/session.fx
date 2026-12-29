module stream.session : sim
use std.game.*
use stream.commands.*
use stream.data.*
use stream.model.*

task flush() {
    loop {
        yield
        metrics.flushes += 1
        yield
    }
}

fn setup() {
    metrics.credit = 1024
    for key in 1..5 { attach(key, Encodings.raw) }
    start flush()
}
