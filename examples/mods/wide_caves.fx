// 模组：洞壁更容易塌，洞穴变得又宽又连通。改的是标准库里的一个数字。
module wide_caves : any
use std.worldgen.*

patch crumble on smooth_cave at .. > lit 5 { add -1 }
