//! 曲面、常驻摆放、带骨骼的曲面、三角带与光点：常驻网格，以及每一遍画面各自的剔除、排序和合批。
use super::pipes::{Pipe, Pipes};
use super::*;
use crate::surface::{Ball, CLEAR, MAX_BONES, Scatter, Skin, Upload, Vertex};
use std::ops::Range;
use wgpu::{VertexBufferLayout, VertexStepMode, vertex_attr_array};

pub(super) const VERTEX: VertexBufferLayout<'static> = VertexBufferLayout {
    array_stride: std::mem::size_of::<Vertex>() as u64,
    step_mode: VertexStepMode::Vertex,
    attributes: &vertex_attr_array![0 => Uint16x4, 1 => Snorm8x4, 2 => Unorm8x4, 3 => Unorm16x2],
};
pub(super) const PLACE: VertexBufferLayout<'static> = VertexBufferLayout {
    array_stride: std::mem::size_of::<Place>() as u64,
    step_mode: VertexStepMode::Instance,
    attributes: &vertex_attr_array![
        4 => Float32x4, 5 => Float32x4, 6 => Float16x4, 7 => Float16x4, 8 => Float32x2, 9 => Uint32
    ],
};
pub(super) const SKIN: VertexBufferLayout<'static> = VertexBufferLayout {
    array_stride: std::mem::size_of::<Skin>() as u64,
    step_mode: VertexStepMode::Vertex,
    attributes: &vertex_attr_array![10 => Uint8x4, 11 => Unorm8x4],
};
pub(super) const STRIP: VertexBufferLayout<'static> = VertexBufferLayout {
    array_stride: std::mem::size_of::<StripVertex>() as u64,
    step_mode: VertexStepMode::Vertex,
    attributes: &vertex_attr_array![0 => Float32x4, 1 => Float32x3, 2 => Float32x4, 3 => Float32x2],
};
pub(super) const SPARK: VertexBufferLayout<'static> = VertexBufferLayout {
    array_stride: 32,
    step_mode: VertexStepMode::Instance,
    attributes: &vertex_attr_array![0 => Float32x4, 1 => Float32x4],
};

/// 一份实例：网格原点与格距已折进位置和大小，着色器直接用整数坐标。
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
struct Place {
    pos: [f32; 3],
    scale: f32,
    turn: [f32; 4],
    tint: [u16; 4],
    line: [u16; 4],
    extra: f32,
    width: f32,
    bone: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct StripVertex {
    pos: [f32; 3],
    material: f32,
    normal: [f32; 3],
    color: [f32; 4],
    uv: [f32; 2],
}

/// 画风可以在顶点阶段挪动表面，剔除时多留的余量。
const SWAY: f32 = 1.;

/// 32 位浮点数转 16 位；颜色只需要有限的非极端值。
fn half(v: f32) -> u16 {
    let bits = v.clamp(-65504., 65504.).to_bits();
    let sign = (bits >> 16 & 0x8000) as u16;
    let magnitude = bits & 0x7fff_ffff;
    if magnitude < 0x3880_0000 || v.is_nan() {
        return sign;
    }
    sign | ((magnitude - 0x3800_0000 + 0x1000) >> 13) as u16
}

fn rotate(q: [f32; 4], v: [f32; 3]) -> [f32; 3] {
    let [x, y, z, w] = q;
    let t = [2. * (y * v[2] - z * v[1]), 2. * (z * v[0] - x * v[2]), 2. * (x * v[1] - y * v[0])];
    [
        v[0] + w * t[0] + y * t[2] - z * t[1],
        v[1] + w * t[1] + z * t[0] - x * t[2],
        v[2] + w * t[2] + x * t[1] - y * t[0],
    ]
}

/// 视锥的六个平面，法线朝里且已归一。
pub(super) struct Frustum([[f32; 4]; 6]);
impl Frustum {
    pub fn new(m: &[[f32; 4]; 4]) -> Self {
        Self([(0, 1., 1.), (0, -1., 1.), (1, 1., 1.), (1, -1., 1.), (2, 1., 0.), (2, -1., 1.)].map(
            |(axis, sign, w)| {
                let plane = [0, 1, 2, 3].map(|i| sign * m[i][axis] + w * m[i][3]);
                let len = (plane[0].powi(2) + plane[1].powi(2) + plane[2].powi(2)).sqrt().max(1e-12);
                plane.map(|v| v / len)
            },
        ))
    }
    fn sees(&self, ball: &Ball) -> bool {
        let [x, y, z] = ball.center;
        self.0.iter().all(|p| p[0] * x + p[1] * y + p[2] * z + p[3] >= -ball.radius)
    }
}

pub(super) struct Mesh {
    pub rev: i32,
    /// 每次上传都不同，用来发现摆放所指的网格已经换过。
    serial: u64,
    origin: [f32; 3],
    step: f32,
    texture: i32,
    ball: Ball,
    bones: Vec<Ball>,
    vertices: wgpu::Buffer,
    skin: Option<wgpu::Buffer>,
    indices: wgpu::Buffer,
    format: wgpu::IndexFormat,
    lined: u32,
    opaque: u32,
    count: u32,
}

struct Set {
    scatter: Scatter,
    /// 按哪次上传的网格折算过，以及折算好的实例。
    built: Option<(u64, wgpu::Buffer)>,
}

/// 每帧重写、只增不减的缓冲。
struct Stream {
    buffer: wgpu::Buffer,
    usage: wgpu::BufferUsages,
}
impl Stream {
    fn new(device: &wgpu::Device, usage: wgpu::BufferUsages, size: u64) -> Self {
        let usage = usage | wgpu::BufferUsages::COPY_DST;
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("frame_stream"),
            size,
            usage,
            mapped_at_creation: false,
        });
        Self { buffer, usage }
    }
    /// 写入整批数据；缓冲换过时返回真。
    fn write<T: Pod>(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, data: &[T]) -> bool {
        let bytes: &[u8] = bytemuck::cast_slice(data);
        let grown = bytes.len() as u64 > self.buffer.size();
        if grown {
            *self = Self::new(device, self.usage, (bytes.len() as u64).next_power_of_two());
        }
        if !bytes.is_empty() {
            queue.write_buffer(&self.buffer, 0, bytes);
        }
        grown
    }
}

/// 这一帧要画的一份曲面。
struct Item {
    mesh: i32,
    layer: u8,
    clear: bool,
    ball: Ball,
    place: Place,
}

impl Item {
    /// 影子用的包围球：画风只会让人物的衣发略微摆动，不必留足余量。
    fn tight(&self) -> Ball {
        Ball { radius: self.ball.radius - SWAY + 0.2, ..self.ball }
    }
}

/// 包住两个球的球。
fn join(a: Ball, b: Ball) -> Ball {
    let to = [0, 1, 2].map(|i| b.center[i] - a.center[i]);
    let gap = to.iter().map(|v| v * v).sum::<f32>().sqrt();
    if gap + b.radius <= a.radius {
        return a;
    }
    if gap + a.radius <= b.radius {
        return b;
    }
    let radius = (gap + a.radius + b.radius) * 0.5;
    let t = (radius - a.radius) / gap;
    Ball { center: [0, 1, 2].map(|i| a.center[i] + to[i] * t), radius }
}

#[derive(Clone, Copy, PartialEq)]
enum Part {
    Solid,
    /// 要描边的面。
    Lined,
    Clear,
    All,
}

struct Draw {
    mesh: i32,
    /// 实例来自常驻摆放，否则来自这一帧的实例流。
    set: Option<i32>,
    part: Part,
    places: Range<u32>,
}

enum Clear {
    Mesh(Draw),
    Strip(Range<u32>),
}

/// 一遍画面里要画的内容。
#[derive(Default)]
pub(super) struct Seen {
    solid: Vec<Draw>,
    lines: Vec<Draw>,
    strips: Vec<Range<u32>>,
    clear: Vec<Clear>,
    sparks: Range<u32>,
}

/// 观察一遍画面所需的条件。
pub(super) struct Eye {
    pub frustum: Frustum,
    pub pos: [f32; 3],
    pub bit: u8,
    /// 只收投影的不透明网格。
    pub shadow: bool,
    /// 完全落在这个近处阴影范围里的曲面已经画过影子，不必再收。
    pub near: Option<[[f32; 4]; 4]>,
}

/// 物体整个落在近处阴影的可用范围里。
fn held(near: &[[f32; 4]; 4], ball: &Ball) -> bool {
    [0, 1].iter().all(|&axis| {
        let row = [0, 1, 2].map(|i| near[i][axis]);
        let at = (0..3).map(|i| row[i] * ball.center[i]).sum::<f32>() + near[3][axis];
        let reach = row.iter().map(|v| v * v).sum::<f32>().sqrt() * ball.radius;
        at.abs() + reach < NEAR_EDGE
    })
}

/// 近处阴影从这里开始向大范围阴影过渡，与 look.wgsl 一致。
const NEAR_EDGE: f32 = 0.9;

pub(super) struct World {
    meshes: HashMap<i32, Mesh>,
    sets: HashMap<i32, Set>,
    /// 从文件装载的网格来自哪里；装载失败的也记着。
    pub files: HashMap<i32, String>,
    serial: u64,
    items: Vec<Item>,
    shown_sets: Vec<(i32, u8)>,
    places: Vec<Place>,
    bones: Vec<[f32; 4]>,
    strips: Vec<StripVertex>,
    /// 三角带：顶点范围、进哪个世界、是否半透明、包围球。
    strip_items: Vec<(Range<u32>, u8, bool, Ball)>,
    sparks: Vec<[f32; 8]>,
    place_stream: Stream,
    bone_stream: Stream,
    strip_stream: Stream,
    spark_stream: Stream,
}

impl World {
    pub fn new(device: &wgpu::Device) -> Self {
        let vertex = || Stream::new(device, wgpu::BufferUsages::VERTEX, 4096);
        Self {
            meshes: HashMap::new(),
            sets: HashMap::new(),
            files: HashMap::new(),
            serial: 0,
            items: vec![],
            shown_sets: vec![],
            places: vec![],
            bones: vec![],
            strips: vec![],
            strip_items: vec![],
            sparks: vec![],
            place_stream: vertex(),
            strip_stream: vertex(),
            spark_stream: vertex(),
            bone_stream: Stream::new(device, wgpu::BufferUsages::STORAGE, 4096),
        }
    }

    pub fn clear(&mut self) {
        self.meshes.clear();
        self.sets.clear();
        self.files.clear();
    }

    pub fn loaded(&self, id: i32, path: &str) -> bool {
        self.files.get(&id).is_some_and(|p| p == path)
    }

    pub fn remove(&mut self, id: i32) {
        self.meshes.remove(&id);
        self.sets.remove(&id);
        self.files.remove(&id);
    }

    /// 有没有只在倒影里的投影物；有就得为倒影另画一张阴影图。
    pub fn split(&self, frame: &FrameCommands) -> bool {
        self.items.iter().any(|i| i.layer == 2 && !i.clear)
            || frame.mesh_states.iter().any(|s| s.0 == 2)
            || frame.boxes.iter().any(|b| b.layer == 2)
    }

    /// 近处阴影对准哪里：看得见的带骨骼物体从近到远收进一个球，装不下就停。
    /// 半径取成档，免得随动作一直变。没有带骨骼的物体时取相机前方的一段。
    pub fn focus(&self, view_proj: &[[f32; 4]; 4], eye: [f32; 3], forward: [f32; 3]) -> ([f32; 3], f32) {
        const MOST: f32 = 5.;
        const FAR: f32 = 16.;
        let frustum = Frustum::new(view_proj);
        let gap = |a: [f32; 3], b: [f32; 3]| (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f32>().sqrt();
        let mut balls: Vec<(f32, Ball)> = self
            .items
            .iter()
            .filter(|i| i.layer & 1 != 0 && !i.clear && self.meshes[&i.mesh].skin.is_some())
            .filter(|i| frustum.sees(&i.ball))
            .map(|i| (gap(i.ball.center, eye), i.tight()))
            .filter(|(far, _)| *far < FAR)
            .collect();
        balls.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut all: Option<Ball> = None;
        for (_, ball) in balls {
            let next = all.map_or(ball, |all| join(all, ball));
            if next.radius <= MOST {
                all = Some(next);
            }
        }
        match all {
            Some(ball) => (ball.center, 2f32.powf(((ball.radius / NEAR_EDGE).max(0.5).log2() * 4.).ceil() / 4.)),
            None => ([0, 1, 2].map(|i| eye[i] + forward[i] * 4.5), 6.),
        }
    }

    pub fn bone_buffer(&self) -> &wgpu::Buffer {
        &self.bone_stream.buffer
    }

    pub fn upload(&mut self, device: &wgpu::Device, upload: &Upload) {
        self.sets.remove(&upload.id);
        self.files.remove(&upload.id);
        if self.meshes.get(&upload.id).is_some_and(|m| m.rev == upload.rev) {
            return;
        }
        let buffer = |contents: &[u8], usage| {
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("surface"), contents, usage })
        };
        let vertex = wgpu::BufferUsages::VERTEX;
        let index = wgpu::BufferUsages::INDEX;
        // 小网格用 16 位索引，省一半带宽。
        let (indices, format) = if upload.vertices.len() <= 65535 {
            let mut short: Vec<u16> = upload.indices.iter().map(|&i| i as u16).collect();
            short.resize(short.len().next_multiple_of(2), 0);
            (buffer(bytemuck::cast_slice(&short), index), wgpu::IndexFormat::Uint16)
        } else {
            (buffer(bytemuck::cast_slice(&upload.indices), index), wgpu::IndexFormat::Uint32)
        };
        self.serial += 1;
        self.meshes.insert(
            upload.id,
            Mesh {
                rev: upload.rev,
                serial: self.serial,
                origin: upload.origin,
                step: upload.step,
                texture: upload.texture,
                ball: upload.ball,
                bones: upload.bones.clone(),
                vertices: buffer(bytemuck::cast_slice(&upload.vertices), vertex),
                skin: (!upload.skin.is_empty()).then(|| buffer(bytemuck::cast_slice(&upload.skin), vertex)),
                indices,
                format,
                lined: upload.lined,
                opaque: upload.opaque,
                count: upload.indices.len() as u32,
            },
        );
    }

    pub fn upload_set(&mut self, scatter: &Scatter) {
        self.meshes.remove(&scatter.id);
        self.files.remove(&scatter.id);
        if self.sets.get(&scatter.id).is_none_or(|s| s.scatter.rev != scatter.rev) {
            self.sets.insert(scatter.id, Set { scatter: scatter.clone(), built: None });
        }
    }

    /// 整理这一帧的摆放、骨骼、三角带与光点。
    pub fn begin(&mut self, device: &wgpu::Device, frame: &FrameCommands) {
        self.items.clear();
        self.shown_sets.clear();
        self.places.clear();
        self.bones.clear();
        self.strips.clear();
        self.strip_items.clear();
        self.sparks.clear();
        const REST: ([f32; 3], [f32; 4], f32, [f32; 4], f32) = ([0.; 3], [0., 0., 0., 1.], 1., [1.; 4], 0.);
        for (i, id) in frame.draw_meshes.iter().enumerate() {
            let (layer, outline) = frame.mesh_states.get(i).copied().unwrap_or((3, 0));
            if self.sets.contains_key(id) {
                self.shown_sets.push((*id, layer));
            } else {
                self.add(frame, *id, REST, layer, outline, &[]);
            }
        }
        for d in &frame.surface_draws {
            let rest = (d.pos, d.turn, d.scale, d.tint, d.extra);
            self.add(frame, d.mesh, rest, d.layer, d.outline, &frame.poses[d.pose.clone()]);
        }
        // 同一网格排在一起，描边的又排在一起，两者都能合成一次实例绘制。
        self.items.sort_by_key(|i| (i.mesh, i.place.width > 0.));
        for (id, _) in &self.shown_sets {
            let set = self.sets.get_mut(id).unwrap();
            let Some(mesh) = self.meshes.get(&set.scatter.mesh).filter(|m| m.skin.is_none()) else { continue };
            if set.built.as_ref().is_some_and(|(serial, _)| *serial == mesh.serial) {
                continue;
            }
            let places = set.scatter.spots.iter().map(|s| {
                let turn = crate::commands::turn(s.yaw, 0., 0.);
                mesh.place((s.pos, turn, s.size, [1.; 4], s.extra), [0.; 5], None)
            });
            let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("scatter"),
                contents: bytemuck::cast_slice(&places.collect::<Vec<_>>()),
                usage: wgpu::BufferUsages::VERTEX,
            });
            set.built = Some((mesh.serial, buffer));
        }
        for strip in &frame.strips {
            self.add_strip(strip);
        }
    }

    fn add(
        &mut self,
        frame: &FrameCommands,
        id: i32,
        (pos, turn, scale, tint, extra): ([f32; 3], [f32; 4], f32, [f32; 4], f32),
        layer: u8,
        outline: u32,
        pose: &[f32],
    ) {
        let Some(mesh) = self.meshes.get(&id) else { return };
        if mesh.count == 0 {
            return;
        }
        let mut ball = mesh.ball;
        let mut bone = None;
        if mesh.skin.is_some() {
            const STAND: [f32; 12] = [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0.];
            let rest;
            let pose = if pose.is_empty() {
                rest = STAND.repeat(mesh.bones.len());
                &rest
            } else {
                pose
            };
            if pose.len() < mesh.bones.len() * 12 {
                return eprintln!("faux-wgpu: 曲面 {id} 的姿势少于 {} 块骨头", mesh.bones.len());
            }
            bone = Some(self.bones.len() as u32);
            let (mut lo, mut hi) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
            for (m, part) in pose.as_chunks::<12>().0.iter().zip(&mesh.bones) {
                let row = |r: usize, p: [f32; 3]| m[r * 4] * p[0] + m[r * 4 + 1] * p[1] + m[r * 4 + 2] * p[2] + m[r * 4 + 3];
                if part.radius >= 0. {
                    let stretch = (0..3).map(|c| (m[c].powi(2) + m[4 + c].powi(2) + m[8 + c].powi(2)).sqrt()).sum::<f32>();
                    // 三列长度之和是放大倍数的上界；接近刚体时用一更紧。
                    let reach = part.radius * if (stretch - 3.).abs() < 0.03 { 1.02 } else { stretch };
                    for r in 0..3 {
                        let c = row(r, part.center);
                        lo[r] = lo[r].min(c - reach);
                        hi[r] = hi[r].max(c + reach);
                    }
                }
                for r in 0..3 {
                    let k = mesh.step;
                    self.bones.push([m[r * 4] * k, m[r * 4 + 1] * k, m[r * 4 + 2] * k, row(r, mesh.origin)]);
                }
            }
            let center = [0, 1, 2].map(|i| (lo[i] + hi[i]) * 0.5);
            let radius = (0..3).map(|i| ((hi[i] - lo[i]) * 0.5).powi(2)).sum::<f32>().sqrt();
            ball = Ball { center, radius };
        }
        let line = outline.checked_sub(1).map_or([0.; 5], |i| frame.outlines[i as usize]);
        let offset = rotate(turn, ball.center);
        let item = Item {
            mesh: id,
            layer,
            clear: tint[3] < 0.99,
            ball: Ball {
                center: [0, 1, 2].map(|i| pos[i] + scale * offset[i]),
                radius: ball.radius * scale + SWAY,
            },
            place: mesh.place((pos, turn, scale, tint, extra), line, bone),
        };
        self.items.push(item);
    }

    fn add_strip(&mut self, strip: &crate::protocol::StripCmd) {
        let first = self.strips.len() as u32;
        let points = strip.points.as_chunks::<9>().0;
        let at = |i: usize| [points[i][0], points[i][1], points[i][2]];
        let (mut lo, mut hi) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
        let vertices: Vec<StripVertex> = (0..points.len())
            .map(|i| {
                let m = i.clamp(1, points.len() - 2);
                let (a, b, c) = (at(m - 1), at(m), at(m + 1));
                let (u, v) = ([0, 1, 2].map(|k| b[k] - a[k]), [0, 1, 2].map(|k| c[k] - a[k]));
                let flip = if m % 2 == 0 { -1. } else { 1. };
                let n = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
                let p = points[i];
                for k in 0..3 {
                    lo[k] = lo[k].min(p[k]);
                    hi[k] = hi[k].max(p[k]);
                }
                StripVertex {
                    pos: at(i),
                    material: strip.material,
                    normal: normalize3(n.map(|k| k * flip)),
                    color: [p[3], p[4], p[5], p[6]],
                    uv: [p[7], p[8]],
                }
            })
            .collect();
        for i in 0..points.len() - 2 {
            let [a, b] = if i % 2 == 0 { [i, i + 1] } else { [i + 1, i] };
            self.strips.extend([vertices[a], vertices[b], vertices[i + 2]]);
        }
        let ball = Ball {
            center: [0, 1, 2].map(|i| (lo[i] + hi[i]) * 0.5),
            radius: (0..3).map(|i| ((hi[i] - lo[i]) * 0.5).powi(2)).sum::<f32>().sqrt() + SWAY,
        };
        let clear = strip.material >= CLEAR as f32;
        self.strip_items.push((first..self.strips.len() as u32, strip.layer, clear, ball));
    }

    /// 挑出一遍画面看得见的内容，实例接在这一帧的实例流后面。
    pub fn see(&mut self, frame: &FrameCommands, eye: &Eye) -> Seen {
        let mut seen = Seen::default();
        let far = |ball: &Ball| {
            (0..3).map(|i| (ball.center[i] - eye.pos[i]).powi(2)).sum::<f32>().sqrt() + ball.radius
        };
        // 半透明按包围球最远处从远到近，铺在脚下的大片水面先于其上的小物体。
        let mut clear: Vec<(f32, Result<usize, Clear>)> = vec![];
        for (i, item) in self.items.iter().enumerate() {
            if item.layer & eye.bit == 0 || !eye.frustum.sees(&item.ball) {
                continue;
            }
            if eye.near.is_some_and(|near| held(&near, &item.tight())) {
                continue;
            }
            let mesh = &self.meshes[&item.mesh];
            let at = self.places.len() as u32;
            if mesh.opaque > 0 && !item.clear {
                self.places.push(item.place);
                extend(&mut seen.solid, item.mesh, Part::Solid, at);
                if item.place.width > 0. && mesh.lined > 0 && !eye.shadow {
                    extend(&mut seen.lines, item.mesh, Part::Lined, at);
                }
            }
            if !eye.shadow && (item.clear || mesh.opaque < mesh.count) {
                clear.push((far(&item.ball), Ok(i)));
            }
        }
        for (id, layer) in &self.shown_sets {
            let set = &self.sets[id].scatter;
            let Some(mesh) = self.meshes.get(&set.mesh) else { continue };
            if layer & eye.bit == 0 || self.sets[id].built.is_none() || mesh.count == 0 {
                continue;
            }
            // 任意转向都包得住：以摆放点为心，到网格最远处为半径。
            let reach = (0..3).map(|i| mesh.ball.center[i].powi(2)).sum::<f32>().sqrt() + mesh.ball.radius;
            let mut ranges: Vec<(f32, Range<u32>)> = vec![];
            for (first, count, ball) in &set.tiles {
                let ball = Ball { radius: ball.radius + reach * set.size + SWAY, ..*ball };
                if !eye.frustum.sees(&ball) {
                    continue;
                }
                match ranges.last_mut() {
                    Some((d, r)) if r.end == *first && mesh.opaque == mesh.count => {
                        r.end += count;
                        *d = d.max(far(&ball));
                    }
                    _ => ranges.push((far(&ball), *first..first + count)),
                }
            }
            for (distance, places) in ranges {
                let draw = |part| Draw { mesh: set.mesh, set: Some(*id), part, places: places.clone() };
                if mesh.opaque > 0 {
                    seen.solid.push(draw(Part::Solid));
                }
                if mesh.opaque < mesh.count && !eye.shadow {
                    clear.push((distance, Err(Clear::Mesh(draw(Part::Clear)))));
                }
            }
        }
        if eye.shadow {
            return seen;
        }
        for (range, layer, translucent, ball) in &self.strip_items {
            if layer & eye.bit == 0 || !eye.frustum.sees(ball) {
                continue;
            }
            if *translucent {
                clear.push((far(ball), Err(Clear::Strip(range.clone()))));
            } else {
                seen.strips.push(range.clone());
            }
        }
        clear.sort_by(|a, b| b.0.total_cmp(&a.0));
        for (_, what) in clear {
            match what {
                Err(draw) => seen.clear.push(draw),
                Ok(i) => {
                    let item = &self.items[i];
                    let part = if item.clear { Part::All } else { Part::Clear };
                    let at = self.places.len() as u32;
                    self.places.push(item.place);
                    match seen.clear.last_mut() {
                        Some(Clear::Mesh(d)) if d.set.is_none() && d.mesh == item.mesh && d.part == part => {
                            d.places.end += 1
                        }
                        _ => seen.clear.push(Clear::Mesh(Draw { mesh: item.mesh, set: None, part, places: at..at + 1 })),
                    }
                }
            }
        }
        // 光点整批画在最后，自己从远到近。
        let first = self.sparks.len();
        for (layer, points) in &frame.sparks {
            if layer & eye.bit != 0 {
                let visible = |p: &&[f32; 8]| eye.frustum.sees(&Ball { center: [p[0], p[1], p[2]], radius: p[3].abs() + SWAY });
                self.sparks.extend(points.as_chunks::<8>().0.iter().filter(visible));
            }
        }
        let depth = |p: &[f32; 8]| (0..3).map(|i| (p[i] - eye.pos[i]).powi(2)).sum::<f32>();
        self.sparks[first..].sort_by_cached_key(|p| std::cmp::Reverse(depth(p).to_bits()));
        seen.sparks = first as u32..self.sparks.len() as u32;
        seen
    }

    /// 各遍都挑完以后提交这一帧的数据；骨骼缓冲换过时返回真，要重建绑定。
    pub fn flush(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) -> bool {
        self.place_stream.write(device, queue, &self.places);
        self.strip_stream.write(device, queue, &self.strips);
        self.spark_stream.write(device, queue, &self.sparks);
        debug_assert!(self.meshes.values().all(|m| m.bones.len() <= MAX_BONES));
        self.bone_stream.write(device, queue, &self.bones)
    }

    fn mesh(&self, pass: &mut wgpu::RenderPass, draw: &Draw) {
        let mesh = &self.meshes[&draw.mesh];
        let places = match draw.set {
            Some(id) => &self.sets[&id].built.as_ref().unwrap().1,
            None => &self.place_stream.buffer,
        };
        pass.set_vertex_buffer(0, mesh.vertices.slice(..));
        pass.set_vertex_buffer(1, places.slice(..));
        if let Some(skin) = &mesh.skin {
            pass.set_vertex_buffer(2, skin.slice(..));
        }
        pass.set_index_buffer(mesh.indices.slice(..), mesh.format);
        let indices = match draw.part {
            Part::Solid => 0..mesh.opaque,
            Part::Lined => 0..mesh.lined,
            Part::Clear => mesh.opaque..mesh.count,
            Part::All => 0..mesh.count,
        };
        pass.draw_indexed(indices, 0, draw.places.clone());
    }

    fn batch(
        &self,
        pass: &mut wgpu::RenderPass,
        pipes: &Pipes,
        textures: Option<&HashMap<i32, wgpu::BindGroup>>,
        [plain, skinned]: [Pipe; 2],
        mirrored: bool,
        draws: &[Draw],
    ) {
        let mut last = None;
        for draw in draws {
            let mesh = &self.meshes[&draw.mesh];
            let pipe = if mesh.skin.is_some() { skinned } else { plain };
            if last != Some(pipe) {
                pass.set_pipeline(pipes.get(pipe, mirrored));
                last = Some(pipe);
            }
            if let Some(textures) = textures {
                pass.set_bind_group(1, textures.get(&mesh.texture).unwrap_or(&textures[&-1]), &[]);
            }
            self.mesh(pass, draw);
        }
    }

    pub fn draw_shadow(&self, pass: &mut wgpu::RenderPass, pipes: &Pipes, seen: &Seen) {
        self.batch(pass, pipes, None, [Pipe::ShadowSurface, Pipe::ShadowSkinned], false, &seen.solid);
    }

    pub fn draw_solid(
        &self,
        pass: &mut wgpu::RenderPass,
        pipes: &Pipes,
        textures: &HashMap<i32, wgpu::BindGroup>,
        seen: &Seen,
        mirrored: bool,
    ) {
        self.batch(pass, pipes, Some(textures), [Pipe::Surface, Pipe::Skinned], mirrored, &seen.solid);
        if !seen.strips.is_empty() {
            pass.set_pipeline(pipes.get(Pipe::Strip, mirrored));
            pass.set_bind_group(1, &textures[&-1], &[]);
            pass.set_vertex_buffer(0, self.strip_stream.buffer.slice(..));
            for range in &seen.strips {
                pass.draw(range.clone(), 0..1);
            }
        }
    }

    /// 描边会淡出，要等天空画好再叠上去。
    pub fn draw_lines(
        &self,
        pass: &mut wgpu::RenderPass,
        pipes: &Pipes,
        textures: &HashMap<i32, wgpu::BindGroup>,
        seen: &Seen,
        mirrored: bool,
    ) {
        self.batch(pass, pipes, Some(textures), [Pipe::Line, Pipe::SkinnedLine], mirrored, &seen.lines);
    }

    pub fn draw_clear(
        &self,
        pass: &mut wgpu::RenderPass,
        pipes: &Pipes,
        textures: &HashMap<i32, wgpu::BindGroup>,
        seen: &Seen,
        mirrored: bool,
    ) {
        for item in &seen.clear {
            match item {
                Clear::Mesh(draw) => {
                    let pair = [Pipe::SurfaceClear, Pipe::SkinnedClear];
                    self.batch(pass, pipes, Some(textures), pair, mirrored, std::slice::from_ref(draw));
                }
                Clear::Strip(range) => {
                    pass.set_pipeline(pipes.get(Pipe::StripClear, mirrored));
                    pass.set_bind_group(1, &textures[&-1], &[]);
                    pass.set_vertex_buffer(0, self.strip_stream.buffer.slice(..));
                    pass.draw(range.clone(), 0..1);
                }
            }
        }
        if !seen.sparks.is_empty() {
            pass.set_pipeline(pipes.get(Pipe::Spark, mirrored));
            pass.set_bind_group(1, &textures[&-1], &[]);
            pass.set_vertex_buffer(0, self.spark_stream.buffer.slice(..));
            pass.draw(0..4, seen.sparks.clone());
        }
    }
}

/// 接着上一条同网格的绘制往后延一份，接不上就另起一条。
fn extend(draws: &mut Vec<Draw>, mesh: i32, part: Part, at: u32) {
    match draws.last_mut() {
        Some(d) if d.mesh == mesh && d.places.end == at => d.places.end += 1,
        _ => draws.push(Draw { mesh, set: None, part, places: at..at + 1 }),
    }
}

impl Mesh {
    fn place(
        &self,
        (pos, turn, scale, tint, extra): ([f32; 3], [f32; 4], f32, [f32; 4], f32),
        line: [f32; 5],
        bone: Option<u32>,
    ) -> Place {
        // 带骨骼时原点与格距已经乘进骨骼矩阵。
        let (pos, scale) = match bone {
            Some(_) => (pos, scale),
            None => {
                let offset = rotate(turn, self.origin);
                ([0, 1, 2].map(|i| pos[i] + scale * offset[i]), scale * self.step)
            }
        };
        let [width, r, g, b, a] = line;
        Place {
            pos,
            scale,
            turn,
            tint: tint.map(half),
            line: [r, g, b, a].map(half),
            extra,
            width,
            bone: bone.unwrap_or(0),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn half_floats_keep_colors() {
        assert_eq!([0., 1., -2., 0.5, 65504., 1e9, 1e-9, f32::NAN].map(half), [0, 0x3c00, 0xc000, 0x3800, 0x7bff, 0x7bff, 0, 0]);
        assert_eq!(std::mem::size_of::<Place>(), 60);
    }

    #[test]
    fn near_shadow_holds_only_what_fits() {
        let ball = |x: f32, radius| Ball { center: [x, 1., 0.], radius };
        assert_eq!(join(ball(0., 1.), ball(3., 1.)), ball(1.5, 2.5));
        assert_eq!(join(ball(0., 3.), ball(1., 1.)), ball(0., 3.));
        assert_eq!(join(ball(1., 1.), ball(0., 3.)), ball(0., 3.));
        let near = effects::sun_matrix([0., 1., 0.], 4., normalize3([0.3, 0.8, -0.2]), 2);
        assert!(held(&near, &ball(0., 3.5)));
        assert!(!held(&near, &ball(0., 3.7)));
        assert!(!held(&near, &ball(9., 1.)));
    }

    #[test]
    fn frustum_matches_the_box_test() {
        let proj = mat4_perspective(1., 1.5, 0.1, 512.);
        let m = mat4_mul(proj, mat4_look_fps([1., 2., 3.], 0.4, -0.2));
        let frustum = Frustum::new(&m);
        let ahead = rotate(crate::commands::turn(0.4, -0.2, 0.), [0., 0., -10.]);
        let ball = |s: f32| Ball { center: [1. + ahead[0] * s, 2. + ahead[1] * s, 3. + ahead[2] * s], radius: 0.5 };
        assert!(frustum.sees(&ball(1.)));
        assert!(!frustum.sees(&ball(-1.)));
        assert!(!frustum.sees(&ball(60.)));
    }
}
