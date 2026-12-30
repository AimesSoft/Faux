module stream.report : view
use std.game.*
use stream.model.*

phase report
extern fn publish(batch: i32, total: i32)

system summary in report {
    publish(metrics.batches, metrics.total)
}
