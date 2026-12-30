module kernel : sim
use std.game.*
use bench.*
system tick in update {
    var cells = [0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,
                 0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,
                 0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,
                 0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0]
    let start_value = seed()
    for index in 0..64 { cells[index] = index + start_value }
    var total = 0
    for pass in 0..8 {
        for index in 0..64 {
            cells[index] = (cells[index] * 3 + pass) % 1009
            total += cells[index]
        }
    }
    finish(total)
}
