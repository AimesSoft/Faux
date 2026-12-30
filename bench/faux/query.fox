module kernel : sim
use std.game.*
use bench.*
struct Motion { pos:i32, speed:i32 }
impl Component for Motion {}
system tick in update {
    let start_value = seed()
    for index in 0..64 { spawn(Motion { pos:index, speed:start_value }) }
    var total = 0
    for pass in 0..8 {
        for (_, motion) in query1::<&Motion>() {
            motion.pos += motion.speed
            total += motion.pos
        }
    }
    for (id, _) in query1::<Motion>() { destroy(id) }
    finish(total)
}
