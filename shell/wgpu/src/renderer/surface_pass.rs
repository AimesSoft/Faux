//! 体素项目主动提交环境材质时使用。共享主渲染器的网格、贴图、界面与后处理。
//! 阴影、倒影与材质缓冲只在第一次提交后建立。
use super::environment::Environment;
use super::*;
const SHADER_3D: &str = r#"
struct Uniforms {
    view_proj: mat4x4<f32>,
    light_dir: vec4<f32>,   // xyz = dir, w = intensity
    ambient: vec4<f32>,     // x = ambient, yzw = sky tint
    clip_plane: vec4<f32>,  // signed distance before mirroring
};

@group(0) @binding(0) var<uniform> u: Uniforms;
@group(1) @binding(0) var base_tex: texture_2d<f32>;
@group(1) @binding(1) var base_sampler: sampler;

struct VertexIn {
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) color: vec4<f32>,
    @location(4) face_id: u32,
};

struct VertexOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) normal: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
    @location(3) @interpolate(flat) face_id: u32,
    @location(4) plane_distance: f32,
};

@vertex
fn vs_main(v: VertexIn) -> VertexOut {
    var out: VertexOut;
    out.clip_pos = u.view_proj * vec4<f32>(v.pos, 1.0);
    out.normal = v.normal;
    out.uv = v.uv;
    out.color = v.color;
    out.face_id = v.face_id;
    out.plane_distance = dot(u.clip_plane,vec4f(v.pos,1.));
    return out;
}

fn surface(in:VertexOut) -> vec4<f32> {
    let texel = textureSample(base_tex, base_sampler, in.uv);
    if texel.a < 0.1 || in.plane_distance < 0.0 { discard; }
    let n = normalize(in.normal);
    let l = normalize(u.light_dir.xyz);
    let axis_shade = select(
        select(0.82, 0.68, abs(n.x) > 0.5),
        select(0.54, 1.00, n.y > 0.0),
        abs(n.y) > 0.5,
    );
    let half_lambert = dot(n, l) * 0.5 + 0.5;
    let dir_factor = mix(0.78, 1.08, half_lambert);
    let light_gain = clamp(u.ambient.x * 0.50 + u.light_dir.w * 0.68, 0.35, 1.12);
    let shade = clamp(axis_shade * dir_factor * light_gain, 0.28, 1.04);
    let rgb = texel.rgb * in.color.rgb * shade;
    return vec4<f32>(rgb, texel.a * in.color.a);
}

@fragment fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    return surface(in);
}
// Optional G-buffer. 13 bits for a texture slot, 3 for the face, 8 each for U and V.
// 8191 names the untextured fallback. No interpolation of the material field.
struct Painted { @location(0) color: vec4f, @location(1) material:u32 }
@fragment fn fs_painted(in:VertexOut) -> Painted {
    let uv=vec2u(round(clamp(in.uv,vec2f(0.),vec2f(1.))*255.));
    return Painted(surface(in),in.face_id|(uv.x<<16u)|(uv.y<<24u));
}
// 镂空像素和半透明贴花不会投下整片方形阴影。
@fragment
fn fs_shadow(in: VertexOut) {
    if textureSample(base_tex,base_sampler,in.uv).a * in.color.a < .54 {discard;}
}
"#;

const SHADER_LINE_3D: &str = r#"
struct Uniforms {
    view_proj: mat4x4<f32>,
    light_dir: vec4<f32>,
    ambient: vec4<f32>,
};

@group(0) @binding(0) var<uniform> u: Uniforms;

struct VertexIn {
    @location(0) pos: vec3<f32>,
    @location(1) color: vec4<f32>,
};

struct VertexOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) color: vec4<f32>,
};

@vertex
fn vs_main(v: VertexIn) -> VertexOut {
    var out: VertexOut;
    out.clip_pos = u.view_proj * vec4<f32>(v.pos, 1.0);
    out.color = v.color;
    return out;
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    return in.color;
}
"#;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(super) struct SurfaceUniforms {
    pub view_proj: [[f32; 4]; 4],
    light_dir: [f32; 4],
    ambient: [f32; 4],
    pub clip_plane: [f32; 4],
}

pub(super) struct SurfacePass {
    size: [u32; 2],
    depth_view: wgpu::TextureView,
    environment: Option<Environment>,
    failed_environment: Option<String>,
    mirror_buf: wgpu::Buffer,
    mirror_bg: wgpu::BindGroup,
    mirror_pipeline: wgpu::RenderPipeline,
    shadow_buf: wgpu::Buffer,
    shadow_bg: wgpu::BindGroup,
    shadow_pipeline: wgpu::RenderPipeline,
    uniform_buf: wgpu::Buffer,
    uniform_bg: wgpu::BindGroup,
    pipeline_3d: wgpu::RenderPipeline,
    pipeline_painted: wgpu::RenderPipeline,
    pipeline_3d_translucent: wgpu::RenderPipeline,
    pipeline_3d_lines: wgpu::RenderPipeline,
    dynamic_solid: BatchStream,
    dynamic_alpha: BatchStream,
}

impl SurfacePass {
    pub(super) fn new(gpu: &GpuRenderer) -> Self {
        let device = &gpu.device;
        let (width, height) = (gpu.width, gpu.height);
        let scene_format = gpu.scene_tex.format();
        let uniform_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("faux_3d_uniforms"),
            contents: bytemuck::bytes_of(&SurfaceUniforms {
                view_proj: mat4_identity(),
                light_dir: [0.4, 0.85, 0.35, 1.0],
                ambient: [0.45, 0.5, 0.7, 1.0],
                clip_plane: [0., 0., 0., 1.],
            }),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });

        let uniform_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("faux_uniform_bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });

        let uniform_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("faux_uniform_bg"),
            layout: &uniform_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_buf.as_entire_binding(),
            }],
        });

        let mirror_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("faux_mirror_uniforms"),
            size: std::mem::size_of::<SurfaceUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let shadow_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("faux_shadow_uniforms"),
            size: std::mem::size_of::<SurfaceUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let shadow_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("faux_shadow_bg"),
            layout: &uniform_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: shadow_buf.as_entire_binding(),
            }],
        });
        let mirror_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("faux_mirror_bg"),
            layout: &uniform_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: mirror_buf.as_entire_binding(),
            }],
        });
        let mod_3d = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("faux_shader_3d"),
            source: wgpu::ShaderSource::Wgsl(SHADER_3D.into()),
        });
        let layout_3d = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("faux_layout_3d"),
            bind_group_layouts: &[&uniform_bgl, &gpu.layouts.image],
            push_constant_ranges: &[],
        });
        let make_pipeline_3d = |label: &str,
                                depth_write_enabled: bool,
                                cull_mode: Option<wgpu::Face>,
                                depth_only: bool,
                                painted: bool| {
            let target = [
                Some(wgpu::ColorTargetState {
                    format: scene_format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                }),
                Some(wgpu::ColorTargetState {
                    format: wgpu::TextureFormat::R32Uint,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                }),
            ];
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&layout_3d),
                vertex: wgpu::VertexState {
                    module: &mod_3d,
                    entry_point: Some("vs_main"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[wgpu::VertexBufferLayout {
                        array_stride: std::mem::size_of::<Vertex3D>() as wgpu::BufferAddress,
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: &wgpu::vertex_attr_array![
                            0 => Float32x3,
                            1 => Float32x3,
                            2 => Float32x2,
                            3 => Float32x4,
                            4 => Uint32
                        ],
                    }],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &mod_3d,
                    entry_point: Some(if depth_only {
                        "fs_shadow"
                    } else if painted {
                        "fs_painted"
                    } else {
                        "fs_main"
                    }),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: if depth_only {
                        &[]
                    } else if painted {
                        &target
                    } else {
                        &target[..1]
                    },
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    cull_mode,
                    front_face: wgpu::FrontFace::Ccw,
                    ..Default::default()
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: wgpu::TextureFormat::Depth32Float,
                    depth_write_enabled,
                    depth_compare: wgpu::CompareFunction::Less,
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState::default(),
                }),
                multisample: wgpu::MultisampleState::default(),
                multiview: None,
                cache: None,
            })
        };
        let shadow_pipeline = make_pipeline_3d("faux_shadow", true, None, true, false);
        let mirror_pipeline =
            make_pipeline_3d("faux_mirror", true, Some(wgpu::Face::Front), false, false);
        let pipeline_3d = make_pipeline_3d(
            "faux_pipeline_3d",
            true,
            Some(wgpu::Face::Back),
            false,
            false,
        );
        let pipeline_painted =
            make_pipeline_3d("faux_painted", true, Some(wgpu::Face::Back), false, true);
        let pipeline_3d_translucent =
            make_pipeline_3d("faux_pipeline_3d_translucent", false, None, false, false);

        let mod_line_3d = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("faux_shader_line_3d"),
            source: wgpu::ShaderSource::Wgsl(SHADER_LINE_3D.into()),
        });
        let layout_line_3d = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("faux_layout_line_3d"),
            bind_group_layouts: &[&uniform_bgl],
            push_constant_ranges: &[],
        });
        let pipeline_3d_lines = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("faux_pipeline_3d_lines"),
            layout: Some(&layout_line_3d),
            vertex: wgpu::VertexState {
                module: &mod_line_3d,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<VertexLine3D>() as wgpu::BufferAddress,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &wgpu::vertex_attr_array![
                        0 => Float32x3,
                        1 => Float32x4
                    ],
                }],
            },
            fragment: Some(wgpu::FragmentState {
                module: &mod_line_3d,
                entry_point: Some("fs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: scene_format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::LineList,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth32Float,
                depth_write_enabled: false,
                depth_compare: wgpu::CompareFunction::LessEqual,
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        let depth_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("faux_depth"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Depth32Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let depth_view = depth_tex.create_view(&wgpu::TextureViewDescriptor::default());

        Self {
            size: [width, height],
            environment: None,
            failed_environment: None,
            depth_view,
            mirror_buf,
            mirror_bg,
            mirror_pipeline,
            shadow_buf,
            shadow_bg,
            shadow_pipeline,
            uniform_buf,
            uniform_bg,
            pipeline_3d,
            pipeline_painted,
            pipeline_3d_translucent,
            pipeline_3d_lines,
            dynamic_solid: BatchStream::default(),
            dynamic_alpha: BatchStream::default(),
        }
    }
    pub(super) fn fits(&self, gpu: &GpuRenderer) -> bool {
        self.size == [gpu.width, gpu.height]
    }
    pub(super) fn draw(
        &mut self,
        gpu: &GpuRenderer,
        encoder: &mut wgpu::CommandEncoder,
        frame: &FrameCommands,
        asset_root: &Path,
    ) {
        let aspect = gpu.width as f32 / gpu.height as f32;
        let view = mat4_look_fps(frame.camera.eye, frame.camera.yaw, frame.camera.pitch);
        let proj = match frame.camera.projection {
            Projection::Perspective { fov_deg } => {
                mat4_perspective(fov_deg.to_radians(), aspect, 0.1, 200.0)
            }
            Projection::Orthographic { height } => mat4_orthographic(height, aspect, 0.1, 200.0),
        };
        let uniforms = SurfaceUniforms {
            view_proj: mat4_mul(proj, view),
            light_dir: [
                frame.light.dir[0],
                frame.light.dir[1],
                frame.light.dir[2],
                frame.light.intensity,
            ],
            ambient: [
                frame.light.ambient,
                frame.clear_color[0],
                frame.clear_color[1],
                frame.clear_color[2],
            ],
            clip_plane: [0., 0., 0., 1.],
        };
        self.prepare_environment(
            gpu,
            frame.environment.as_ref(),
            frame.shadow_view,
            &frame.environment_data,
            asset_root,
            uniforms,
        );
        gpu.queue
            .write_buffer(&self.uniform_buf, 0, bytemuck::bytes_of(&uniforms));

        // 仅在存在动态 3D 盒体时构建临时不透明批次，避免稳态全缓存帧的无用 HashMap 与空缓冲分配。
        let dyn_baked = bake_boxes(&frame.boxes);
        self.dynamic_solid.upload(
            &gpu.device,
            &gpu.queue,
            "faux_opaque",
            dyn_baked.opaque_batches,
        );

        // 半透明阶段：合并常驻静态网格的半透明面与动态半透明面，按距相机由远到近排序后合批上传。
        let sort_key = |face: &TranslucentFace| match frame.camera.projection {
            Projection::Perspective { .. } => face.dist_sq_to(frame.camera.eye),
            Projection::Orthographic { .. } => {
                // 正交相机的视线平行，按视空间 -Z 排序，省略所有面共有的相机平移量。
                let [x, y, z] = face.center;
                -(view[0][2] * x + view[1][2] * y + view[2][2] * z)
            }
        };
        let mut translucent_refs: Vec<(f32, &TranslucentFace)> = Vec::new();
        for mesh_id in &frame.draw_meshes {
            if let Some(mesh) = gpu.cached_meshes.get(mesh_id)
                && !mesh.translucent_faces.is_empty()
            {
                translucent_refs.reserve(mesh.translucent_faces.len());
                for face in &mesh.translucent_faces {
                    translucent_refs.push((sort_key(face), face));
                }
            }
        }
        if !dyn_baked.translucent_faces.is_empty() {
            translucent_refs.reserve(dyn_baked.translucent_faces.len());
            for face in &dyn_baked.translucent_faces {
                translucent_refs.push((sort_key(face), face));
            }
        }
        translucent_refs.sort_by(|a, b| b.0.total_cmp(&a.0));
        self.dynamic_alpha.upload(
            &gpu.device,
            &gpu.queue,
            "faux_translucent",
            build_translucent_batches(&translucent_refs),
        );

        // 3D 线框盒批次（紧接在不透明与半透明盒体之后绘制，支持深度测试但不写深度）
        let gpu_3d_lines = if !frame.wireframes.is_empty() {
            let mut wireframe_verts: Vec<VertexLine3D> =
                Vec::with_capacity(frame.wireframes.len() * 24);
            for wf in &frame.wireframes {
                emit_wireframe_box_lines(wf, &mut wireframe_verts);
            }
            if !wireframe_verts.is_empty() {
                let buf = gpu
                    .device
                    .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("faux_batch_3d_lines"),
                        contents: bytemuck::cast_slice(&wireframe_verts),
                        usage: wgpu::BufferUsages::VERTEX,
                    });
                Some((buf, wireframe_verts.len() as u32))
            } else {
                None
            }
        } else {
            None
        };

        // Pass 1: 3D 场景 + 深度缓冲渲染到离屏 scene_view（先常驻静态不透明、再动态不透明、后半透明、再 3D 线框）
        // 先画光源深度和镜像，最后画主相机，供环境着色器重建世界位置。
        for stage in 0..3 {
            let (out, depth, bg, pipeline) = match (&self.environment, stage) {
                (Some(env), 0) if frame.shadow_view.is_some() => (
                    &env.world,
                    &env.shadow,
                    &self.shadow_bg,
                    &self.shadow_pipeline,
                ),
                (Some(env), 1) => (
                    &env.mirror,
                    &self.depth_view,
                    &self.mirror_bg,
                    &self.mirror_pipeline,
                ),
                (Some(env), 2) => (
                    &env.world,
                    &self.depth_view,
                    &self.uniform_bg,
                    &self.pipeline_painted,
                ),
                (None, 2) => (
                    &gpu.scene_view,
                    &self.depth_view,
                    &self.uniform_bg,
                    &self.pipeline_3d,
                ),
                _ => continue,
            };
            let colors = [
                Some(wgpu::RenderPassColorAttachment {
                    view: out,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(if self.environment.is_some() {
                            wgpu::Color::TRANSPARENT
                        } else {
                            wgpu::Color {
                                r: frame.clear_color[0] as f64,
                                g: frame.clear_color[1] as f64,
                                b: frame.clear_color[2] as f64,
                                a: 1.0,
                            }
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                }),
                self.environment
                    .as_ref()
                    .map(|env| wgpu::RenderPassColorAttachment {
                        view: &env.material,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                            store: wgpu::StoreOp::Store,
                        },
                    }),
            ];
            let tagged = stage == 2 && self.environment.is_some();
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some(["faux_pass_shadow", "faux_pass_mirror", "faux_pass_3d"][stage]),
                color_attachments: if stage == 0 {
                    &[]
                } else if tagged {
                    &colors
                } else {
                    &colors[..1]
                },
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: depth,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: gpu.stamp(["shadow", "mirror", "terrain"][stage]),
                occlusion_query_set: None,
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, bg, &[]);
            let mut last_opaque_slot: Option<i32> = None;
            for mesh_id in &frame.draw_meshes {
                if let Some(mesh) = gpu.cached_meshes.get(mesh_id) {
                    for (slot, buf, count) in &mesh.opaque_batches {
                        if last_opaque_slot != Some(*slot) {
                            let bg = gpu.textures.get(slot).unwrap_or_else(|| &gpu.textures[&-1]);
                            pass.set_bind_group(1, bg, &[]);
                            last_opaque_slot = Some(*slot);
                        }
                        pass.set_vertex_buffer(0, buf.slice(..));
                        pass.draw(0..*count, 0..1);
                    }
                }
            }
            if let Some(buf) = &self.dynamic_solid.vertices {
                pass.set_vertex_buffer(0, buf.slice(..));
                for (slot, range) in &self.dynamic_solid.draws {
                    if last_opaque_slot != Some(*slot) {
                        let bg = gpu.textures.get(slot).unwrap_or_else(|| &gpu.textures[&-1]);
                        pass.set_bind_group(1, bg, &[]);
                        last_opaque_slot = Some(*slot);
                    }
                    pass.draw(range.clone(), 0..1);
                }
            }
            if stage == 0 {
                continue;
            }
            if tagged {
                // Translucent faces are sorted and do not write depth or material IDs.
                drop(pass);
                if self.dynamic_alpha.vertices.is_none() && gpu_3d_lines.is_none() {
                    continue;
                }
                pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("faux_surface_overlays"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: out,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: depth,
                        depth_ops: Some(wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        }),
                        stencil_ops: None,
                    }),
                    timestamp_writes: None,
                    occlusion_query_set: None,
                });
            }
            if let Some(buf) = &self.dynamic_alpha.vertices {
                pass.set_pipeline(&self.pipeline_3d_translucent);
                pass.set_bind_group(0, bg, &[]);
                pass.set_vertex_buffer(0, buf.slice(..));
                for (slot, range) in &self.dynamic_alpha.draws {
                    let bg = gpu.textures.get(slot).unwrap_or_else(|| &gpu.textures[&-1]);
                    pass.set_bind_group(1, bg, &[]);
                    pass.draw(range.clone(), 0..1);
                }
            }
            if stage == 2
                && let Some((buf, count)) = &gpu_3d_lines
            {
                pass.set_pipeline(&self.pipeline_3d_lines);
                pass.set_bind_group(0, bg, &[]);
                pass.set_vertex_buffer(0, buf.slice(..));
                pass.draw(0..*count, 0..1);
            }
        }

        if let Some(env) = &self.environment {
            let atlas = gpu
                .textures
                .get(&frame.environment_texture)
                .unwrap_or_else(|| &gpu.textures[&-1]);
            env.composite(encoder, &gpu.scene_view, atlas);
        }
    }
}
use crate::protocol::{ENVIRONMENT_SLOTS, EnvironmentCmd};
impl SurfacePass {
    pub(super) fn prepare_environment(
        &mut self,
        gpu: &GpuRenderer,
        cmd: Option<&EnvironmentCmd>,
        shadow_view: Option<[f32; 6]>,
        inputs: &[[f32; 4]; ENVIRONMENT_SLOTS],
        root: &Path,
        mut u: SurfaceUniforms,
    ) {
        let Some(cmd) = cmd else {
            self.environment = None;
            return;
        };
        if self.failed_environment.as_ref() == Some(&cmd.path) {
            return;
        }
        if self.environment.as_ref().is_none_or(|env| {
            env.path != cmd.path
                || env.size != [gpu.width, gpu.height]
                || env.with_shadows != shadow_view.is_some()
        }) {
            match Environment::create(
                gpu,
                &self.depth_view,
                root,
                &cmd.path,
                shadow_view.is_some(),
            ) {
                Ok(v) => {
                    self.environment = Some(v);
                    self.failed_environment = None;
                }
                Err(e) => {
                    eprintln!(
                        "faux-wgpu: 环境着色器 {} 加载失败，已停用该合成层。\n{e}",
                        cmd.path
                    );
                    self.environment = None;
                    self.failed_environment = Some(cmd.path.clone());
                    return;
                }
            }
        }
        let inverse = environment::unproject_matrix(u.view_proj);
        let mut matrix = mat4_identity();
        matrix[1][1] = -1.0;
        matrix[3][1] = cmd.plane * 2.0;
        u.view_proj = mat4_mul(u.view_proj, matrix);
        // Interpolate distance to the actual water plane on triangles that
        // cross it. Otherwise the seabed appears as a dark inverted wall.
        u.clip_plane = [0., 1., 0., -cmd.plane];
        gpu.queue
            .write_buffer(&self.mirror_buf, 0, bytemuck::bytes_of(&u));
        let mut data = [0.0_f32; 48 + 4 * ENVIRONMENT_SLOTS];
        data[48..].copy_from_slice(bytemuck::cast_slice(inputs));
        data[..4].copy_from_slice(&[
            gpu.width as f32,
            gpu.height as f32,
            gpu.logical_width,
            gpu.logical_height,
        ]);
        data[4..12].copy_from_slice(&cmd.values);
        data[12..28].copy_from_slice(bytemuck::cast_slice(&inverse));
        data[46] = cmd.plane;
        if let Some(sun) = shadow_view {
            u.clip_plane = [0., 0., 0., 1.];
            u.view_proj = environment::light_camera(sun);
            gpu.queue
                .write_buffer(&self.shadow_buf, 0, bytemuck::bytes_of(&u));
            data[28..44].copy_from_slice(bytemuck::cast_slice(&u.view_proj));
            data[44] = environment::SHADOW_EDGE as f32;
            data[45] = sun[5];
        }
        gpu.queue.write_buffer(
            &self.environment.as_ref().unwrap().uniforms,
            0,
            bytemuck::cast_slice(&data),
        );
    }
}
