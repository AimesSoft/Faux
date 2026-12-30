module stream.model : sim
use std.game.*
use stream.data.*

phase accept
phase process after accept
phase audit after process

enum Mode { Open, Paused }
struct Channel { key: i32, encoding: Id<Encodings>, value: i32, mode: Mode }
impl Component for Channel {}

struct Metrics {
    batches: i32
    credit: i32
    total: i32
    level: i32
    samples: i32
    flushes: i32
}
var metrics: Metrics = default
