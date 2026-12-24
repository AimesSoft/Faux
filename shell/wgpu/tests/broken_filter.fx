module broken_filter : view
use wgpu.gfx.*

system invalid in hud {
    set_post_shader("broken", "invalid wgsl")
}
