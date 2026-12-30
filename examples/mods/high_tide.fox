// 模组：海面上涨。改的是标准库算出的岛屿高度，示范程序一个字也没动。
module high_tide : any
use std.worldgen.*
use std.list.*

patch flood_the_coast on island {
    map(heights) { heights.map(fn(height: fix) { max(height - 0.2, -1.0) }) }
}
