// 明确换回内置画风，与写错的画风对照。
module builtin_look : view
use std.game.*
use wgpu.gfx.*

system restore_look in hud {
    set_look("", "")
}
