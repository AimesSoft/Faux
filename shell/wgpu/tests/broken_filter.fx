module broken_filter : view
use std.game.*
use wgpu.gfx.*

system invalid in hud {
    set_post_shader("broken", "invalid wgsl")
}
