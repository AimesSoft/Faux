//! 三维场景的管线。内置画风与程序画风各有一套，用到哪条才编译哪条。
use super::effects::{DEPTH, HDR};
use super::*;
use std::sync::OnceLock;
use wgpu::*;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Pipe {
    Box,
    BoxClear,
    Chunk,
    ChunkClear,
    Surface,
    SurfaceClear,
    Skinned,
    SkinnedClear,
    Strip,
    StripClear,
    Spark,
    Line,
    SkinnedLine,
    /// 倒影里正反面对调，外壳留另一侧。
    MirrorLine,
    MirrorSkinnedLine,
    Sky,
    ShadowBox,
    ShadowChunk,
    ShadowSurface,
    ShadowSkinned,
}
use Pipe::*;

const ALL: [Pipe; 20] = [
    Box, BoxClear, Chunk, ChunkClear, Surface, SurfaceClear, Skinned, SkinnedClear, Strip,
    StripClear, Spark, Line, SkinnedLine, MirrorLine, MirrorSkinnedLine, Sky, ShadowBox,
    ShadowChunk, ShadowSurface, ShadowSkinned,
];

const GEOMETRY: &str = include_str!("../geometry.wgsl");
const BUILTIN: &str = include_str!("../scene.wgsl");
const LOOK: &str = include_str!("../look.wgsl");

pub(super) struct Layouts {
    /// 组 0：画面参数与骨骼。
    pub frame: BindGroupLayout,
    /// 组 1 与组 3：一张贴图。
    pub image: BindGroupLayout,
    pub shadow: BindGroupLayout,
    /// 程序调色的组 1：画面与泛光。
    pub grade: BindGroupLayout,
}

pub(super) struct Pipes {
    device: Device,
    module: ShaderModule,
    scene: PipelineLayout,
    depth: PipelineLayout,
    look: bool,
    cells: [OnceLock<RenderPipeline>; ALL.len()],
    pub grade: Option<RenderPipeline>,
    /// 程序的着色器有没有取倒影、取阴影。
    pub mirror: bool,
    pub shadow: bool,
}

fn checked<T>(device: &Device, make: impl FnOnce() -> T) -> Result<T, String> {
    device.push_error_scope(ErrorFilter::Validation);
    let made = make();
    match pollster::block_on(device.pop_error_scope()) {
        Some(error) => Err(error.to_string()),
        None => Ok(made),
    }
}

impl Pipes {
    pub fn builtin(device: &Device, layouts: &Layouts) -> Self {
        Self::new(device, layouts, format!("{BUILTIN}{GEOMETRY}"), None)
    }

    /// 编译程序的画风。程序文本放最前，报错里的行号就是它自己的行号。
    pub fn look(device: &Device, layouts: &Layouts, wgsl: &str) -> Result<Self, String> {
        let uses = |word: &str| wgsl.contains(word);
        let shadow = uses("shadow");
        let mut text = format!("{wgsl}\n{LOOK}{GEOMETRY}\nconst FAUX_SHADOW: bool = {shadow};\n");
        if !uses("fn look_outline") {
            text += "fn look_outline(s: Surface) -> vec4<f32> { return vec4<f32>(s.color, s.alpha); }\n";
        }
        // 文本本身不通过时不必再拿它去建管线。
        let mut pipes = checked(device, || Self::new(device, layouts, text, Some((uses("reflection"), shadow))))?;
        checked(device, || pipes.warm())?;
        pipes.grade = Some(checked(device, || pipes.screen(layouts))?);
        Ok(pipes)
    }

    fn new(device: &Device, layouts: &Layouts, text: String, look: Option<(bool, bool)>) -> Self {
        let module = device.create_shader_module(ShaderModuleDescriptor {
            label: Some("scene"),
            source: ShaderSource::Wgsl(text.into()),
        });
        let layout = |groups: &[&BindGroupLayout]| {
            device.create_pipeline_layout(&PipelineLayoutDescriptor {
                label: Some("scene"),
                bind_group_layouts: groups,
                push_constant_ranges: &[],
            })
        };
        let Layouts { frame, image, shadow, .. } = layouts;
        let groups = [frame, image, shadow, image];
        Self {
            device: device.clone(),
            module,
            scene: layout(&groups[..if look.is_some() { 4 } else { 3 }]),
            depth: layout(&[frame]),
            look: look.is_some(),
            cells: Default::default(),
            grade: None,
            mirror: look.is_some_and(|(mirror, _)| mirror),
            shadow: look.is_none_or(|(_, shadow)| shadow),
        }
    }

    /// 换画风时一次编好，免得第一道刀光出现时卡一下。
    fn warm(&self) {
        let next = std::sync::atomic::AtomicUsize::new(0);
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    while let Some(&pipe) = ALL.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
                        let unused = match pipe {
                            MirrorLine | MirrorSkinnedLine => !self.mirror,
                            ShadowBox | ShadowChunk | ShadowSurface | ShadowSkinned => !self.shadow,
                            _ => false,
                        };
                        if !unused {
                            self.get(pipe);
                        }
                    }
                });
            }
        });
    }

    pub fn is_look(&self) -> bool {
        self.look
    }

    pub fn get(&self, pipe: Pipe) -> &RenderPipeline {
        self.cells[pipe as usize].get_or_init(|| self.build(pipe))
    }

    fn build(&self, pipe: Pipe) -> RenderPipeline {
        let look = self.look;
        let shadow = matches!(pipe, ShadowBox | ShadowChunk | ShadowSurface | ShadowSkinned);
        let clear = matches!(pipe, BoxClear | ChunkClear | SurfaceClear | SkinnedClear | StripClear | Spark);
        let vertex = match pipe {
            Box | BoxClear | ShadowBox if look => "faux_vs_box",
            Box | BoxClear | ShadowBox => "vs_main",
            Chunk | ChunkClear | ShadowChunk if look => "faux_vs_chunk",
            Chunk | ChunkClear | ShadowChunk => "vs_chunk",
            Surface | SurfaceClear | ShadowSurface => "faux_vs_surface",
            Skinned | SkinnedClear | ShadowSkinned => "faux_vs_skinned",
            Line | MirrorLine => "faux_vs_surface_line",
            SkinnedLine | MirrorSkinnedLine => "faux_vs_skinned_line",
            Strip | StripClear => "faux_vs_strip",
            Spark => "faux_vs_spark",
            Sky if look => "faux_vs_sky",
            Sky => "vs_sky",
        };
        let fragment = match pipe {
            Sky if look => "faux_sky",
            Sky => "fs_sky",
            Line | SkinnedLine | MirrorLine | MirrorSkinnedLine => "faux_line",
            Spark => "faux_spark",
            Strip if look => "faux_strip_solid",
            Strip | StripClear => "faux_strip",
            Box if look => "faux_solid_box",
            Box | BoxClear | Chunk | ChunkClear if !look => "fs_main",
            _ if clear && look => "faux_clear",
            _ => "faux_solid",
        };
        let buffers: &[VertexBufferLayout] = match pipe {
            Box | BoxClear | ShadowBox => &[BOX_LAYOUT],
            Chunk | ChunkClear | ShadowChunk => &[chunk::LAYOUT],
            Surface | SurfaceClear | ShadowSurface | Line | MirrorLine => {
                &[world::VERTEX, world::PLACE]
            }
            Skinned | SkinnedClear | ShadowSkinned | SkinnedLine | MirrorSkinnedLine => {
                &[world::VERTEX, world::PLACE, world::SKIN]
            }
            Strip | StripClear => &[world::STRIP],
            Spark => &[world::SPARK],
            Sky => &[],
        };
        let cull_mode = match pipe {
            Line | SkinnedLine => Some(Face::Front),
            MirrorLine | MirrorSkinnedLine => Some(Face::Back),
            Box if !look => Some(Face::Back),
            _ => None,
        };
        // 程序画风的不透明面不混合，移动端 GPU 可以整块剔除被挡住的像素。
        let blend = match (look, pipe) {
            (true, _) if clear => Some(BlendState::PREMULTIPLIED_ALPHA_BLENDING),
            (true, _) | (false, Sky) => None,
            (false, _) => Some(BlendState::ALPHA_BLENDING),
        };
        self.device.create_render_pipeline(&RenderPipelineDescriptor {
            label: Some(vertex),
            layout: Some(if shadow || (pipe == Sky && !look) { &self.depth } else { &self.scene }),
            vertex: VertexState {
                module: &self.module,
                entry_point: Some(vertex),
                compilation_options: Default::default(),
                buffers,
            },
            fragment: (!shadow).then_some(FragmentState {
                module: &self.module,
                entry_point: Some(fragment),
                compilation_options: Default::default(),
                targets: &[Some(ColorTargetState { format: HDR, blend, write_mask: ColorWrites::ALL })],
            }),
            primitive: PrimitiveState {
                topology: if pipe == Spark { PrimitiveTopology::TriangleStrip } else { PrimitiveTopology::TriangleList },
                cull_mode,
                ..Default::default()
            },
            depth_stencil: Some(DepthStencilState {
                format: DEPTH,
                depth_write_enabled: !clear && pipe != Sky,
                depth_compare: if pipe == Sky { CompareFunction::LessEqual } else { CompareFunction::Less },
                stencil: Default::default(),
                bias: if shadow { DepthBiasState { constant: 2, slope_scale: 1.5, clamp: 0. } } else { Default::default() },
            }),
            multisample: Default::default(),
            multiview: None,
            cache: None,
        })
    }

    fn screen(&self, layouts: &Layouts) -> RenderPipeline {
        let layout = self.device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("look_grade"),
            bind_group_layouts: &[&layouts.frame, &layouts.grade, &layouts.shadow, &layouts.image],
            push_constant_ranges: &[],
        });
        effects::fullscreen(
            &self.device,
            &self.module,
            "faux_vs_screen",
            "faux_grade",
            TextureFormat::Rgba8Unorm,
            Some(&layout),
        )
    }
}
