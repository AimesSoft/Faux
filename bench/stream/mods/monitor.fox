module monitor : view
use std.game.*
use stream.model.*
use stream.report.*

system detail in report after summary {
    for (_, channel) in query1::<Channel>() {
        publish(channel.key, channel.value)
    }
}
