module kernel : sim
use bench.*
component Motion { pos:i32, speed:i32 }
system tick in update {
    let start_value = seed()
    for index in 0..64 { spawn(Motion { pos:index, speed:start_value }) }
    var total = 0
    for pass in 0..8 {
        for (_, motion) in query(&Motion) {
            motion.pos += motion.speed
            total += motion.pos
        }
    }
    for (id, _) in query(Motion) { destroy(id) }
    finish(total)
}
