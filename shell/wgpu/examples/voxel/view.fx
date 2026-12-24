// 3D 体素浮空岛的表现域渲染逻辑：纯 wgpu.gfx 调用，开放给表现域模组打补丁。
module voxel.view : view
use voxel.world.*
use wgpu.gfx.*

/// 天空背景色（可供模组通过 patch 改写）。
fn sky_color() -> Color {
    Color.rgb(0.21, 0.58, 0.91)
}

/// 主方向光配置（可供模组通过 patch 改写）。
fn setup_light() {
    let t = world.state.hour
    light(0.5 + f32(cos_turns(t)) * 0.65, f32(sin_turns(t)), f32(cos_turns(t)), intensity: 1.46, ambient: 0.36)
    atmosphere(f32(world.state.elapsed), 194.0, world.state.quality, 0.91, 0.38)
}

fn block_color(kind: i32) -> Color {
    if kind == 1 { return Color.rgb(0.42, 0.65, 0.25) }
    if kind == 2 { return Color.rgb(0.56, 0.38, 0.24) }
    if kind == 3 { return Color.rgb(0.58, 0.61, 0.66) }
    if kind == 4 { return Color.rgb(0.48, 0.31, 0.17) }
    if kind == 5 { return Color.rgb(0.96, 0.32, 0.14) }
    if kind == 6 { return Color.rgba(0.18, 0.58, 0.88, 0.88) }
    if kind == 7 { return Color.rgb(1.22, 0.62, 0.22) }
    Color.rgb(0.85, 0.85, 0.85)
}

system render_world in render {
    clear(sky_color())
    camera(
        f32(world.cam.x),
        f32(world.cam.y),
        f32(world.cam.z),
        f32(world.cam.yaw),
        f32(world.cam.pitch),
        fov: 55.0,
    )
    setup_light()
    lake()
    point_light(-2.0, 5.4, -1.2, 7.0, Color.rgb(4.0, 1.4, 0.18))
    point_light(2.4, 2.6, 2.0, 5.5, Color.rgb(3.4, 1.0, 0.12))
    point_light(-2.0, 2.0, 3.4, 6.0, Color.rgb(2.6, 0.8, 0.12))
    draw_box(-2.0, 6.0, -2.0, 3.0, 0.35, 3.0, Color.rgb(0.19,0.23,0.32))
    draw_box(-2.0, 6.4, -2.0, 2.0, 0.5, 2.0, Color.rgb(0.22,0.32,0.37))
    draw_box(-2.0, 6.9, -2.0, 0.38, 0.95, 0.38, Color.rgb(0.76,0.34,0.13))

    for (_, blk) in query(Block) {
        let h = if blk.kind == 6 { 0.82 } else { 1.0 }
        let cy = if blk.kind == 6 { f32(blk.y) - 0.09 } else { f32(blk.y) }
        draw_box(
            f32(blk.x),
            cy,
            f32(blk.z),
            1.0,
            h,
            1.0,
            block_color(blk.kind),
        )
    }

    // 绕岛旋转的悬浮晶核
    draw_box(
        f32(world.state.crystal_x),
        f32(world.state.crystal_y),
        f32(world.state.crystal_z),
        0.55,
        0.55,
        0.55,
        Color.rgb(0.32, 0.92, 0.96),
    )
}

// 每个分块覆盖 16×16 列，远山合并同高的台地，只交付朝外面和顶面。
fn tile(id: i32, rev: i32, x: i32, z: i32) {
    var faces: [i32] = []
    for i in 0..4 {
        for j in 0..4 {
            let a = x + i * 4
            let b = z + j * 4
            let u = fix(a) * 0.016
            let v = fix(b) * 0.012
            let h = abs(a) + abs(b)
            let ridge = sin_turns(u+v) * cos_turns(v) + 0.33 * cos_turns(u*2.0-v)
            let y = clamp(i32(ridge*9.0) + h / 11 - 6 - max(0, 11-abs(a+12)/3), 0, 28)
            let p = i * 4 + j * 1024
            let tone = abs(a*17+b*31) % 21
            if y == 0 or h < 23 {
                faces.push(p)
                faces.push(1028)
                faces.push(1475496)
                faces.push(p + 65536)
                faces.push(1028)
                faces.push(16777216 + 1535674)
            } else {
                let top = if y > 24 { 15004661 } else if y > 12 { 4154485 } else { 4423501 }
                faces.push(p + (y+1)*65536)
                faces.push(1028)
                faces.push(top + tone * 65793)
                for side in 2..6 {
                    let edge = if side == 2 { 1024 } else if side == 4 { 4 } else { 0 }
                    faces.push(p + edge + side*16777216)
                    faces.push(4 + (y+1)*256 + 10*65536)
                    faces.push(3495260 + tone * 65793)
                }
            }
        }
    }
    if rev%2 == 1 {
        faces.push(2*65536 + 5*256 + 4)
        faces.push(257)
        faces.push(2*16777216 + 16744704)
    }
    upload_chunk(id, rev, x, -2, z, faces)
}

fn fir(x: f32, y: f32, z: f32, size: f32) {
    draw_box(x,-0.95,z,size*3.3,1.4,size*3.3,Color.rgb(0.32,0.39,0.42))
    draw_box(x,-0.18,z,size*2.9,0.3,size*2.9,Color.rgb(0.36,0.53,0.22))
    let leaf = Color.rgb(0.08,0.37,0.30)
    draw_box(x,y,z,size,4.0*size,size,Color.rgb(0.28,0.17,0.15))
    for i in 0..4 {
        let w = size*(3.5-f32(i)*0.89)
        draw_box(x,y+(f32(i)+0.6)*size,z,w,1.25*size,w,leaf)
    }
}

// 造面只在新增环带和中心改动时执行，离线录制绘制命令也不需要查询显存。
system stream_tiles in render {
    let radius = world.state.radius
    let previous = world.state.previous_radius
    if previous < 0 or world.state.revision != world.state.previous_revision {
        tile(312,world.state.revision,0,0)
    }
    if radius > previous {
        for i in -radius..radius+1 {
            for j in -radius..radius+1 {
                if max(abs(i), abs(j)) > max(0,previous) {
                    tile((i+12)*25+j+12,0,i*16,j*16)
                }
            }
        }
    }
}

fn lake() {
    let radius = world.state.radius
    for i in -radius..radius+1 {
        for j in -radius..radius+1 {
            draw_mesh((i+12)*25+j+12)
        }
    }
    if world.state.previous_radius < 0 {
        begin_mesh(700,0)
        for i in 0..12 {
            let a = f32(i)
            let r = f32(i%3)*0.33+0.7
            fir(-17.0+a*0.85,0.0,-8.0-a*1.7,r)
            fir(10.0+a*1.3,0.0,-7.0-a,r)
        }
        fir(-6.0,0.0,0.0,1.3)
        fir(-8.0,0.0,2.0,0.95)
        fir(7.6,0.0,-4.0,1.1)
        // 灯塔的檐梁和灯笼外框。
        let wood = Color.rgb(0.31,0.16,0.16)
        for i in 0..4 {
            let x = f32(i%2)*1.3-2.65
            let z = f32(i/2)*1.3-2.65
            draw_box(x,3.3,z,0.18,5.2,0.18,wood)
            draw_box(x,5.96,z,0.22,0.28,3.4,wood)
        }
        for i in 0..3 {
            draw_box(-2.0,1.1+f32(i)*1.65,-2.0,1.86,0.22,1.86,wood)
        }
        draw_box(-2.0,5.68,-2.0,2.5,0.15,2.5,Color.rgb(0.96,0.39,0.08))
        draw_box(-2.0,2.85,2.0,1.25,0.22,1.25,wood)
        draw_box(1.65,4.98,-2.2,2.2,0.97,2.7,Color.rgb(0.99,0.47,0.2))
        draw_box(3.1,3.7,-1.1,1.7,0.8,1.45,Color.rgb(0.86,0.22,0.08))
        for i in 0..20 {
            let x = f32(i*7%11)*0.49-2.8
            let z = f32(i*5%17)*0.27-1.6
            if x < -0.6 or z < 0.0 {
                draw_box(x,0.7,z,0.14,0.54,0.14,Color.rgb(0.39,0.73,0.16))
                draw_box(x,1.0,z,0.24,0.21,0.24,Color.rgb(0.99,0.64,0.15))
            }
        }
        for i in 0..10 {
            draw_box(0.0,0.2,4.0+f32(i),2.4,0.4,0.94,Color.rgb(0.54+f32(i%3)*0.04,0.34,0.25))
        }
        for i in 0..2 {
            let x = f32(i)*2.6-1.3
            draw_box(x,0.1,8.5,0.32,3.5,0.32,Color.rgb(0.36,0.21,0.15))
            draw_box(x,1.85,8.5,0.46,0.68,0.46,block_color(7))
            draw_box(x,2.21,8.5,0.66,0.13,0.66,Color.rgb(0.13,0.15,0.21))
            for j in 0..3 {
                draw_box(x,0.1,4.0+1.5*f32(j),0.25,2.25,0.25,Color.rgb(0.39,0.26,0.23))
            }
            draw_box(x,1.2,6.2,0.18,0.16,4.7,Color.rgb(0.71,0.36,0.21))
        }
        end_mesh()
    }
    draw_mesh(700)
    point_light(0.0,2.0,8.5,5.0,Color.rgb(4.0,1.9,0.24))
}

system render_hud in hud {
    draw_rect_2d(75.0,16.0,128.0,32.0,Color.rgba(0.02,0.04,0.07,0.63))
    draw_text_2d(89.0,22.0,"浮岛·湖光",Color.rgb(1.0,0.94,0.77),2.5)
}
