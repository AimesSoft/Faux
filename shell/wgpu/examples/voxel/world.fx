// 100% 纯 Faux 编写的 3D 体素浮空岛模拟域示例（零外部素材、零 JS）。
module voxel.world : sim
use wgpu.input.*

/// 体素方块类型：
/// 1 = 草方块, 2 = 泥土, 3 = 石砖, 4 = 原木, 5 = 树叶, 6 = 泉水, 7 = 辉金灯笼
component Block {
    x: i32
    y: i32
    z: i32
    kind: i32
}

resource cam {
    x: fix
    y: fix
    z: fix
    yaw: fix
    pitch: fix
    move_w: bool
    move_s: bool
    move_a: bool
    move_d: bool
    move_up: bool
    move_dn: bool
}

resource state {
    hour: fix
    quality: i32
    radius: i32
    previous_radius: i32
    revision: i32
    previous_revision: i32
    elapsed: fix
    crystal_x: fix
    crystal_y: fix
    crystal_z: fix
    selected_slot: i32
}

phase input
phase update after input

fn place(x: i32, y: i32, z: i32, kind: i32) {
    spawn(Block { x: x, y: y, z: z, kind: kind })
}

/// 开局构建 3D 浮空岛、石质瞭望塔、水池与体素树。
fn setup() {
    alias cam = world.cam
    cam.x = 7.6
    cam.y = 4.3
    cam.z = 13.2
    cam.yaw = 0.46
    cam.pitch = -0.14
    world.state.hour = 0.32
    world.state.quality = 1
    world.state.radius = -1
    world.state.previous_radius = -1

    // 浮空岛底部锥形岩体（y = -2）
    for x in -1..2 {
        for z in -1..2 {
            place(x, -2, z, 3)
        }
    }

    // 浮空岛中层泥土与岩石（y = -1）
    for x in -2..3 {
        for z in -2..3 {
            let kind = if abs(x) == 2 or abs(z) == 2 { 3 } else { 2 }
            place(x, -1, z, kind)
        }
    }

    // 地表草皮与小泉水池（y = 0）
    for x in -3..4 {
        for z in -3..4 {
            let is_pond = x >= 1 and x <= 2 and z >= 1 and z <= 2
            let is_path = (x == 0 and z >= 0 and z <= 2) or (z == 0 and x >= -1 and x <= 1)
            if is_pond {
                place(x, 0, z, 6)
            } else if is_path {
                place(x, 0, z, 3)
            } else {
                place(x, 0, z, 1)
            }
        }
    }

    // 左侧石质瞭望塔（x = -2, z = -2）
    for y in 1..5 {
        place(-2, y, -2, 3)
    }
    place(-2, 5, -2, 7)
    place(-1, 1, -2, 3)
    place(-2, 1, -1, 3)

    // 右侧体素树（x = 2, z = -2）
    for y in 1..4 {
        place(2, y, -2, 4)
    }
    for dx in -1..2 {
        for dz in -1..2 {
            place(2 + dx, 4, -2 + dz, 5)
        }
    }
    place(2, 5, -2, 5)

    // 前景石柱与发光灯笼
    place(-2, 1, 2, 3)
    place(-2, 2, 2, 7)

    world.state.elapsed = 0.0
    world.state.crystal_x = 0.0
    world.state.crystal_y = 4.2
    world.state.crystal_z = 0.0
    world.state.selected_slot = 0
}

system handle_input in input {
    alias cam = world.cam
    alias st = world.state
    st.previous_radius = st.radius
    st.previous_revision = st.revision
    for ev in inputs(InputEvent) {
        match ev {
            InputEvent.Key(k, down) => {
                if down and k == "KeyT" { st.hour = 0.478 }
                if down and k == "KeyN" { st.hour = 0.936 }
                if down and k == "KeyQ" { st.quality = (st.quality + 1) % 3 }
                if down and k == "KeyR" { st.revision += 1 }
                if k == "KeyW" { cam.move_w = down }
                if k == "KeyS" { cam.move_s = down }
                if k == "KeyA" { cam.move_a = down }
                if k == "KeyD" { cam.move_d = down }
                if k == "Space" { cam.move_up = down }
                if k == "ShiftLeft" { cam.move_dn = down }
            }
            InputEvent.PointerDelta(dx, dy) => {
                cam.yaw -= dx
                cam.pitch = clamp(cam.pitch - dy, -1.2, 1.2)
            }
            InputEvent.Wheel(step) => {
                let next = (st.selected_slot + step) % 5
                st.selected_slot = if next < 0 { next + 5 } else { next }
            }
            InputEvent.Tick(dt) => {
                st.elapsed += dt
                st.hour += dt / 100.0
                let turns = cam.yaw * 0.15915
                let sy = sin_turns(turns)
                let cy = cos_turns(turns)
                let speed = 5.0 * dt
                if cam.move_w {
                    cam.x -= sy * speed
                    cam.z -= cy * speed
                }
                if cam.move_s {
                    cam.x += sy * speed
                    cam.z += cy * speed
                }
                if cam.move_a {
                    cam.x -= cy * speed
                    cam.z += sy * speed
                }
                if cam.move_d {
                    cam.x += cy * speed
                    cam.z -= sy * speed
                }
                if cam.move_up { cam.y += speed }
                if cam.move_dn { cam.y -= speed }
            }
            _ => {}
        }
    }
    st.radius = min(12, 2 + i32(st.elapsed*9.0))
}

system orbit_crystal in update {
    alias st = world.state
    let t = st.elapsed * 0.12
    st.crystal_x = cos_turns(t) * 2.1
    st.crystal_z = sin_turns(t) * 2.1
    st.crystal_y = 3.8 + sin_turns(t * 2.0) * 0.4
}
