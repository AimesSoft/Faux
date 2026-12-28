//! 把一帧命令画成三维场景：阴影、倒影和主画面共用同一份网格，各用各的画面参数。
use super::pipes::{Layouts, Pipe, Pipes};
use super::world::{Eye, Frustum, Seen};
use super::*;
use std::sync::Arc;

pub(super) fn layouts(
    device: &wgpu::Device,
    image: wgpu::BindGroupLayout,
    shadow: wgpu::BindGroupLayout,
) -> Layouts {
    use wgpu::{BindingType, BufferBindingType, ShaderStages, TextureSampleType};
    let layout = |entries: &[(ShaderStages, BindingType)]| {
        let entries: Vec<_> = (0..)
            .zip(entries)
            .map(|(binding, &(visibility, ty))| wgpu::BindGroupLayoutEntry { binding, visibility, ty, count: None })
            .collect();
        device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: None, entries: &entries })
    };
    let buffer = |ty| BindingType::Buffer { ty, has_dynamic_offset: false, min_binding_size: None };
    let texture = BindingType::Texture {
        sample_type: TextureSampleType::Float { filterable: true },
        view_dimension: wgpu::TextureViewDimension::D2,
        multisampled: false,
    };
    let frame = layout(&[
        (ShaderStages::VERTEX_FRAGMENT, buffer(BufferBindingType::Uniform)),
        (ShaderStages::VERTEX, buffer(BufferBindingType::Storage { read_only: true })),
    ]);
    let grade = layout(&[
        (ShaderStages::FRAGMENT, texture),
        (ShaderStages::FRAGMENT, BindingType::Sampler(wgpu::SamplerBindingType::Filtering)),
        (ShaderStages::FRAGMENT, texture),
    ]);
    Layouts { frame, image, shadow, grade }
}

/// 主画面、两级日光和倒影各一份画面参数，骨骼共用。
pub(super) struct Frames {
    buffers: [wgpu::Buffer; 4],
    groups: Vec<wgpu::BindGroup>,
}
const MAIN: usize = 0;
const SUN: usize = 1;
const MIRROR: usize = 2;
const NEAR: usize = 3;

impl Frames {
    pub fn new(device: &wgpu::Device) -> Self {
        let buffers = std::array::from_fn(|_| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("frame"),
                size: std::mem::size_of::<Uniforms3D>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        });
        Self { buffers, groups: vec![] }
    }
    fn bind(&mut self, device: &wgpu::Device, layout: &wgpu::BindGroupLayout, bones: &wgpu::Buffer) {
        self.groups = self
            .buffers
            .iter()
            .map(|b| effects::bind(device, layout, &[b.as_entire_binding(), bones.as_entire_binding()]))
            .collect();
    }
}

/// 程序当前的画风。换过一次就一直有效，直到清空或重开会话。
#[derive(Default)]
pub(super) struct Look {
    source: String,
    pipes: Option<Arc<Pipes>>,
    params: [[f32; 4]; 16],
}

impl Look {
    pub fn sync(&mut self, device: &wgpu::Device, layouts: &Layouts, frame: &FrameCommands) {
        for (slot, value) in &frame.look_params {
            self.params[*slot] = *value;
        }
        let Some(look) = &frame.look else { return };
        if look.wgsl == self.source {
            return;
        }
        self.source.clone_from(&look.wgsl);
        self.pipes = None;
        if look.wgsl.trim().is_empty() {
            return;
        }
        match Pipes::look(device, layouts, &look.wgsl) {
            Ok(pipes) => self.pipes = Some(pipes),
            Err(error) => {
                eprintln!("faux-wgpu: 画风 `{}` 编译失败，已退回内置画风:\n{error}", look.name)
            }
        }
    }
}

/// 半分辨率的倒影。
pub(super) struct Mirror {
    size: [u32; 2],
    color: wgpu::TextureView,
    depth: wgpu::TextureView,
    group: wgpu::BindGroup,
}

/// 同一组世界里的动态盒体。
struct Boxes {
    layer: u8,
    opaque: Vec<(i32, wgpu::Buffer, u32)>,
    clear: Vec<TranslucentFace>,
}

/// 一遍画面：看得见的分块（从近到远）、排好序的半透明盒面和曲面。
struct Shot {
    bit: u8,
    view_proj: [[f32; 4]; 4],
    chunks: Vec<i32>,
    clear_boxes: Vec<(i32, wgpu::Buffer, u32)>,
    lines: Option<(wgpu::Buffer, u32)>,
    seen: Seen,
}

pub(super) struct Scene {
    boxes: Vec<Boxes>,
    main: Shot,
    mirror: Option<Shot>,
    /// 近处那一级阴影，两个世界共用。
    near: Option<Shot>,
    /// 大范围阴影：先倒影世界，再真实世界；两边一样时只有一份。
    suns: Vec<(Shot, bool)>,
    settings: [f32; 4],
    sky: bool,
}

/// 关于水平面 y = h 的镜像。
fn mirror_matrix(h: f32) -> [[f32; 4]; 4] {
    [[1., 0., 0., 0.], [0., -1., 0., 0.], [0., 0., 1., 0.], [0., 2. * h, 0., 1.]]
}

/// 把近裁剪面换成镜面，水面另一侧由硬件裁掉。`plane` 是观察空间里的平面，要留下的一侧为正。
fn clip_at(mut proj: [[f32; 4]; 4], plane: [f32; 4]) -> [[f32; 4]; 4] {
    let far = [
        plane[0].signum() / proj[0][0],
        plane[1].signum() / proj[1][1],
        -1.,
        (1. + proj[2][2]) / proj[3][2],
    ];
    let k = 1. / (0..4).map(|i| plane[i] * far[i]).sum::<f32>();
    for i in 0..4 {
        proj[i][2] = plane[i] * k;
    }
    proj
}

fn roll_view(view: [[f32; 4]; 4], roll: f32) -> [[f32; 4]; 4] {
    if roll == 0. {
        return view;
    }
    let (s, c) = roll.sin_cos();
    mat4_mul([[c, -s, 0., 0.], [s, c, 0., 0.], [0., 0., 1., 0.], [0., 0., 0., 1.]], view)
}

/// 这一帧相机的观察与投影矩阵。
pub(super) fn camera(frame: &FrameCommands, aspect: f32) -> ([[f32; 4]; 4], [[f32; 4]; 4]) {
    let view = mat4_look_fps(frame.camera.eye, frame.camera.yaw, frame.camera.pitch);
    let proj = match frame.camera.projection {
        Projection::Perspective { fov_deg } => mat4_perspective(fov_deg.to_radians(), aspect, 0.1, 512.0),
        Projection::Orthographic { height } => mat4_orthographic(height, aspect, 0.1, 512.0),
    };
    (roll_view(view, frame.roll), proj)
}

impl GpuRenderer {
    fn vertices<T: Pod>(&self, label: &str, data: &[T]) -> wgpu::Buffer {
        self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some(label),
            contents: bytemuck::cast_slice(data),
            usage: wgpu::BufferUsages::VERTEX,
        })
    }

    fn pipes(&self) -> &Pipes {
        self.look.pipes.as_deref().unwrap_or(&self.builtin)
    }

    pub(super) fn prepare_scene(&mut self, frame: &FrameCommands) -> Scene {
        let (view, proj) = camera(frame, self.width as f32 / self.height as f32);
        let look = self.look.pipes.is_some();
        // 程序画风总有天空；没调 atmosphere 时用它的默认值。
        let fallback = if look { [0., 180., 1., 1., 0.3] } else { [0., 1., -1., 1., 0.] };
        let [seconds, fog, quality, exposure, bloom] = frame.atmosphere.unwrap_or(fallback);
        self.fx.prepare(&self.device, &self.layouts, (self.width, self.height, quality as i32, look));
        let size = [self.fx.targets.width, self.fx.targets.height];
        let mut lamps = [[[0.; 4]; 2]; 4];
        for (out, lamp) in lamps.iter_mut().zip(&frame.lamps) {
            *out = *lamp;
        }
        let axis = |view: &[[f32; 4]; 4], i: usize, k: f32, w: f32| [view[0][i] * k, view[1][i] * k, view[2][i] * k, w];
        let forward = axis(&view, 2, -1., 0.);
        let light = &frame.light;
        self.world.begin(&self.device, frame);
        let cast = quality >= 1. && light.dir[1] > 0. && self.pipes().shadow;
        let near = (cast && look).then(|| {
            let forward = [forward[0], forward[1], forward[2]];
            let (center, r) = self.world.focus(&mat4_mul(proj, view), frame.camera.eye, forward);
            (effects::sun_matrix(center, r, light.dir, quality as i32), effects::texel(r, quality as i32))
        });
        let uniforms = |view: [[f32; 4]; 4], clip: [[f32; 4]; 4], eye: [f32; 3], size: [u32; 2]| Uniforms3D {
            eye: [eye[0], eye[1], eye[2], seconds],
            settings: [fog, quality, exposure, bloom],
            lamps,
            forward: axis(&view, 2, -1., 0.),
            right: axis(&view, 0, 1. / proj[0][0], 2. / size[0] as f32),
            up: axis(&view, 1, 1. / proj[1][1], 2. / size[1] as f32),
            sun_vp: effects::wide_sun(
                frame.camera.eye,
                [forward[0], forward[1], forward[2]],
                light.dir,
                quality as i32,
            ),
            view_proj: mat4_mul(clip, view),
            light_dir: [light.dir[0], light.dir[1], light.dir[2], light.intensity],
            ambient: [light.ambient, frame.clear_color[0], frame.clear_color[1], frame.clear_color[2]],
            params: self.look.params,
            world: [0., frame.mirror.unwrap_or(0.), 1. / self.logical_width, 1. / self.logical_height],
            near_vp: near.map_or([[0.; 4]; 4], |n| n.0),
            near_step: [near.map_or(0., |n| n.1), 0., 0., 0.],
        };
        let eye = frame.camera.eye;
        let main = uniforms(view, proj, eye, size);
        let write = |i: usize, u: &Uniforms3D| self.queue.write_buffer(&self.frames.buffers[i], 0, bytemuck::bytes_of(u));
        write(MAIN, &main);
        if cast {
            write(SUN, &Uniforms3D { view_proj: main.sun_vp, ..main });
        }
        if let Some((near, _)) = near {
            write(NEAR, &Uniforms3D { view_proj: near, ..main });
        }
        // 没有画风取用倒影就不画那一遍。
        let split = cast && self.world.split(frame);
        let height = frame.mirror.filter(|_| look && self.pipes().mirror);
        let reflected = height.map(|h| {
            let size = size.map(|v| (v / 2).max(1));
            let flipped = mat4_mul(view, mirror_matrix(h));
            // 留下相机所在的一侧；贴着镜面时退开一点，免得裁剪面穿过眼睛。
            let side = if eye[1] >= h { 1. } else { -1. };
            let level = h - side * (0.02 - (eye[1] - h).abs()).max(0.);
            let n = [flipped[1][0] * side, flipped[1][1] * side, flipped[1][2] * side];
            let d = -side * level - (0..3).map(|i| n[i] * flipped[3][i]).sum::<f32>();
            let eye = [eye[0], 2. * h - eye[1], eye[2]];
            let mut u = uniforms(flipped, clip_at(proj, [n[0], n[1], n[2], d]), eye, size);
            u.world[0] = 1.;
            if split {
                // 近处那一级只有真实世界的投影物，倒影改用自己的大范围阴影图。
                u.near_step[0] = 0.;
            }
            write(MIRROR, &u);
            (u, eye, size)
        });

        if let Some((_, _, size)) = &reflected
            && self.mirror.as_ref().is_none_or(|m| m.size != *size)
        {
            let color = effects::texture(&self.device, size[0], size[1], effects::HDR);
            let depth = effects::scratch(&self.device, size[0], size[1], effects::DEPTH, 1);
            use wgpu::BindingResource::{Sampler, TextureView};
            let image = [TextureView(&color), Sampler(&self.sampler_linear)];
            let group = effects::bind(&self.device, &self.layouts.image, &image);
            self.mirror = Some(Mirror { size: *size, color, depth, group });
        }

        let layers: Vec<u8> = (1..=3).filter(|l| frame.boxes.iter().any(|b| b.layer == *l)).collect();
        let boxes: Vec<Boxes> = layers
            .iter()
            .map(|&layer| {
                let chosen;
                let list = if layers.len() == 1 && frame.boxes.iter().all(|b| b.layer == layer) {
                    &frame.boxes
                } else {
                    chosen = frame.boxes.iter().filter(|b| b.layer == layer).copied().collect::<Vec<_>>();
                    &chosen
                };
                let baked = bake_boxes(list);
                let upload = |(slot, verts): (i32, Vec<Vertex3D>)| {
                    (slot, self.vertices("faux_batch_3d_opaque", &verts), verts.len() as u32)
                };
                Boxes {
                    layer,
                    opaque: baked.opaque_batches.into_iter().map(upload).collect(),
                    clear: baked.translucent_faces,
                }
            })
            .collect();
        let mut shoot = |u: &Uniforms3D, eye, bit| self.shoot(frame, &boxes, u.view_proj, eye, bit, false, None);
        let main_shot = shoot(&main, eye, 1);
        let mirror_shot = reflected.as_ref().map(|(u, eye, _)| shoot(u, *eye, 2));
        self.visible_chunks = main_shot.chunks.len();
        let mut suns = vec![];
        if cast {
            // 两个世界的投影物不同时，倒影先用自己的一张，随后重画成真实世界的。
            if split && mirror_shot.is_some() {
                suns.push((self.shoot(frame, &boxes, main.sun_vp, eye, 2, true, None), true));
            }
            suns.push((self.shoot(frame, &boxes, main.sun_vp, eye, 1, true, near.map(|n| n.0)), false));
        }
        let near = near.map(|(near, _)| self.shoot(frame, &boxes, near, eye, 1, true, None));
        if self.world.flush(&self.device, &self.queue) || self.frames.groups.is_empty() {
            self.frames.bind(&self.device, &self.layouts.frame, self.world.bone_buffer());
        }
        Scene {
            boxes,
            main: main_shot,
            mirror: mirror_shot,
            near,
            suns,
            settings: main.settings,
            sky: look || frame.atmosphere.is_some(),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn shoot(
        &mut self,
        frame: &FrameCommands,
        boxes: &[Boxes],
        view_proj: [[f32; 4]; 4],
        eye: [f32; 3],
        bit: u8,
        shadow: bool,
        near: Option<[[f32; 4]; 4]>,
    ) -> Shot {
        let seen = self.world.see(frame, &Eye { frustum: Frustum::new(&view_proj), pos: eye, bit, shadow, near });
        let mut chunks: Vec<(f32, i32)> = meshes(frame, bit)
            .filter_map(|id| self.chunks.get(&id).map(|m| (id, &m.bounds)))
            .filter(|(_, bounds)| bounds.visible(&view_proj))
            .map(|(id, bounds)| (bounds.distance(eye), id))
            .collect();
        chunks.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
        let mut shot = Shot {
            bit,
            view_proj,
            chunks: chunks.into_iter().map(|(_, id)| id).collect(),
            clear_boxes: vec![],
            lines: None,
            seen,
        };
        if shadow {
            return shot;
        }

        // 半透明阶段：合并常驻静态网格的半透明面与动态半透明面，按距相机由远到近排序后合批上传。
        let cached = meshes(frame, bit)
            .filter_map(|id| self.cached_meshes.get(&id))
            .filter(|m| !m.translucent_faces.is_empty() && m.bounds.visible(&view_proj))
            .flat_map(|m| &m.translucent_faces);
        let dynamic = boxes.iter().filter(|b| b.layer & bit != 0).flat_map(|b| &b.clear);
        let mut faces: Vec<(f32, &TranslucentFace)> =
            cached.chain(dynamic).map(|face| (face.dist_sq_to(eye), face)).collect();
        if !faces.is_empty() {
            faces.sort_by(|a, b| b.0.total_cmp(&a.0));
            shot.clear_boxes = build_translucent_batches(&faces)
                .into_iter()
                .map(|(slot, verts)| (slot, self.vertices("faux_batch_3d_translucent", &verts), verts.len() as u32))
                .collect();
        }

        // 3D 线框盒批次（紧接在不透明与半透明盒体之后绘制，支持深度测试但不写深度）
        let mut lines = vec![];
        for wf in frame.wireframes.iter().filter(|w| w.layer & bit != 0) {
            emit_wireframe_box_lines(wf, &mut lines);
        }
        if !lines.is_empty() {
            shot.lines = Some((self.vertices("faux_batch_3d_lines", &lines), lines.len() as u32));
        }
        shot
    }

    /// 依次画阴影、倒影和主画面，再调色写进界面底图。
    pub(super) fn draw_scene(&self, encoder: &mut wgpu::CommandEncoder, frame: &FrameCommands, scene: &Scene) {
        if let Some(clock) = &self.clock {
            clock.begin();
        }
        let targets = &self.fx.targets;
        let mirror = scene.mirror.as_ref().zip(self.mirror.as_ref());
        let split = scene.suns.first().is_some_and(|(_, mirrored)| *mirrored);
        if let Some(near) = &scene.near {
            self.draw_shadow(encoder, frame, scene, near, NEAR);
        }
        if let Some((sun, _)) = scene.suns.first() {
            self.draw_shadow(encoder, frame, scene, sun, SUN);
        }
        if let Some((shot, to)) = mirror {
            let clear = wgpu::Color::TRANSPARENT;
            self.draw_view(encoder, frame, scene, shot, [&to.color, &to.depth], None, MIRROR, clear);
        }
        if split && let Some((sun, _)) = scene.suns.get(1) {
            self.draw_shadow(encoder, frame, scene, sun, SUN);
        }
        let [r, g, b, _] = frame.clear_color.map(f64::from);
        let clear = wgpu::Color { r, g, b, a: 1. };
        let (views, resolve) = match &targets.samples {
            Some([color, depth]) => ([color, depth], Some(&targets.hdr)),
            None => ([&targets.hdr, &targets.depth], None),
        };
        self.draw_view(encoder, frame, scene, &scene.main, views, resolve, MAIN, clear);
        let look = self.look.pipes.as_ref().and_then(|p| p.grade.as_ref());
        let reflection = mirror.map_or(&self.no_mirror, |(_, to)| &to.group);
        self.fx.finish(
            encoder,
            &self.queue,
            &self.scene_view,
            scene.settings,
            self.clock.as_ref(),
            look.map(|pipe| (pipe, [&self.frames.groups[MAIN], reflection])),
        );
    }

    fn draw_shadow(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        frame: &FrameCommands,
        scene: &Scene,
        sun: &Shot,
        which: usize,
    ) {
        let targets = &self.fx.targets;
        let view = if which == NEAR { &targets.near } else { &targets.shadow };
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("sun"),
            color_attachments: &[],
            depth_stencil_attachment: Some(depth_target(view, true)),
            timestamp_writes: self.stamp(if which == NEAR { "near shadow" } else { "shadow" }),
            occlusion_query_set: None,
        });
        let pipes = self.pipes();
        pass.set_bind_group(0, &self.frames.groups[which], &[]);
        if !sun.chunks.is_empty() {
            pass.set_pipeline(pipes.get(Pipe::ShadowChunk, false));
            for id in &sun.chunks {
                self.chunks[id].draw(&mut pass, false);
            }
        }
        let mut boxes = self.solid_boxes(frame, scene, sun).peekable();
        if boxes.peek().is_some() {
            pass.set_pipeline(pipes.get(Pipe::ShadowBox, false));
            for (_, buf, count) in boxes {
                pass.set_vertex_buffer(0, buf.slice(..));
                pass.draw(0..*count, 0..1);
            }
        }
        self.world.draw_shadow(&mut pass, pipes, &sun.seen);
    }

    fn solid_boxes<'a>(
        &'a self,
        frame: &'a FrameCommands,
        scene: &'a Scene,
        shot: &'a Shot,
    ) -> impl Iterator<Item = &'a (i32, wgpu::Buffer, u32)> {
        meshes(frame, shot.bit)
            .filter_map(|id| self.cached_meshes.get(&id))
            .filter(|m| m.bounds.visible(&shot.view_proj))
            .flat_map(|m| &m.opaque_batches)
            .chain(scene.boxes.iter().filter(|b| b.layer & shot.bit != 0).flat_map(|b| &b.opaque))
    }

    /// 先不透明、再天空和透明面。
    #[allow(clippy::too_many_arguments)]
    fn draw_view(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        frame: &FrameCommands,
        scene: &Scene,
        shot: &Shot,
        [color, depth]: [&wgpu::TextureView; 2],
        resolve_target: Option<&wgpu::TextureView>,
        which: usize,
        clear: wgpu::Color,
    ) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("faux_pass_3d"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: color,
                resolve_target,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(clear),
                    store: if resolve_target.is_some() { wgpu::StoreOp::Discard } else { wgpu::StoreOp::Store },
                },
            })],
            // 只有内置调色还要读深度。
            depth_stencil_attachment: Some(depth_target(depth, self.look.pipes.is_none())),
            timestamp_writes: self.stamp(if which == MIRROR { "mirror" } else { "main" }),
            occlusion_query_set: None,
        });
        let pipes = self.pipes();
        let mirrored = which == MIRROR;
        let white = &self.textures[&-1];
        pass.set_bind_group(0, &self.frames.groups[which], &[]);
        pass.set_bind_group(2, &self.fx.targets.sample, &[]);
        if pipes.is_look() {
            let group = match &self.mirror {
                Some(mirror) if which == MAIN && scene.mirror.is_some() => &mirror.group,
                _ => &self.no_mirror,
            };
            pass.set_bind_group(3, group, &[]);
        }
        if !shot.chunks.is_empty() {
            pass.set_pipeline(pipes.get(Pipe::Chunk, mirrored));
            pass.set_bind_group(1, white, &[]);
            for id in &shot.chunks {
                self.chunks[id].draw(&mut pass, false);
            }
        }
        let draw_boxes = |pass: &mut wgpu::RenderPass, pipe, boxes: &mut dyn Iterator<Item = &(i32, wgpu::Buffer, u32)>| {
            let mut last = None;
            for (slot, buf, count) in boxes {
                if last.is_none() {
                    pass.set_pipeline(pipes.get(pipe, mirrored));
                }
                if last != Some(*slot) {
                    pass.set_bind_group(1, self.textures.get(slot).unwrap_or(white), &[]);
                    last = Some(*slot);
                }
                pass.set_vertex_buffer(0, buf.slice(..));
                pass.draw(0..*count, 0..1);
            }
        };
        draw_boxes(&mut pass, Pipe::Box, &mut self.solid_boxes(frame, scene, shot));
        self.world.draw_solid(&mut pass, pipes, &self.textures, &shot.seen, mirrored);
        if scene.sky {
            pass.set_pipeline(pipes.get(Pipe::Sky, mirrored));
            pass.set_bind_group(1, white, &[]);
            pass.draw(0..3, 0..1);
            // 内置天空的管线布局只有组 0，之后要重新绑上其余的组。
            pass.set_bind_group(2, &self.fx.targets.sample, &[]);
        }
        self.world.draw_lines(&mut pass, pipes, &self.textures, &shot.seen, mirrored);
        if !shot.chunks.is_empty() {
            pass.set_pipeline(pipes.get(Pipe::ChunkClear, mirrored));
            pass.set_bind_group(1, white, &[]);
            for id in shot.chunks.iter().rev() {
                self.chunks[id].draw(&mut pass, true);
            }
        }
        self.world.draw_clear(&mut pass, pipes, &self.textures, &shot.seen, mirrored);
        draw_boxes(&mut pass, Pipe::BoxClear, &mut shot.clear_boxes.iter());
        if let Some((buf, count)) = &shot.lines {
            pass.set_pipeline(pipes.get(Pipe::Wire, mirrored));
            pass.set_vertex_buffer(0, buf.slice(..));
            pass.draw(0..*count, 0..1);
        }
    }
}

fn meshes(frame: &FrameCommands, bit: u8) -> impl Iterator<Item = i32> {
    let layer = |i: usize| frame.mesh_states.get(i).map_or(3, |s| s.0);
    frame.draw_meshes.iter().enumerate().filter(move |(i, _)| layer(*i) & bit != 0).map(|(_, id)| *id)
}

fn depth_target(view: &wgpu::TextureView, keep: bool) -> wgpu::RenderPassDepthStencilAttachment<'_> {
    wgpu::RenderPassDepthStencilAttachment {
        view,
        depth_ops: Some(wgpu::Operations {
            load: wgpu::LoadOp::Clear(1.),
            store: if keep { wgpu::StoreOp::Store } else { wgpu::StoreOp::Discard },
        }),
        stencil_ops: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apply(m: [[f32; 4]; 4], p: [f32; 3]) -> [f32; 4] {
        [0, 1, 2, 3].map(|r| (0..3).map(|c| m[c][r] * p[c]).sum::<f32>() + m[3][r])
    }

    #[test]
    fn mirror_clips_at_the_water_and_lines_up_with_the_screen() {
        let (eye, h) = ([2., 6., 9.], 1.5);
        let view = mat4_look_fps(eye, 0.3, -0.35);
        let proj = mat4_perspective(1.1, 1.6, 0.1, 512.);
        let flipped = mat4_mul(view, mirror_matrix(h));
        let n = [flipped[1][0], flipped[1][1], flipped[1][2]];
        let d = -h - (0..3).map(|i| n[i] * flipped[3][i]).sum::<f32>();
        let clip = mat4_mul(clip_at(proj, [n[0], n[1], n[2], d]), flipped);
        // 水面上的点在两遍画面里落在同一处，深度正好是近面。
        let on = [0.5, h, -4.];
        let (a, b) = (apply(clip, on), apply(mat4_mul(proj, view), on));
        for i in 0..2 {
            assert!((a[i] / a[3] - b[i] / b[3]).abs() < 1e-4);
        }
        assert!(a[2].abs() < 1e-4);
        assert!(apply(clip, [0.5, h - 0.1, -4.])[2] < 0.);
        let above = apply(clip, [0.5, h + 2., -30.]);
        assert!(above[2] > 0. && above[2] < above[3], "{above:?}");
    }

    #[test]
    fn roll_turns_the_camera_like_a_surface() {
        let frame = FrameCommands { roll: 0.6, ..Default::default() };
        let (view, _) = camera(&frame, 1.);
        let up = [view[0][1], view[1][1], view[2][1]];
        let q = crate::commands::turn(frame.camera.yaw, frame.camera.pitch, 0.6);
        let [x, y, z, w] = q;
        let want = [2. * (x * y - w * z), 1. - 2. * (x * x + z * z), 2. * (y * z + w * x)];
        for i in 0..3 {
            assert!((up[i] - want[i]).abs() < 1e-5, "{up:?} {want:?}");
        }
    }
}
