module kernel : sim
use std.game.*
use bench.*
struct Point { left:i32, right:i32 }
system tick in update {
    var point = Point { left:seed(), right:1 }
    for index in 0..512 {
        point.left = (point.left + point.right) % 1009
        point.right = (point.left + index) % 1009
    }
    finish(point.left + point.right)
}
