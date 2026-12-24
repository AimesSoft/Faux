// 模组：给标准库的精灵名字换一种口音，另外所有地名都改叫“港”。
module accent : any
use std.names.*
use std.text.*

patch guttural on elven {
    map(style) { style with { ends: "gash krul mok zug".split(" ") } }
}

patch harbors on chinese_place {
    map(style) { style with { ends: ["港"] } }
}
