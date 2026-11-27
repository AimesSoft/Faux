module kernel : sim
use bench.*
resource store { blank:Map<i32,i32> }
system tick in update {
    var entries = world.store.blank
    let start_value = seed()
    for index in 0..128 { entries[index * 37 + 1000] = index + start_value }
    var total = 0
    for index in 0..512 { total += entries[(index * 13 % 128) * 37 + 1000] }
    finish(total)
}
