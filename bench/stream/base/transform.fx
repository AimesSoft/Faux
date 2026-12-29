module stream.transform : sim
use std.game.*
use std.math.wrap
use stream.model.*
use stream.data.*

const stride: i32 = 3
fn gain(n: i32) -> i32 { #base (2 + n) }
fn active(mode: Mode) -> bool {
    match mode {
        Mode.Open => true
        Mode.Paused => false
    }
}
fn update(value: i32, scale: i32, delta: i32) -> i32 {
    let lower = 2 * 3
    let upper = 100 + stride
    wrap(value * scale + delta + lower, upper)
}
system ingest in process {
    let delta = gain(1)
    metrics.level = delta
    metrics.batches += 1
    metrics.total = 0
    for (_, channel) in query1::<&Channel>() {
        if active(channel.mode) {
            let codec = Encodings[channel.encoding]
            channel.value = update(channel.value, codec.value, delta)
            metrics.total += channel.value
            metrics.samples += 1
        }
    }
}
