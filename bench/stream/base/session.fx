module stream.session : sim
use std.game.*
use stream.commands.*
use stream.data.*
use stream.model.*

struct Worker { active: bool, running: bool }
var worker: Worker = default

// 世界快照不保存续体。宿主暂停接收后推进一次，让任务自行完成。
task flush() {
    loop {
        if not worker.active { break }
        yield
        if not worker.active { break }
        metrics.flushes += 1
        yield
    }
    worker.running = false
}

fn pause() { worker.active = false }

fn resume() {
    worker.active = true
    if worker.running { return }
    worker.running = true
    start flush()
}

fn setup() {
    metrics.credit = 1024
    for key in 1..5 { attach(key, Encodings.raw) }
    resume()
}
