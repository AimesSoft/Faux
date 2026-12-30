module ratio : sim
use std.game.*
use stream.model.*

system average in audit {
    var count = 0
    for (_, channel) in query1::<Channel>() {
        if channel.mode == Mode.Open { count += 1 }
    }
    metrics.total = metrics.total / count
}
