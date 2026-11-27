module kernel : sim
use bench.*
task worker(value:i32, last:bool) {
    let saved = value * 3
    world.out.partial += value
    yield
    world.out.partial += saved
    if last { finish(world.out.partial) }
}
system tick in update {
    if not world.out.pending {
        world.out.partial = 0
        let start_value = seed()
        for index in 0..64 { start worker(start_value + index, index == 63) }
    }
    world.out.pending = not world.out.pending
}
