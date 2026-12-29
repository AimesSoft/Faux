module lab : sim
use std.game.*
use stream.data.*
use stream.model.*
use stream.transform.*

struct Settings { count: i32, kind: i32 }
var settings: Settings = default

fn prepare() {
    for index in 0..settings.count {
        spawn(Channel {
            key: index,
            encoding: Encodings.raw,
            value: index,
            mode: Mode.Open
        })
    }
}

fn score(value: i32) -> i32 {
    let delta = gain(1)
    #adjusted (update(value, 5, delta) + 7)
}

fn run() {
    for (_, channel) in query1::<&Channel>() {
        channel.value = score(channel.value)
        metrics.total += channel.value
    }
}
