//! 跨平台原生 GPU 渲染器（基于 wgpu + naga：macOS/iOS Metal、Windows DX12、Linux/Android Vulkan）。
//! 支持 3D 深度缓冲渲染、2D 正交 HUD，以及由 Faux 模组动态提交的 WGSL 后处理管线。

use crate::{chunk, font8x8};
mod clock;
mod effects;
#[cfg(target_vendor = "apple")]
mod glyphs;
use crate::protocol::{
    BoxCmd, Draw2DCmd, FrameCommands, MeshUploadCmd, Rect2DCmd, Text2DCmd, WireframeBoxCmd,
};
use bytemuck::{Pod, Zeroable};
use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use wgpu::util::DeviceExt;

const BUILTIN_FONT_SLOT: i32 = i32::MIN;

const SHADER_3D: &str = include_str!("scene.wgsl");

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

const SHADER_2D: &str = r#"
@group(0) @binding(0) var base_tex: texture_2d<f32>;
@group(0) @binding(1) var base_sampler: sampler;

struct VertexIn {
    @location(0) pos: vec2<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
};

struct VertexOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
};

@vertex
fn vs_main(v: VertexIn) -> VertexOut {
    var out: VertexOut;
    out.clip_pos = vec4<f32>(v.pos, 0.0, 1.0);
    out.uv = v.uv;
    out.color = v.color;
    return out;
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let texel = textureSample(base_tex, base_sampler, in.uv);
    return texel * in.color;
}
"#;

const SHADER_POST_PASSTHROUGH: &str = r#"
@group(0) @binding(0) var scene_tex: texture_2d<f32>;
@group(0) @binding(1) var scene_sampler: sampler;

struct Out {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) idx: u32) -> Out {
    var pos = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -3.0),
        vec2<f32>(3.0, 1.0),
        vec2<f32>(-1.0, 1.0),
    );
    var out: Out;
    let p = pos[idx];
    out.pos = vec4<f32>(p, 0.0, 1.0);
    out.uv = vec2<f32>((p.x + 1.0) * 0.5, (1.0 - p.y) * 0.5);
    return out;
}

@fragment
fn fs_main(in: Out) -> @location(0) vec4<f32> {
    return textureSample(scene_tex, scene_sampler, in.uv);
}
"#;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Uniforms3D {
    view_proj: [[f32; 4]; 4],
    light_dir: [f32; 4],
    ambient: [f32; 4],
    sun_vp: [[f32; 4]; 4],
    eye: [f32; 4],
    settings: [f32; 4],
    forward: [f32; 4],
    right: [f32; 4],
    up: [f32; 4],
    lamps: [[[f32; 4]; 2]; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
struct Vertex3D {
    pos: [f32; 3],
    normal: [f32; 3],
    uv: [f32; 2],
    color: [f32; 4],
}

const BOX_LAYOUT: wgpu::VertexBufferLayout<'static> = wgpu::VertexBufferLayout {
    array_stride: std::mem::size_of::<Vertex3D>() as wgpu::BufferAddress,
    step_mode: wgpu::VertexStepMode::Vertex,
    attributes: &wgpu::vertex_attr_array![0=>Float32x3,1=>Float32x3,2=>Float32x2,3=>Float32x4],
};

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct VertexLine3D {
    pos: [f32; 3],
    color: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Vertex2D {
    pos: [f32; 2],
    uv: [f32; 2],
    color: [f32; 4],
}

struct CachedPost {
    key: String,
    pipeline: wgpu::RenderPipeline,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct TranslucentFace {
    center: [f32; 3],
    slot: i32,
    verts: [Vertex3D; 6],
}

impl TranslucentFace {
    #[inline]
    fn from_face(slot: i32, verts: [Vertex3D; 6]) -> Self {
        let center = [
            0.5 * (verts[0].pos[0] + verts[2].pos[0]),
            0.5 * (verts[0].pos[1] + verts[2].pos[1]),
            0.5 * (verts[0].pos[2] + verts[2].pos[2]),
        ];
        Self { center, slot, verts }
    }

    #[inline]
    fn dist_sq_to(&self, eye: [f32; 3]) -> f32 {
        let dx = self.center[0] - eye[0];
        let dy = self.center[1] - eye[1];
        let dz = self.center[2] - eye[2];
        dx * dx + dy * dy + dz * dz
    }
}

struct GpuStaticMesh {
    rev: i32,
    opaque_batches: Vec<(i32, wgpu::Buffer, u32)>,
    translucent_faces: Vec<TranslucentFace>,
}

struct BakedBoxes {
    opaque_batches: Vec<(i32, Vec<Vertex3D>)>,
    translucent_faces: Vec<TranslucentFace>,
}

pub struct GpuRenderer {
    #[cfg(target_vendor = "apple")]
    glyphs: glyphs::Atlas,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub target_format: wgpu::TextureFormat,
    width: u32,
    height: u32,
    logical_width: f32,
    logical_height: f32,

    uniform_buf: wgpu::Buffer,
    uniform_bg: wgpu::BindGroup,
    tex_bgl: wgpu::BindGroupLayout,
    sampler_nearest: wgpu::Sampler,
    sampler_linear: wgpu::Sampler,

    pipeline_3d: wgpu::RenderPipeline,
    pipeline_3d_translucent: wgpu::RenderPipeline,
    pipeline_3d_lines: wgpu::RenderPipeline,
    pipeline_2d: wgpu::RenderPipeline,
    post_bgl: wgpu::BindGroupLayout,
    post_passthrough: wgpu::RenderPipeline,
    custom_post: Option<CachedPost>,
    failed_post_key: Option<String>,

    scene_tex: wgpu::Texture,
    scene_view: wgpu::TextureView,
    scene_bg: wgpu::BindGroup,
    fx: effects::Effects,
    shadow_layout: wgpu::BindGroupLayout,

    textures: HashMap<i32, wgpu::BindGroup>,
    loaded_paths: HashMap<i32, String>,
    cached_meshes: HashMap<i32, GpuStaticMesh>,
    chunks: HashMap<i32, chunk::Mesh>,
    chunk_solid: wgpu::RenderPipeline,
    chunk_water: wgpu::RenderPipeline,
    pub visible_chunks: usize,
    pub upload_ms: f64,
    clock: Option<clock::Clock>,
}

impl GpuRenderer {
    pub fn new(
        device: wgpu::Device,
        queue: wgpu::Queue,
        target_format: wgpu::TextureFormat,
        width: u32,
        height: u32,
        logical_width: f32,
        logical_height: f32,
    ) -> Self {
        let width = width.max(1);
        let height = height.max(1);
        let logical_width = logical_width.max(1.0);
        let logical_height = logical_height.max(1.0);
        let scene_format = wgpu::TextureFormat::Rgba8Unorm;

        let uniform_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("faux_3d_uniforms"),
            contents: bytemuck::bytes_of(&Uniforms3D {
                view_proj: mat4_identity(),
                light_dir: [0.4, 0.85, 0.35, 1.0],
                ambient: [0.45, 0.5, 0.7, 1.0],
                ..Uniforms3D::zeroed()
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
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: uniform_buf.as_entire_binding() }],
        });

        let tex_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("faux_tex_bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        let sampler_nearest = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("faux_nearest"),
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            mipmap_filter: wgpu::FilterMode::Nearest,
            ..Default::default()
        });
        let sampler_linear = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("faux_linear"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        let mod_3d = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("faux_shader_3d"),
            source: wgpu::ShaderSource::Wgsl(SHADER_3D.into()),
        });
        let shadow_layout = effects::shadow_layout(&device);
        let fx = effects::Effects::new(
            &device,
            &mod_3d,
            &uniform_bgl,
            &shadow_layout,
            (width, height, -1),
        );
        let layout_3d = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("faux_layout_3d"),
            bind_group_layouts: &[&uniform_bgl, &tex_bgl, &shadow_layout],
            push_constant_ranges: &[],
        });
        let make_pipeline_3d =
            |label: &str, depth_write_enabled: bool, cull_mode: Option<wgpu::Face>, chunk: bool| {
                device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some(label),
                    layout: Some(&layout_3d),
                    vertex: wgpu::VertexState {
                        module: &mod_3d,
                        entry_point: Some(if chunk { "vs_chunk" } else { "vs_main" }),
                        compilation_options: wgpu::PipelineCompilationOptions::default(),
                        buffers: &[if chunk { chunk::LAYOUT } else { BOX_LAYOUT }],
                    },
                    fragment: Some(wgpu::FragmentState {
                        module: &mod_3d,
                        entry_point: Some("fs_main"),
                        compilation_options: wgpu::PipelineCompilationOptions::default(),
                        targets: &[Some(wgpu::ColorTargetState {
                            format: effects::HDR,
                            blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                            write_mask: wgpu::ColorWrites::ALL,
                        })],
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
        let pipeline_3d = make_pipeline_3d("faux_pipeline_3d", true, Some(wgpu::Face::Back), false);
        let pipeline_3d_translucent =
            make_pipeline_3d("faux_pipeline_3d_translucent", false, None, false);
        let chunk_solid = make_pipeline_3d("chunk_solid", true, None, true);
        let chunk_water = make_pipeline_3d("chunk_water", false, None, true);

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
                    format: effects::HDR,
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

        let mod_2d = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("faux_shader_2d"),
            source: wgpu::ShaderSource::Wgsl(SHADER_2D.into()),
        });
        let layout_2d = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("faux_layout_2d"),
            bind_group_layouts: &[&tex_bgl],
            push_constant_ranges: &[],
        });
        let pipeline_2d = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("faux_pipeline_2d"),
            layout: Some(&layout_2d),
            vertex: wgpu::VertexState {
                module: &mod_2d,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<Vertex2D>() as wgpu::BufferAddress,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &wgpu::vertex_attr_array![
                        0 => Float32x2,
                        1 => Float32x2,
                        2 => Float32x4
                    ],
                }],
            },
            fragment: Some(wgpu::FragmentState {
                module: &mod_2d,
                entry_point: Some("fs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: scene_format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        let post_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("faux_post_bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        let post_passthrough = Self::compile_post_pipeline(
            &device,
            &post_bgl,
            target_format,
            "passthrough",
            SHADER_POST_PASSTHROUGH,
        )
        .expect("built-in passthrough shader must compile");

        let (scene_tex, scene_view, scene_bg) = Self::create_targets(
            &device,
            &post_bgl,
            &sampler_linear,
            scene_format,
            width,
            height,
        );

        let mut textures = HashMap::new();
        let white_bg = Self::upload_rgba_texture(
            &device,
            &queue,
            &tex_bgl,
            &sampler_nearest,
            1,
            1,
            &[255, 255, 255, 255],
        );
        textures.insert(-1, white_bg);
        let (font_w, font_h, font_rgba) = font8x8::build_atlas_rgba();
        let font_bg = Self::upload_rgba_texture(
            &device,
            &queue,
            &tex_bgl,
            &sampler_nearest,
            font_w,
            font_h,
            &font_rgba,
        );
        textures.insert(BUILTIN_FONT_SLOT, font_bg);

        Self {
            #[cfg(target_vendor = "apple")]
            glyphs: Default::default(),
            device,
            queue,
            target_format,
            width,
            height,
            logical_width,
            logical_height,
            uniform_buf,
            uniform_bg,
            tex_bgl,
            sampler_nearest,
            sampler_linear,
            pipeline_3d,
            pipeline_3d_translucent,
            pipeline_3d_lines,
            pipeline_2d,
            post_bgl,
            post_passthrough,
            custom_post: None,
            failed_post_key: None,
            scene_tex,
            scene_view,
            scene_bg,
            fx,
            shadow_layout,
            textures,
            loaded_paths: HashMap::new(),
            cached_meshes: HashMap::new(),
            chunks: HashMap::new(),
            chunk_solid,
            chunk_water,
            visible_chunks: 0,
            upload_ms: 0.,
            clock: None,
        }
    }

    /// 清空已烘焙的常驻静态 3D 网格缓存（会话重开或读档时调用，避免同版本号命中旧世界网格）。
    pub fn clear_mesh_cache(&mut self) {
        self.chunks.clear();
        self.cached_meshes.clear();
    }

    pub fn resize(&mut self, width: u32, height: u32, logical_width: f32, logical_height: f32) {
        let width = width.max(1);
        let height = height.max(1);
        self.logical_width = logical_width.max(1.0);
        self.logical_height = logical_height.max(1.0);
        if self.width == width && self.height == height {
            return;
        }
        self.width = width;
        self.height = height;
        let (st, sv, sbg) = Self::create_targets(
            &self.device,
            &self.post_bgl,
            &self.sampler_linear,
            wgpu::TextureFormat::Rgba8Unorm,
            width,
            height,
        );
        self.scene_tex = st;
        self.scene_view = sv;
        self.scene_bg = sbg;
    }

    fn create_targets(
        device: &wgpu::Device,
        post_bgl: &wgpu::BindGroupLayout,
        sampler: &wgpu::Sampler,
        scene_format: wgpu::TextureFormat,
        width: u32,
        height: u32,
    ) -> (wgpu::Texture, wgpu::TextureView, wgpu::BindGroup) {
        let scene_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("faux_scene_color"),
            size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: scene_format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let scene_view = scene_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let scene_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("faux_scene_bg"),
            layout: post_bgl,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&scene_view) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(sampler) },
            ],
        });
        (scene_tex, scene_view, scene_bg)
    }

    fn upload_rgba_texture(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        tex_bgl: &wgpu::BindGroupLayout,
        sampler: &wgpu::Sampler,
        width: u32,
        height: u32,
        rgba: &[u8],
    ) -> wgpu::BindGroup {
        let size = wgpu::Extent3d { width, height, depth_or_array_layers: 1 };
        let tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("faux_user_tex"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            rgba,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(4 * width), rows_per_image: Some(height) },
            size,
        );
        let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("faux_user_tex_bg"),
            layout: tex_bgl,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&view) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(sampler) },
            ],
        })
    }

    fn compile_post_pipeline(
        device: &wgpu::Device,
        post_bgl: &wgpu::BindGroupLayout,
        target_format: wgpu::TextureFormat,
        label: &str,
        wgsl: &str,
    ) -> Result<wgpu::RenderPipeline, String> {
        device.push_error_scope(wgpu::ErrorFilter::Validation);
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some(label),
            source: wgpu::ShaderSource::Wgsl(wgsl.into()),
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("faux_post_layout"),
            bind_group_layouts: &[post_bgl],
            push_constant_ranges: &[],
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(label),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: target_format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });
        if let Some(err) = pollster::block_on(device.pop_error_scope()) {
            return Err(err.to_string());
        }
        Ok(pipeline)
    }

    fn sync_resources(&mut self, frame: &FrameCommands, asset_root: &Path) {
        for tex in &frame.textures {
            if tex.slot <= BUILTIN_FONT_SLOT + 1 || tex.slot == -1 {
                eprintln!("faux-wgpu: 贴图槽位 {} 为外壳保留槽位，已忽略", tex.slot);
                continue;
            }
            if self
                .loaded_paths
                .get(&tex.slot)
                .is_some_and(|p| p == &tex.path)
            {
                continue;
            }
            match asset_path(asset_root, &tex.path)
                .and_then(|path| image::open(path).map_err(|err| err.to_string()))
            {
                Ok(img) => {
                    let rgba = img.to_rgba8();
                    let bg = Self::upload_rgba_texture(
                        &self.device,
                        &self.queue,
                        &self.tex_bgl,
                        &self.sampler_nearest,
                        rgba.width(),
                        rgba.height(),
                        rgba.as_raw(),
                    );
                    self.textures.insert(tex.slot, bg);
                    self.loaded_paths.insert(tex.slot, tex.path.clone());
                }
                Err(err) => {
                    eprintln!("faux-wgpu: 贴图加载失败 slot={} path={}: {err}", tex.slot, tex.path);
                }
            }
        }

        match &frame.post_shader {
            None => {
                self.custom_post = None;
            }
            Some(post) => {
                let key = format!("{}:{}", post.name, post.wgsl);
                let already_ok = self.custom_post.as_ref().is_some_and(|c| c.key == key);
                let already_failed = self.failed_post_key.as_ref().is_some_and(|k| k == &key);
                if !already_ok && !already_failed {
                    match Self::compile_post_pipeline(
                        &self.device,
                        &self.post_bgl,
                        self.target_format,
                        &post.name,
                        &post.wgsl,
                    ) {
                        Ok(pipeline) => {
                            self.custom_post = Some(CachedPost { key, pipeline });
                            self.failed_post_key = None;
                        }
                        Err(err) => {
                            eprintln!("faux-wgpu: 模组后处理着色器 `{}` 编译失败，已回退默认管线:\n{err}", post.name);
                            self.custom_post = None;
                            self.failed_post_key = Some(key);
                        }
                    }
                }
            }
        }
    }

    fn upload_static_meshes(&mut self, uploads: &[MeshUploadCmd]) {
        for upload in uploads {
            if self.cached_meshes.get(&upload.id).is_some_and(|m| m.rev == upload.rev) {
                continue;
            }
            let baked = bake_boxes(&upload.boxes);
            let mut opaque_batches = Vec::with_capacity(baked.opaque_batches.len());
            for (slot, verts) in baked.opaque_batches {
                let buf = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("faux_static_mesh_3d_opaque"),
                    contents: bytemuck::cast_slice(&verts),
                    usage: wgpu::BufferUsages::VERTEX,
                });
                opaque_batches.push((slot, buf, verts.len() as u32));
            }
            self.cached_meshes.insert(
                upload.id,
                GpuStaticMesh {
                    rev: upload.rev,
                    opaque_batches,
                    translucent_faces: baked.translucent_faces,
                },
            );
        }
    }

    pub fn benchmark(&mut self, active: bool) {
        if !active {
            self.clock = None;
        } else if self.clock.is_none()
            && self
                .device
                .features()
                .contains(wgpu::Features::TIMESTAMP_QUERY)
        {
            self.clock = Some(clock::Clock::new(&self.device));
        }
    }

    pub fn gpu_ms(&self) -> Option<f64> {
        self.clock.as_ref()?.milliseconds(&self.device, &self.queue)
    }

    pub fn resident_chunks(&self) -> usize {
        self.chunks.len()
    }

    pub fn render_to_view(
        &mut self,
        target_view: &wgpu::TextureView,
        frame: &FrameCommands,
        asset_root: &Path,
    ) {
        self.sync_resources(frame, asset_root);
        let start = std::time::Instant::now();
        for id in &frame.removed {
            self.chunks.remove(id);
            self.cached_meshes.remove(id);
        }
        for upload in &frame.chunks {
            self.cached_meshes.remove(&upload.id);
            if !self
                .chunks
                .get(&upload.id)
                .is_some_and(|mesh| mesh.rev == upload.rev)
            {
                self.chunks
                    .insert(upload.id, chunk::Mesh::new(&self.device, upload));
            }
        }
        for mesh in &frame.mesh_uploads {
            self.chunks.remove(&mesh.id);
        }
        self.upload_static_meshes(&frame.mesh_uploads);
        self.upload_ms = start.elapsed().as_secs_f64() * 1000.;

        let aspect = self.width as f32 / self.height as f32;
        let view = mat4_look_fps(frame.camera.eye, frame.camera.yaw, frame.camera.pitch);
        let proj = mat4_perspective(frame.camera.fov_deg.to_radians(), aspect, 0.1, 512.0);
        let [seconds, fog, quality, exposure, bloom] =
            frame.atmosphere.unwrap_or([0., 1., -1., 1., 0.]);
        self.fx.prepare(
            &self.device,
            &self.shadow_layout,
            (self.width, self.height, quality as i32),
        );
        let targets = &self.fx.targets;
        let [x, y, z] = frame.camera.eye;
        let forward = [-view[0][2], -view[1][2], -view[2][2]];
        let basis = |i: usize, s: f32| {
            [
                view[0][i] / proj[i][i],
                view[1][i] / proj[i][i],
                view[2][i] / proj[i][i],
                2. / s,
            ]
        };
        let mut lamps = [[[0.; 4]; 2]; 4];
        for (out, lamp) in lamps.iter_mut().zip(&frame.lamps) {
            *out = *lamp;
        }
        let uniforms = Uniforms3D {
            eye: [x, y, z, seconds],
            settings: [fog, quality, exposure, bloom],
            lamps,
            forward: [forward[0], forward[1], forward[2], 0.],
            right: basis(0, targets.width as f32),
            up: basis(1, targets.height as f32),
            sun_vp: effects::sun_matrix(frame.camera.eye, forward, frame.light.dir, quality as i32),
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
        };
        self.queue
            .write_buffer(&self.uniform_buf, 0, bytemuck::bytes_of(&uniforms));

        // 仅在存在动态 3D 盒体时构建临时不透明批次，避免稳态全缓存帧的无用 HashMap 与空缓冲分配。
        let dyn_baked = bake_boxes(&frame.boxes);
        let mut gpu_3d_opaque: Vec<(i32, wgpu::Buffer, u32)> =
            Vec::with_capacity(dyn_baked.opaque_batches.len());
        for (slot, verts) in dyn_baked.opaque_batches {
            let buf = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("faux_batch_3d_opaque"),
                contents: bytemuck::cast_slice(&verts),
                usage: wgpu::BufferUsages::VERTEX,
            });
            gpu_3d_opaque.push((slot, buf, verts.len() as u32));
        }

        // 半透明阶段：合并常驻静态网格的半透明面与动态半透明面，按距相机由远到近排序后合批上传。
        let eye = frame.camera.eye;
        let mut visible = frame
            .draw_meshes
            .iter()
            .filter_map(|id| self.chunks.get(id))
            .filter(|m| m.bounds.visible(&uniforms.view_proj))
            .collect::<Vec<_>>();
        visible.sort_unstable_by(|a, b| a.bounds.distance(eye).total_cmp(&b.bounds.distance(eye)));
        self.visible_chunks = visible.len();
        let mut translucent_refs: Vec<(f32, &TranslucentFace)> = Vec::new();
        for mesh_id in &frame.draw_meshes {
            if let Some(mesh) = self.cached_meshes.get(mesh_id)
                && !mesh.translucent_faces.is_empty()
            {
                translucent_refs.reserve(mesh.translucent_faces.len());
                for face in &mesh.translucent_faces {
                    translucent_refs.push((face.dist_sq_to(eye), face));
                }
            }
        }
        if !dyn_baked.translucent_faces.is_empty() {
            translucent_refs.reserve(dyn_baked.translucent_faces.len());
            for face in &dyn_baked.translucent_faces {
                translucent_refs.push((face.dist_sq_to(eye), face));
            }
        }
        let mut gpu_3d_translucent: Vec<(i32, wgpu::Buffer, u32)> = Vec::new();
        if !translucent_refs.is_empty() {
            translucent_refs.sort_by(|a, b| b.0.total_cmp(&a.0));
            let cpu_t_batches = build_translucent_batches(&translucent_refs);
            gpu_3d_translucent.reserve(cpu_t_batches.len());
            for (slot, verts) in cpu_t_batches {
                let buf = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("faux_batch_3d_translucent"),
                    contents: bytemuck::cast_slice(&verts),
                    usage: wgpu::BufferUsages::VERTEX,
                });
                gpu_3d_translucent.push((slot, buf, verts.len() as u32));
            }
        }

        // 3D 线框盒批次（紧接在不透明与半透明盒体之后绘制，支持深度测试但不写深度）
        let gpu_3d_lines = if !frame.wireframes.is_empty() {
            let mut wireframe_verts: Vec<VertexLine3D> = Vec::with_capacity(frame.wireframes.len() * 24);
            for wf in &frame.wireframes {
                emit_wireframe_box_lines(wf, &mut wireframe_verts);
            }
            if !wireframe_verts.is_empty() {
                let buf = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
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

        // 按真实提交顺序合批 2D 矩形与文本（相邻同贴图槽位自动合批，避免底层文字穿透盖在后提交遮罩之上）
        #[cfg(target_vendor = "apple")]
        if let Some(rgba) = self.glyphs.prepare(frame) {
            self.textures
                .insert(glyphs::SLOT, self.glyphs.upload(self, &rgba));
        }
        let cpu_2d_batches = build_batches(
            frame,
            self.logical_width,
            self.logical_height,
            #[cfg(target_vendor = "apple")]
            Some(&self.glyphs),
        );
        let mut gpu_2d: Vec<(i32, wgpu::Buffer, u32)> = Vec::with_capacity(cpu_2d_batches.len());
        for (slot, verts) in cpu_2d_batches {
            let label = if slot == BUILTIN_FONT_SLOT {
                "faux_batch_2d_text"
            } else {
                "faux_batch_2d"
            };
            let buf = self
                .device
                .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some(label),
                    contents: bytemuck::cast_slice(&verts),
                    usage: wgpu::BufferUsages::VERTEX,
                });
            gpu_2d.push((slot, buf, verts.len() as u32));
        }

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("faux_frame_encoder"),
            });

        let mut begin = self.clock.as_ref().map(|clock| clock.stamp(true));
        if quality >= 1. && frame.light.dir[1] > 0. {
            let sun = Uniforms3D {
                view_proj: uniforms.sun_vp,
                ..uniforms
            };
            self.queue
                .write_buffer(&self.fx.sun_buffer, 0, bytemuck::bytes_of(&sun));
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("sun"),
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &targets.shadow,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: begin.take(),
                occlusion_query_set: None,
            });
            pass.set_pipeline(&self.fx.shadow_chunk);
            pass.set_bind_group(0, &self.fx.sun_bg, &[]);
            for id in &frame.draw_meshes {
                if let Some(m) = self.chunks.get(id)
                    && m.bounds.visible(&sun.view_proj)
                {
                    m.draw(&mut pass, false);
                }
            }
            pass.set_pipeline(&self.fx.shadow_box);
            let cached = frame
                .draw_meshes
                .iter()
                .filter_map(|id| self.cached_meshes.get(id))
                .flat_map(|m| &m.opaque_batches);
            for (_, buf, count) in cached.chain(&gpu_3d_opaque) {
                pass.set_vertex_buffer(0, buf.slice(..));
                pass.draw(0..*count, 0..1);
            }
        }
        // 主视图：先不透明、再天空和透明面。
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("faux_pass_3d"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &targets.hdr,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: frame.clear_color[0] as f64,
                            g: frame.clear_color[1] as f64,
                            b: frame.clear_color[2] as f64,
                            a: 1.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &targets.depth,
                    depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(1.0), store: wgpu::StoreOp::Store }),
                    stencil_ops: None,
                }),
                timestamp_writes: begin.take(),
                occlusion_query_set: None,
            });
            pass.set_pipeline(&self.pipeline_3d);
            pass.set_bind_group(0, &self.uniform_bg, &[]);
            pass.set_bind_group(2, &targets.sample, &[]);
            if !visible.is_empty() {
                pass.set_pipeline(&self.chunk_solid);
                pass.set_bind_group(1, &self.textures[&-1], &[]);
                for m in &visible {
                    m.draw(&mut pass, false);
                }
                pass.set_pipeline(&self.pipeline_3d);
            }
            let mut last_opaque_slot: Option<i32> = None;
            for mesh_id in &frame.draw_meshes {
                if let Some(mesh) = self.cached_meshes.get(mesh_id) {
                    for (slot, buf, count) in &mesh.opaque_batches {
                        if last_opaque_slot != Some(*slot) {
                            let bg = self.textures.get(slot).unwrap_or_else(|| &self.textures[&-1]);
                            pass.set_bind_group(1, bg, &[]);
                            last_opaque_slot = Some(*slot);
                        }
                        pass.set_vertex_buffer(0, buf.slice(..));
                        pass.draw(0..*count, 0..1);
                    }
                }
            }
            for (slot, buf, count) in &gpu_3d_opaque {
                if last_opaque_slot != Some(*slot) {
                    let bg = self.textures.get(slot).unwrap_or_else(|| &self.textures[&-1]);
                    pass.set_bind_group(1, bg, &[]);
                    last_opaque_slot = Some(*slot);
                }
                pass.set_vertex_buffer(0, buf.slice(..));
                pass.draw(0..*count, 0..1);
            }
            if frame.atmosphere.is_some() {
                pass.set_pipeline(&self.fx.sky);
                pass.draw(0..3, 0..1);
                pass.set_pipeline(&self.pipeline_3d);
                pass.set_bind_group(2, &targets.sample, &[]);
            }
            if !visible.is_empty() {
                pass.set_pipeline(&self.chunk_water);
                pass.set_bind_group(1, &self.textures[&-1], &[]);
                for m in visible.iter().rev() {
                    m.draw(&mut pass, true);
                }
            }
            if !gpu_3d_translucent.is_empty() {
                pass.set_pipeline(&self.pipeline_3d_translucent);
                pass.set_bind_group(0, &self.uniform_bg, &[]);
                let mut last_t_slot: Option<i32> = None;
                for (slot, buf, count) in &gpu_3d_translucent {
                    if last_t_slot != Some(*slot) {
                        let bg = self.textures.get(slot).unwrap_or_else(|| &self.textures[&-1]);
                        pass.set_bind_group(1, bg, &[]);
                        last_t_slot = Some(*slot);
                    }
                    pass.set_vertex_buffer(0, buf.slice(..));
                    pass.draw(0..*count, 0..1);
                }
            }
            if let Some((buf, count)) = &gpu_3d_lines {
                pass.set_pipeline(&self.pipeline_3d_lines);
                pass.set_bind_group(0, &self.uniform_bg, &[]);
                pass.set_vertex_buffer(0, buf.slice(..));
                pass.draw(0..*count, 0..1);
            }
        }

        self.fx.finish(
            &mut encoder,
            &self.queue,
            &self.scene_view,
            uniforms.settings,
        );
        // 界面以原生分辨率绘制，避开曝光和泛光。
        if !gpu_2d.is_empty() {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("faux_pass_2d"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.scene_view,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            pass.set_pipeline(&self.pipeline_2d);
            for (slot, buf, count) in &gpu_2d {
                let bg = self.textures.get(slot).unwrap_or_else(|| &self.textures[&-1]);
                pass.set_bind_group(0, bg, &[]);
                pass.set_vertex_buffer(0, buf.slice(..));
                pass.draw(0..*count, 0..1);
            }
        }

        // Pass 3: 后处理（默认直通或 Mod 提供的自定义 WGSL）输出到最终目标
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("faux_pass_post"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: self.clock.as_ref().map(|clock| clock.stamp(false)),
                occlusion_query_set: None,
            });
            let pipe = self
                .custom_post
                .as_ref()
                .map(|c| &c.pipeline)
                .unwrap_or(&self.post_passthrough);
            pass.set_pipeline(pipe);
            pass.set_bind_group(0, &self.scene_bg, &[]);
            pass.draw(0..3, 0..1);
        }

        if let Some(clock) = &self.clock {
            clock.resolve(&mut encoder);
        }
        self.queue.submit(Some(encoder.finish()));
    }

    /// 创建可复用的无头离屏渲染目标纹理与视图（支持多帧连续 GPU 渲染计时与最终回读）。
    pub fn create_offscreen_target(&self) -> (wgpu::Texture, wgpu::TextureView) {
        let tex = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("faux_headless_out"),
            size: wgpu::Extent3d { width: self.width, height: self.height, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.target_format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
        (tex, view)
    }

    /// 将离屏渲染目标纹理回读并保存为 PNG。
    pub fn readback_texture_to_png(&self, tex: &wgpu::Texture, out_path: &Path) -> Result<(), String> {
        let bytes_per_pixel = 4u32;
        let unpadded_bpr = self.width * bytes_per_pixel;
        let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let padded_bpr = unpadded_bpr.div_ceil(align) * align;

        let readback = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("faux_readback"),
            size: (padded_bpr * self.height) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });

        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("faux_readback_encoder"),
        });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded_bpr),
                    rows_per_image: Some(self.height),
                },
            },
            wgpu::Extent3d { width: self.width, height: self.height, depth_or_array_layers: 1 },
        );
        self.queue.submit(Some(encoder.finish()));

        let slice = readback.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
        self.device.poll(wgpu::Maintain::Wait);
        rx.recv()
            .map_err(|e| e.to_string())?
            .map_err(|e| format!("GPU 缓冲映射失败: {e:?}"))?;

        let mapped = slice.get_mapped_range();
        let mut pixels = Vec::with_capacity((self.width * self.height * 4) as usize);
        for row in 0..self.height as usize {
            let start = row * padded_bpr as usize;
            pixels.extend_from_slice(&mapped[start..start + unpadded_bpr as usize]);
        }
        drop(mapped);
        readback.unmap();

        if let Some(parent) = out_path.parent() && !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        image::save_buffer(out_path, &pixels, self.width, self.height, image::ColorType::Rgba8)
            .map_err(|e| format!("保存 PNG 失败: {e}"))?;
        Ok(())
    }

    /// 无头 GPU 离屏渲染并保存为 PNG（用于真机/CI 视觉验证）。
    #[allow(dead_code)]
    pub fn render_to_png(&mut self, frame: &FrameCommands, asset_root: &Path, out_path: &Path) -> Result<(), String> {
        let (tex, view) = self.create_offscreen_target();
        self.render_to_view(&view, frame, asset_root);
        self.readback_texture_to_png(&tex, out_path)
    }
}

/// 模组给的贴图路径只能指到资源根目录之内：须是相对路径、不含 `..`，
/// 并且规范化（解开符号链接）之后仍在根目录下。
fn asset_path(root: &Path, path: &str) -> Result<PathBuf, String> {
    for part in Path::new(path).components() {
        match part {
            Component::Normal(_) | Component::CurDir => {}
            Component::ParentDir => return Err("拒绝：路径里有 `..`".into()),
            Component::RootDir | Component::Prefix(_) => return Err("拒绝：不是资源根目录下的相对路径".into()),
        }
    }
    let root = root.canonicalize().map_err(|err| format!("资源根目录 {} 不可用: {err}", root.display()))?;
    let full = root.join(path).canonicalize().map_err(|err| err.to_string())?;
    if !full.starts_with(&root) {
        return Err("拒绝：经符号链接指到了资源根目录之外".into());
    }
    Ok(full)
}

#[derive(Clone, Copy)]
struct EulerRot3 {
    sx: f32,
    cx: f32,
    sy: f32,
    cy: f32,
    sz: f32,
    cz: f32,
}

impl EulerRot3 {
    fn from_xyz(rot: [f32; 3]) -> Self {
        let (sx, cx) = rot[0].sin_cos();
        let (sy, cy) = rot[1].sin_cos();
        let (sz, cz) = rot[2].sin_cos();
        Self { sx, cx, sy, cy, sz, cz }
    }

    /// 按 Rz * Ry * Rx 顺序旋转向量（先绕局部 X，再绕 Y，最后绕 Z）。
    #[inline]
    fn rotate(&self, v: [f32; 3]) -> [f32; 3] {
        // Rx
        let x1 = v[0];
        let y1 = v[1] * self.cx - v[2] * self.sx;
        let z1 = v[1] * self.sx + v[2] * self.cx;
        // Ry
        let x2 = x1 * self.cy + z1 * self.sy;
        let y2 = y1;
        let z2 = -x1 * self.sy + z1 * self.cy;
        // Rz
        let x3 = x2 * self.cz - y2 * self.sz;
        let y3 = x2 * self.sz + y2 * self.cz;
        let z3 = z2;
        [x3, y3, z3]
    }
}

#[inline]
fn normalize3(v: [f32; 3]) -> [f32; 3] {
    let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if len > 1e-6 {
        [v[0] / len, v[1] / len, v[2] / len]
    } else {
        [0.0, 1.0, 0.0]
    }
}

fn box_face_vertices(b: &BoxCmd) -> Vec<(i32, [Vertex3D; 6])> {
    if b.face_mask == 0 {
        return Vec::new();
    }
    let hx = b.size[0] * 0.5;
    let hy = b.size[1] * 0.5;
    let hz = b.size[2] * 0.5;
    let [cx, cy, cz] = b.pos;
    let uvs = [[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]];

    if b.rot == [0.0, 0.0, 0.0] {
        let faces: [([f32; 3], [[f32; 3]; 4], i32); 6] = [
            // bit 0: +Y 顶
            ([0.0, 1.0, 0.0], [[cx - hx, cy + hy, cz + hz], [cx + hx, cy + hy, cz + hz], [cx + hx, cy + hy, cz - hz], [cx - hx, cy + hy, cz - hz]], b.tex_top),
            // bit 1: -Y 底
            ([0.0, -1.0, 0.0], [[cx - hx, cy - hy, cz - hz], [cx + hx, cy - hy, cz - hz], [cx + hx, cy - hy, cz + hz], [cx - hx, cy - hy, cz + hz]], b.tex_bottom),
            // bit 2: +Z 前
            ([0.0, 0.0, 1.0], [[cx - hx, cy - hy, cz + hz], [cx + hx, cy - hy, cz + hz], [cx + hx, cy + hy, cz + hz], [cx - hx, cy + hy, cz + hz]], b.tex_side),
            // bit 3: -Z 后
            ([0.0, 0.0, -1.0], [[cx + hx, cy - hy, cz - hz], [cx - hx, cy - hy, cz - hz], [cx - hx, cy + hy, cz - hz], [cx + hx, cy + hy, cz - hz]], b.tex_side),
            // bit 4: +X 右
            ([1.0, 0.0, 0.0], [[cx + hx, cy - hy, cz + hz], [cx + hx, cy - hy, cz - hz], [cx + hx, cy + hy, cz - hz], [cx + hx, cy + hy, cz + hz]], b.tex_side),
            // bit 5: -X 左
            ([-1.0, 0.0, 0.0], [[cx - hx, cy - hy, cz - hz], [cx - hx, cy - hy, cz + hz], [cx - hx, cy + hy, cz + hz], [cx - hx, cy + hy, cz - hz]], b.tex_side),
        ];

        let mut out = Vec::with_capacity(b.face_mask.count_ones() as usize);
        for (idx, (normal, c, slot)) in faces.into_iter().enumerate() {
            if (b.face_mask & (1 << idx)) == 0 {
                continue;
            }
            let mk = |i: usize| Vertex3D { pos: c[i], normal, uv: uvs[i], color: b.color };
            out.push((slot, [mk(0), mk(1), mk(2), mk(0), mk(2), mk(3)]));
        }
        return out;
    }

    let rot = EulerRot3::from_xyz(b.rot);
    let local_faces: [([f32; 3], [[f32; 3]; 4], i32); 6] = [
        // bit 0: +Y 顶
        ([0.0, 1.0, 0.0], [[-hx, hy, hz], [hx, hy, hz], [hx, hy, -hz], [-hx, hy, -hz]], b.tex_top),
        // bit 1: -Y 底
        ([0.0, -1.0, 0.0], [[-hx, -hy, -hz], [hx, -hy, -hz], [hx, -hy, hz], [-hx, -hy, hz]], b.tex_bottom),
        // bit 2: +Z 前
        ([0.0, 0.0, 1.0], [[-hx, -hy, hz], [hx, -hy, hz], [hx, hy, hz], [-hx, hy, hz]], b.tex_side),
        // bit 3: -Z 后
        ([0.0, 0.0, -1.0], [[hx, -hy, -hz], [-hx, -hy, -hz], [-hx, hy, -hz], [hx, hy, -hz]], b.tex_side),
        // bit 4: +X 右
        ([1.0, 0.0, 0.0], [[hx, -hy, hz], [hx, -hy, -hz], [hx, hy, -hz], [hx, hy, hz]], b.tex_side),
        // bit 5: -X 左
        ([-1.0, 0.0, 0.0], [[-hx, -hy, -hz], [-hx, -hy, hz], [-hx, hy, hz], [-hx, hy, -hz]], b.tex_side),
    ];

    let mut out = Vec::with_capacity(b.face_mask.count_ones() as usize);
    for (idx, (local_normal, local_corners, slot)) in local_faces.into_iter().enumerate() {
        if (b.face_mask & (1 << idx)) == 0 {
            continue;
        }
        let normal = normalize3(rot.rotate(local_normal));
        let world_corners = local_corners.map(|p| {
            let r = rot.rotate(p);
            [r[0] + cx, r[1] + cy, r[2] + cz]
        });
        let mk = |i: usize| Vertex3D { pos: world_corners[i], normal, uv: uvs[i], color: b.color };
        out.push((slot, [mk(0), mk(1), mk(2), mk(0), mk(2), mk(3)]));
    }
    out
}

fn emit_box(batches: &mut HashMap<i32, Vec<Vertex3D>>, b: &BoxCmd) {
    for (slot, verts) in box_face_vertices(b) {
        batches.entry(slot).or_default().extend_from_slice(&verts);
    }
}

/// 将一组 3D 盒体烘焙为按贴图槽位排序的不透明顶点批次与半透明面列表（供静态网格与动态盒体共用）。
fn bake_boxes(boxes: &[BoxCmd]) -> BakedBoxes {
    if boxes.is_empty() {
        return BakedBoxes {
            opaque_batches: Vec::new(),
            translucent_faces: Vec::new(),
        };
    }
    let mut opaque_map: HashMap<i32, Vec<Vertex3D>> = HashMap::new();
    let mut translucent_faces: Vec<TranslucentFace> = Vec::new();
    for b in boxes {
        if b.color[3] >= 0.99 {
            emit_box(&mut opaque_map, b);
        } else {
            for (slot, face_verts) in box_face_vertices(b) {
                translucent_faces.push(TranslucentFace::from_face(slot, face_verts));
            }
        }
    }
    let mut opaque_batches: Vec<(i32, Vec<Vertex3D>)> = opaque_map
        .into_iter()
        .filter(|(_, verts)| !verts.is_empty())
        .collect();
    opaque_batches.sort_by_key(|(slot, _)| *slot);
    BakedBoxes { opaque_batches, translucent_faces }
}

/// 将已按距相机由远到近排序的半透明面合并为连续同槽位顶点批次。
fn build_translucent_batches(sorted_faces: &[(f32, &TranslucentFace)]) -> Vec<(i32, Vec<Vertex3D>)> {
    let mut out: Vec<(i32, Vec<Vertex3D>)> = Vec::new();
    let mut cur_slot: Option<i32> = None;
    let mut cur_verts: Vec<Vertex3D> = Vec::new();
    for (_, face) in sorted_faces {
        if cur_slot.is_some() && cur_slot != Some(face.slot) {
            out.push((cur_slot.unwrap(), std::mem::take(&mut cur_verts)));
        }
        cur_slot = Some(face.slot);
        cur_verts.extend_from_slice(&face.verts);
    }
    if let Some(slot) = cur_slot
        && !cur_verts.is_empty()
    {
        out.push((slot, cur_verts));
    }
    out
}

fn emit_wireframe_box_lines(cmd: &WireframeBoxCmd, out: &mut Vec<VertexLine3D>) {
    let hx = cmd.size[0] * 0.5;
    let hy = cmd.size[1] * 0.5;
    let hz = cmd.size[2] * 0.5;
    let [cx, cy, cz] = cmd.pos;
    let c = [
        [cx - hx, cy - hy, cz - hz], // 0
        [cx + hx, cy - hy, cz - hz], // 1
        [cx + hx, cy - hy, cz + hz], // 2
        [cx - hx, cy - hy, cz + hz], // 3
        [cx - hx, cy + hy, cz - hz], // 4
        [cx + hx, cy + hy, cz - hz], // 5
        [cx + hx, cy + hy, cz + hz], // 6
        [cx - hx, cy + hy, cz + hz], // 7
    ];
    const EDGES: [(usize, usize); 12] = [
        (0, 1), (1, 2), (2, 3), (3, 0), // 底面 4 条边
        (4, 5), (5, 6), (6, 7), (7, 4), // 顶面 4 条边
        (0, 4), (1, 5), (2, 6), (3, 7), // 竖直 4 条棱
    ];
    for (a, b) in EDGES {
        out.push(VertexLine3D { pos: c[a], color: cmd.color });
        out.push(VertexLine3D { pos: c[b], color: cmd.color });
    }
}

fn push_rect_2d_batch(batches: &mut Vec<(i32, Vec<Vertex2D>)>, r: &Rect2DCmd, vw: f32, vh: f32) {
    let slot = r.tex;
    if batches.last().is_some_and(|(s, _)| *s == slot) {
        let (_, verts) = batches.last_mut().unwrap();
        emit_rect_2d(verts, r, vw, vh);
    } else {
        let mut verts = Vec::with_capacity(6);
        emit_rect_2d(&mut verts, r, vw, vh);
        if !verts.is_empty() {
            batches.push((slot, verts));
        }
    }
}

fn push_text_2d_batch(batches: &mut Vec<(i32, Vec<Vertex2D>)>, cmd: &Text2DCmd, vw: f32, vh: f32) {
    if batches.last().is_some_and(|(s, _)| *s == BUILTIN_FONT_SLOT) {
        let (_, verts) = batches.last_mut().unwrap();
        emit_text_2d(verts, cmd, vw, vh);
    } else {
        let mut verts = Vec::new();
        emit_text_2d(&mut verts, cmd, vw, vh);
        if !verts.is_empty() {
            batches.push((BUILTIN_FONT_SLOT, verts));
        }
    }
}

/// 按真实提交顺序构建 2D 顶点批次（连续相同贴图槽位合并，保证 `draw_rect_2d` 与 `draw_text_2d` 严格遵守 Z-order）。
/// 若 `frame.draw_2d` 为空但 `rects_2d`/`texts_2d` 非空，兼容回退为先画 `rects_2d` 再画 `texts_2d`。
#[cfg(test)]
fn build_2d_batches(frame: &FrameCommands, vw: f32, vh: f32) -> Vec<(i32, Vec<Vertex2D>)> {
    build_batches(
        frame,
        vw,
        vh,
        #[cfg(target_vendor = "apple")]
        None,
    )
}

fn build_batches(
    frame: &FrameCommands,
    vw: f32,
    vh: f32,
    #[cfg(target_vendor = "apple")] atlas: Option<&glyphs::Atlas>,
) -> Vec<(i32, Vec<Vertex2D>)> {
    let text = |batches: &mut Vec<(i32, Vec<Vertex2D>)>, t: &Text2DCmd| {
        #[cfg(target_vendor = "apple")]
        if let Some(atlas) = atlas
            && !t.text.is_ascii()
        {
            return atlas.emit(t, batches, vw, vh);
        }
        push_text_2d_batch(batches, t, vw, vh)
    };
    let mut batches: Vec<(i32, Vec<Vertex2D>)> = Vec::new();
    if !frame.draw_2d.is_empty() {
        for item in &frame.draw_2d {
            match item {
                Draw2DCmd::Rect(r) => push_rect_2d_batch(&mut batches, r, vw, vh),
                Draw2DCmd::Text(t) => text(&mut batches, t),
            }
        }
    } else {
        for r in &frame.rects_2d {
            push_rect_2d_batch(&mut batches, r, vw, vh);
        }
        for t in &frame.texts_2d {
            text(&mut batches, t);
        }
    }
    batches
}

fn emit_rect_2d(out: &mut Vec<Vertex2D>, r: &Rect2DCmd, vw: f32, vh: f32) {
    let x0 = (r.x / vw) * 2.0 - 1.0;
    let x1 = ((r.x + r.w) / vw) * 2.0 - 1.0;
    let y0 = 1.0 - (r.y / vh) * 2.0;
    let y1 = 1.0 - ((r.y + r.h) / vh) * 2.0;
    let [u0, v0, u1, v1] = r.uv;
    let c = r.color;
    let v0_v = Vertex2D { pos: [x0, y1], uv: [u0, v1], color: c };
    let v1_v = Vertex2D { pos: [x1, y1], uv: [u1, v1], color: c };
    let v2_v = Vertex2D { pos: [x1, y0], uv: [u1, v0], color: c };
    let v3_v = Vertex2D { pos: [x0, y0], uv: [u0, v0], color: c };
    out.extend_from_slice(&[v0_v, v1_v, v2_v, v0_v, v2_v, v3_v]);
}

fn emit_text_2d(out: &mut Vec<Vertex2D>, cmd: &Text2DCmd, vw: f32, vh: f32) {
    if !cmd.scale.is_finite() || cmd.scale <= 0.0 || cmd.text.is_empty() {
        return;
    }
    let char_w = 8.0 * cmd.scale;
    let char_h = 8.0 * cmd.scale;
    let line_h = 10.0 * cmd.scale;
    let mut cx = cmd.x;
    let mut cy = cmd.y;

    for ch in cmd.text.chars() {
        match ch {
            '\n' => {
                cx = cmd.x;
                cy += line_h;
            }
            '\r' => {}
            ' ' => {
                cx += char_w;
            }
            _ => {
                let rect = Rect2DCmd {
                    x: cx,
                    y: cy,
                    w: char_w,
                    h: char_h,
                    color: cmd.color,
                    tex: BUILTIN_FONT_SLOT,
                    uv: font8x8::glyph_uv(ch),
                };
                emit_rect_2d(out, &rect, vw, vh);
                cx += char_w;
            }
        }
    }
}

fn mat4_identity() -> [[f32; 4]; 4] {
    [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0]]
}

fn mat4_mul(a: [[f32; 4]; 4], b: [[f32; 4]; 4]) -> [[f32; 4]; 4] {
    let mut r = [[0.0; 4]; 4];
    for col in 0..4 {
        for row in 0..4 {
            r[col][row] = (0..4).map(|k| a[k][row] * b[col][k]).sum();
        }
    }
    r
}

fn mat4_perspective(fov_y: f32, aspect: f32, near: f32, far: f32) -> [[f32; 4]; 4] {
    let f = 1.0 / (fov_y * 0.5).tan();
    let nf = 1.0 / (near - far);
    [
        [f / aspect, 0.0, 0.0, 0.0],
        [0.0, f, 0.0, 0.0],
        [0.0, 0.0, far * nf, -1.0],
        [0.0, 0.0, far * near * nf, 0.0],
    ]
}

fn mat4_look_fps(eye: [f32; 3], yaw: f32, pitch: f32) -> [[f32; 4]; 4] {
    let cp = pitch.cos();
    let sp = pitch.sin();
    let sy = yaw.sin();
    let cy = yaw.cos();
    let fwd = [-sy * cp, sp, -cy * cp];
    let right = [cy, 0.0, -sy];
    let up = [
        right[1] * fwd[2] - right[2] * fwd[1],
        right[2] * fwd[0] - right[0] * fwd[2],
        right[0] * fwd[1] - right[1] * fwd[0],
    ];
    let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    [
        [right[0], up[0], -fwd[0], 0.0],
        [right[1], up[1], -fwd[1], 0.0],
        [right[2], up[2], -fwd[2], 0.0],
        [-dot(right, eye), -dot(up, eye), dot(fwd, eye), 1.0],
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn box_face_mask_emits_only_selected_faces() {
        let make = |face_mask: u8| BoxCmd {
            pos: [0.0, 0.0, 0.0],
            size: [1.0, 1.0, 1.0],
            rot: [0.0, 0.0, 0.0],
            color: [1.0, 1.0, 1.0, 1.0],
            tex_top: 10,
            tex_side: 20,
            tex_bottom: 30,
            face_mask,
        };
        assert_eq!(box_face_vertices(&make(0)).len(), 0);
        assert_eq!(box_face_vertices(&make(0x3F)).len(), 6);

        let expected = [
            (0u8, [0.0, 1.0, 0.0], 10),
            (1u8, [0.0, -1.0, 0.0], 30),
            (2u8, [0.0, 0.0, 1.0], 20),
            (3u8, [0.0, 0.0, -1.0], 20),
            (4u8, [1.0, 0.0, 0.0], 20),
            (5u8, [-1.0, 0.0, 0.0], 20),
        ];
        for (bit, normal, slot) in expected {
            let faces = box_face_vertices(&make(1 << bit));
            assert_eq!(faces.len(), 1);
            assert_eq!(faces[0].0, slot);
            assert_eq!(faces[0].1[0].normal, normal);
        }
    }

    #[test]
    fn rotated_box_applies_euler_xyz_to_vertices_and_normals() {
        use std::f32::consts::FRAC_PI_2;

        let approx3 = |a: [f32; 3], b: [f32; 3]| {
            (a[0] - b[0]).abs() < 1e-5 && (a[1] - b[1]).abs() < 1e-5 && (a[2] - b[2]).abs() < 1e-5
        };

        // 绕 Y 轴旋转 +PI/2：局部 +Z -> +X，局部 +X -> -Z，局部 +Y 保持 +Y
        let rotated_y = BoxCmd {
            pos: [10.0, 2.0, -3.0],
            size: [2.0, 4.0, 6.0], // hx=1, hy=2, hz=3
            rot: [0.0, FRAC_PI_2, 0.0],
            color: [1.0, 1.0, 1.0, 1.0],
            tex_top: 1,
            tex_side: 2,
            tex_bottom: 3,
            face_mask: 0x3F,
        };
        let faces = box_face_vertices(&rotated_y);
        assert_eq!(faces.len(), 6);
        // bit 0 (+Y) 保持 +Y
        assert!(approx3(faces[0].1[0].normal, [0.0, 1.0, 0.0]));
        // bit 2 (+Z) 旋转后法线为 +X，所有顶点 X 偏移应为 +hz = +3 -> 13.0
        assert!(approx3(faces[2].1[0].normal, [1.0, 0.0, 0.0]));
        for v in &faces[2].1 {
            assert!((v.pos[0] - 13.0).abs() < 1e-5, "pos={:?}", v.pos);
            assert!(v.pos[1] >= 0.0 - 1e-5 && v.pos[1] <= 4.0 + 1e-5);
            assert!(v.pos[2] >= -4.0 - 1e-5 && v.pos[2] <= -2.0 + 1e-5);
        }
        // bit 4 (+X) 旋转后法线为 -Z，所有顶点 Z 偏移应为 -hx = -1 -> -4.0
        assert!(approx3(faces[4].1[0].normal, [0.0, 0.0, -1.0]));
        for v in &faces[4].1 {
            assert!((v.pos[2] - (-4.0)).abs() < 1e-5, "pos={:?}", v.pos);
        }

        // 验证 Rz * Ry * Rx 组合顺序：先 Rx(+PI/2) 把 +Y 变 +Z，再 Ry(+PI/2) 把 +Z 变 +X，再 Rz(+PI/2) 把 +X 变 +Y
        let composed = BoxCmd {
            pos: [0.0, 0.0, 0.0],
            size: [2.0, 2.0, 2.0],
            rot: [FRAC_PI_2, FRAC_PI_2, FRAC_PI_2],
            color: [1.0, 1.0, 1.0, 1.0],
            tex_top: -1,
            tex_side: -1,
            tex_bottom: -1,
            face_mask: 1 << 0, // 仅测 +Y 面
        };
        let top = box_face_vertices(&composed);
        assert_eq!(top.len(), 1);
        assert!(approx3(top[0].1[0].normal, [0.0, 1.0, 0.0]), "got {:?}", top[0].1[0].normal);

        // rot = [0, 0, 0] 与绕任意轴旋转 0 弧度（如 2*PI）保持一致
        let zero = BoxCmd { rot: [0.0, 0.0, 0.0], ..rotated_y };
        let full_turn = BoxCmd { rot: [0.0, std::f32::consts::TAU, 0.0], ..rotated_y };
        let f_zero = box_face_vertices(&zero);
        let f_turn = box_face_vertices(&full_turn);
        assert_eq!(f_zero.len(), f_turn.len());
        for ((s0, v0), (s1, v1)) in f_zero.iter().zip(f_turn.iter()) {
            assert_eq!(s0, s1);
            for (a, b) in v0.iter().zip(v1.iter()) {
                assert!(approx3(a.pos, b.pos));
                assert!(approx3(a.normal, b.normal));
            }
        }
    }

    #[test]
    fn wireframe_box_emits_24_vertices_for_12_edges() {
        let cmd = WireframeBoxCmd {
            pos: [2.0, 3.0, -4.0],
            size: [2.0, 4.0, 6.0], // 半尺寸 (1, 2, 3)
            color: [1.0, 0.8, 0.2, 0.9],
        };
        let mut verts = Vec::new();
        emit_wireframe_box_lines(&cmd, &mut verts);
        assert_eq!(verts.len(), 24);

        let mut x_edges = 0;
        let mut y_edges = 0;
        let mut z_edges = 0;
        for edge in verts.chunks_exact(2) {
            let (a, b) = (edge[0], edge[1]);
            assert_eq!(a.color, cmd.color);
            assert_eq!(b.color, cmd.color);
            for p in [a.pos, b.pos] {
                assert!(((p[0] - 2.0).abs() - 1.0).abs() < 1e-5, "bad x: {:?}", p);
                assert!(((p[1] - 3.0).abs() - 2.0).abs() < 1e-5, "bad y: {:?}", p);
                assert!(((p[2] - (-4.0)).abs() - 3.0).abs() < 1e-5, "bad z: {:?}", p);
            }
            let dx = (a.pos[0] - b.pos[0]).abs();
            let dy = (a.pos[1] - b.pos[1]).abs();
            let dz = (a.pos[2] - b.pos[2]).abs();
            if dx > 1e-5 && dy < 1e-5 && dz < 1e-5 {
                assert!((dx - 2.0).abs() < 1e-5);
                x_edges += 1;
            } else if dy > 1e-5 && dx < 1e-5 && dz < 1e-5 {
                assert!((dy - 4.0).abs() < 1e-5);
                y_edges += 1;
            } else if dz > 1e-5 && dx < 1e-5 && dy < 1e-5 {
                assert!((dz - 6.0).abs() < 1e-5);
                z_edges += 1;
            } else {
                panic!("edge is not axis-aligned: {:?} -> {:?}", a.pos, b.pos);
            }
        }
        assert_eq!((x_edges, y_edges, z_edges), (4, 4, 4));
    }

    #[test]
    fn font8x8_atlas_and_text_2d_layout() {
        let (w, h, rgba) = font8x8::build_atlas_rgba();
        assert_eq!((w, h), (128, 48));
        assert_eq!(rgba.len(), (128 * 48 * 4) as usize);

        let count_opaque_in_cell = |ch: char| -> usize {
            let [u0, v0, u1, v1] = font8x8::glyph_uv(ch);
            let x0 = (u0 * w as f32).round() as u32;
            let y0 = (v0 * h as f32).round() as u32;
            let x1 = (u1 * w as f32).round() as u32;
            let y1 = (v1 * h as f32).round() as u32;
            assert_eq!((x1 - x0, y1 - y0), (8, 8));
            let mut count = 0;
            for py in y0..y1 {
                for px in x0..x1 {
                    let off = ((py * w + px) * 4) as usize;
                    if rgba[off + 3] == 255 {
                        assert_eq!(&rgba[off..off + 4], &[255, 255, 255, 255]);
                        count += 1;
                    } else {
                        assert_eq!(&rgba[off..off + 4], &[0, 0, 0, 0]);
                    }
                }
            }
            count
        };

        assert!(count_opaque_in_cell('A') > 0, "glyph 'A' must have foreground pixels");
        assert!(count_opaque_in_cell('0') > 0, "glyph '0' must have foreground pixels");
        assert_eq!(count_opaque_in_cell(' '), 0, "space glyph must be fully transparent");

        // 非 ASCII 中文安全回退到索引 95 占位方框且非空
        assert_eq!(font8x8::glyph_uv('中'), font8x8::glyph_uv('文'));
        assert_eq!(font8x8::glyph_uv('中'), font8x8::glyph_uv('\u{FFFD}'));
        assert!(count_opaque_in_cell('中') > 0, "placeholder glyph must be visible");

        // scale <= 0.0 或 NaN 安全跳过
        let mut skipped = Vec::new();
        for bad_scale in [0.0, -1.5, f32::NAN] {
            emit_text_2d(
                &mut skipped,
                &Text2DCmd { x: 10.0, y: 20.0, text: "ABC".into(), color: [1.0; 4], scale: bad_scale },
                800.0,
                600.0,
            );
        }
        assert!(skipped.is_empty());

        // 验证 '\n' 换行后第二行 Y 偏移严格增加 10 * scale，且非 ASCII 字符不 panic
        let scale = 2.0;
        let vw = 800.0;
        let vh = 600.0;
        let mut verts = Vec::new();
        emit_text_2d(
            &mut verts,
            &Text2DCmd {
                x: 40.0,
                y: 50.0,
                text: "A\nB中".into(),
                color: [0.9, 0.8, 0.7, 1.0],
                scale,
            },
            vw,
            vh,
        );
        // 3 个可见字符：'A', 'B', '中' -> 3 * 6 = 18 顶点
        assert_eq!(verts.len(), 18);

        // emit_rect_2d 的第 4 个顶点 (索引 3, 实际是 v3_v = top-left) 对应 (x0, y0)
        // 顶点序列为 [v0(BL), v1(BR), v2(TR), v0(BL), v2(TR), v3(TL)]
        let ndc_y_to_px = |ndc_y: f32| (1.0 - ndc_y) * 0.5 * vh;
        let ndc_x_to_px = |ndc_x: f32| (ndc_x + 1.0) * 0.5 * vw;

        let line1_top_y = ndc_y_to_px(verts[5].pos[1]); // 'A' TL
        let line2_top_y = ndc_y_to_px(verts[6 + 5].pos[1]); // 'B' TL
        let cjk_left_x = ndc_x_to_px(verts[12 + 5].pos[0]); // '中' TL
        assert!((line1_top_y - 50.0).abs() < 1e-4);
        assert!((line2_top_y - (50.0 + 10.0 * scale)).abs() < 1e-4);
        assert!((cjk_left_x - (40.0 + 8.0 * scale)).abs() < 1e-4);
        assert_eq!(verts[12 + 5].uv, [font8x8::glyph_uv('中')[0], font8x8::glyph_uv('中')[1]]);
    }

    #[test]
    fn texture_paths_stay_inside_the_asset_root() {
        let base = std::env::temp_dir().join(format!("faux-wgpu-assets-{}", std::process::id()));
        let (root, outside) = (base.join("assets"), base.join("outside"));
        fs::create_dir_all(root.join("sub")).unwrap();
        fs::create_dir_all(&outside).unwrap();
        for file in [root.join("inside.png"), root.join("sub/inner.png"), outside.join("secret.png")] {
            fs::write(file, b"png").unwrap();
        }
        let canonical = root.canonicalize().unwrap();
        assert_eq!(asset_path(&root, "inside.png"), Ok(canonical.join("inside.png")));
        assert_eq!(asset_path(&root, "./sub/inner.png"), Ok(canonical.join("sub/inner.png")));

        let absolute = root.join("inside.png").display().to_string();
        for path in ["/etc/hosts", absolute.as_str(), "../outside/secret.png", "sub/../inside.png", "../../x.png"] {
            let reason = asset_path(&root, path).unwrap_err();
            assert!(reason.starts_with("拒绝"), "{path}: {reason}");
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(outside.join("secret.png"), root.join("link.png")).unwrap();
            std::os::unix::fs::symlink(&outside, root.join("linkdir")).unwrap();
            for path in ["link.png", "linkdir/secret.png"] {
                assert_eq!(asset_path(&root, path), Err("拒绝：经符号链接指到了资源根目录之外".into()), "{path}");
            }
        }
        assert!(!asset_path(&root, "missing.png").unwrap_err().starts_with("拒绝"));
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn interleaved_2d_rects_and_texts_preserve_submission_order() {
        let bg_color = [0.1, 0.2, 0.3, 1.0];
        let low_color = [0.9, 0.9, 0.1, 1.0];
        let modal_color = [0.0, 0.0, 0.0, 0.8];
        let top_color = [1.0, 1.0, 1.0, 1.0];

        let mut frame = FrameCommands::default();
        frame.push_rect_2d(Rect2DCmd {
            x: 0.0,
            y: 0.0,
            w: 800.0,
            h: 600.0,
            color: bg_color,
            tex: -1,
            uv: [0.0, 0.0, 1.0, 1.0],
        });
        frame.push_text_2d(Text2DCmd {
            x: 20.0,
            y: 20.0,
            text: "LOW".into(),
            color: low_color,
            scale: 2.0,
        });
        frame.push_rect_2d(Rect2DCmd {
            x: 100.0,
            y: 100.0,
            w: 600.0,
            h: 400.0,
            color: modal_color,
            tex: -1,
            uv: [0.0, 0.0, 1.0, 1.0],
        });
        frame.push_text_2d(Text2DCmd {
            x: 140.0,
            y: 140.0,
            text: "TOP".into(),
            color: top_color,
            scale: 2.0,
        });

        let batches = build_2d_batches(&frame, 800.0, 600.0);
        assert_eq!(batches.len(), 4, "交错提交的 4 条 2D 命令必须生成 4 个严格有序批次");

        assert_eq!(batches[0].0, -1);
        assert_eq!(batches[0].1.len(), 6);
        assert_eq!(batches[0].1[0].color, bg_color);

        assert_eq!(batches[1].0, BUILTIN_FONT_SLOT);
        assert_eq!(batches[1].1.len(), 3 * 6);
        assert_eq!(batches[1].1[0].color, low_color);

        assert_eq!(batches[2].0, -1);
        assert_eq!(batches[2].1.len(), 6);
        assert_eq!(batches[2].1[0].color, modal_color);

        assert_eq!(batches[3].0, BUILTIN_FONT_SLOT);
        assert_eq!(batches[3].1.len(), 3 * 6);
        assert_eq!(batches[3].1[0].color, top_color);

        // 相邻相同贴图槽位（含空文本不打断合批）自动合并
        let mut merged = FrameCommands::default();
        merged.push_rect_2d(Rect2DCmd {
            x: 0.0,
            y: 0.0,
            w: 10.0,
            h: 10.0,
            color: bg_color,
            tex: -1,
            uv: [0.0, 0.0, 1.0, 1.0],
        });
        merged.push_text_2d(Text2DCmd {
            x: 0.0,
            y: 0.0,
            text: "   ".into(),
            color: low_color,
            scale: 2.0,
        });
        merged.push_rect_2d(Rect2DCmd {
            x: 20.0,
            y: 0.0,
            w: 10.0,
            h: 10.0,
            color: modal_color,
            tex: -1,
            uv: [0.0, 0.0, 1.0, 1.0],
        });
        merged.push_rect_2d(Rect2DCmd {
            x: 30.0,
            y: 0.0,
            w: 10.0,
            h: 10.0,
            color: top_color,
            tex: 3,
            uv: [0.0, 0.0, 1.0, 1.0],
        });
        merged.push_text_2d(Text2DCmd {
            x: 10.0,
            y: 10.0,
            text: "A".into(),
            color: low_color,
            scale: 1.0,
        });
        merged.push_text_2d(Text2DCmd {
            x: 20.0,
            y: 10.0,
            text: "B".into(),
            color: top_color,
            scale: 1.0,
        });
        let merged_batches = build_2d_batches(&merged, 800.0, 600.0);
        assert_eq!(merged_batches.len(), 3);
        assert_eq!((merged_batches[0].0, merged_batches[0].1.len()), (-1, 12));
        assert_eq!((merged_batches[1].0, merged_batches[1].1.len()), (3, 6));
        assert_eq!((merged_batches[2].0, merged_batches[2].1.len()), (BUILTIN_FONT_SLOT, 12));

        // 兼容回退：直接填 rects_2d / texts_2d 而 draw_2d 为空时先矩形后文本
        let mut legacy = FrameCommands::default();
        legacy.rects_2d.push(Rect2DCmd {
            x: 0.0,
            y: 0.0,
            w: 10.0,
            h: 10.0,
            color: bg_color,
            tex: -1,
            uv: [0.0, 0.0, 1.0, 1.0],
        });
        legacy.texts_2d.push(Text2DCmd {
            x: 0.0,
            y: 0.0,
            text: "OK".into(),
            color: top_color,
            scale: 1.0,
        });
        let legacy_batches = build_2d_batches(&legacy, 800.0, 600.0);
        assert_eq!(legacy_batches.len(), 2);
        assert_eq!((legacy_batches[0].0, legacy_batches[0].1.len()), (-1, 6));
        assert_eq!((legacy_batches[1].0, legacy_batches[1].1.len()), (BUILTIN_FONT_SLOT, 12));
    }

    #[test]
    fn static_mesh_baking_matches_direct_draw_box_for_opaque_and_translucent() {
        let static_boxes = vec![
            BoxCmd {
                pos: [0.0, 0.0, -5.0],
                size: [1.0, 1.0, 1.0],
                rot: [0.0, 0.0, 0.0],
                color: [0.8, 0.9, 0.7, 1.0],
                tex_top: 2,
                tex_side: 1,
                tex_bottom: 3,
                face_mask: 0x3F,
            },
            BoxCmd {
                pos: [3.0, 1.0, -10.0],
                size: [2.0, 1.0, 1.0],
                rot: [0.1, 0.4, -0.2],
                color: [0.5, 0.6, 0.7, 1.0],
                tex_top: 1,
                tex_side: 2,
                tex_bottom: 1,
                face_mask: 0x15,
            },
            // 静态半透明水块（较远）
            BoxCmd {
                pos: [0.0, 0.0, -12.0],
                size: [1.0, 1.0, 1.0],
                rot: [0.0, 0.0, 0.0],
                color: [0.2, 0.5, 0.95, 0.6],
                tex_top: 5,
                tex_side: 5,
                tex_bottom: 5,
                face_mask: 0x05,
            },
            // 静态半透明玻璃（较近）
            BoxCmd {
                pos: [0.0, 0.0, -4.0],
                size: [1.0, 1.0, 1.0],
                rot: [0.0, 0.0, 0.0],
                color: [0.9, 0.95, 1.0, 0.5],
                tex_top: 6,
                tex_side: 6,
                tex_bottom: 6,
                face_mask: 0x04,
            },
        ];
        let dynamic_boxes = vec![
            BoxCmd {
                pos: [1.0, 2.0, -3.0],
                size: [0.5, 0.5, 0.5],
                rot: [0.0, 0.0, 0.0],
                color: [1.0, 0.8, 0.2, 1.0],
                tex_top: 2,
                tex_side: 2,
                tex_bottom: 2,
                face_mask: 0x3F,
            },
            // 动态半透明粒子（介于两个静态半透明方块之间）
            BoxCmd {
                pos: [0.0, 0.0, -8.0],
                size: [0.8, 0.8, 0.8],
                rot: [0.0, 0.3, 0.0],
                color: [1.0, 0.4, 0.4, 0.4],
                tex_top: 7,
                tex_side: 7,
                tex_bottom: 7,
                face_mask: 0x04,
            },
        ];

        // 1. 直接绘制对照：所有盒体一次烘焙
        let mut all_boxes = static_boxes.clone();
        all_boxes.extend_from_slice(&dynamic_boxes);
        let direct = bake_boxes(&all_boxes);

        // 2. 静态网格 + 动态盒拆分烘焙
        let static_baked = bake_boxes(&static_boxes);
        let dyn_baked = bake_boxes(&dynamic_boxes);

        // 验证静态网格不透明批次按 slot 严格升序
        let static_slots: Vec<i32> = static_baked.opaque_batches.iter().map(|(s, _)| *s).collect();
        let mut sorted_slots = static_slots.clone();
        sorted_slots.sort();
        assert_eq!(static_slots, sorted_slots);

        // 合并静态与动态不透明批次，验证每个槽位的顶点列表与直接 draw_box 完全一致
        let mut merged_opaque: HashMap<i32, Vec<Vertex3D>> = HashMap::new();
        for (slot, verts) in &static_baked.opaque_batches {
            merged_opaque.entry(*slot).or_default().extend_from_slice(verts);
        }
        for (slot, verts) in &dyn_baked.opaque_batches {
            merged_opaque.entry(*slot).or_default().extend_from_slice(verts);
        }
        let mut merged_opaque_vec: Vec<(i32, Vec<Vertex3D>)> = merged_opaque.into_iter().collect();
        merged_opaque_vec.sort_by_key(|(s, _)| *s);
        assert_eq!(merged_opaque_vec, direct.opaque_batches);

        // 合并静态与动态半透明面并按相机距离由远到近排序，验证与直接 draw_box 排序合批逐顶点一致
        let eye = [0.0, 0.0, 0.0];
        let mut direct_refs: Vec<(f32, &TranslucentFace)> = direct
            .translucent_faces
            .iter()
            .map(|f| (f.dist_sq_to(eye), f))
            .collect();
        direct_refs.sort_by(|a, b| b.0.total_cmp(&a.0));
        let direct_t_batches = build_translucent_batches(&direct_refs);

        let mut split_refs: Vec<(f32, &TranslucentFace)> = static_baked
            .translucent_faces
            .iter()
            .chain(dyn_baked.translucent_faces.iter())
            .map(|f| (f.dist_sq_to(eye), f))
            .collect();
        split_refs.sort_by(|a, b| b.0.total_cmp(&a.0));
        let split_t_batches = build_translucent_batches(&split_refs);

        assert_eq!(split_t_batches, direct_t_batches);
        // 距离顺序：z=-12 (slot 5) -> z=-8 (slot 7) -> z=-4 (slot 6)
        let t_slots: Vec<i32> = split_t_batches.iter().map(|(s, _)| *s).collect();
        assert_eq!(t_slots, vec![5, 7, 6]);
    }
}
