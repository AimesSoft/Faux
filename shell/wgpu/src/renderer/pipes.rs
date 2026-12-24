//! 三维场景的管线。内置画风与程序画风各有一套，用到哪条才编译哪条。
use super::effects::{DEPTH, HDR};
use super::*;
use std::sync::{Arc, OnceLock};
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
    Sky,
    Wire,
    ShadowBox,
    ShadowChunk,
    ShadowSurface,
    ShadowSkinned,
}
use Pipe::*;

const ALL: [Pipe; 19] = [
    Box, BoxClear, Chunk, ChunkClear, Surface, SurfaceClear, Skinned, SkinnedClear, Strip,
    StripClear, Spark, Line, SkinnedLine, Sky, Wire, ShadowBox,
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
    /// 前一半给主画面与阴影，后一半给倒影。
    cells: [OnceLock<RenderPipeline>; ALL.len() * 2],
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
    pub fn look(device: &Device, layouts: &Layouts, wgsl: &str) -> Result<Arc<Self>, String> {
        let uses = |word: &str| wgsl.contains(word);
        let shadow = uses("shadow");
        let mut text = format!("{wgsl}\n{LOOK}{GEOMETRY}\nconst FAUX_SHADOW: bool = {shadow};\n");
        if !uses("fn look_outline") {
            text += "fn look_outline(s: Surface) -> vec4<f32> { return vec4<f32>(s.color, s.alpha); }\n";
        }
        // 文本本身不通过时不必再拿它去建管线。
        let mut pipes = checked(device, || Self::new(device, layouts, text, Some((uses("reflection"), shadow))))?;
        // 这几条合起来用到了程序的全部函数，它们建得成，其余的只是换个顶点来源。
        checked(device, || [Surface, Line, Sky].map(|pipe| _ = pipes.get(pipe, false)))?;
        pipes.grade = Some(checked(device, || pipes.screen(layouts))?);
        // 其余的在后台编好，免得第一道刀光出现时卡一下；画面先用到哪条就等哪条。
        let pipes = Arc::new(pipes);
        let rest = pipes.clone();
        std::thread::spawn(move || rest.warm());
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
            cells: std::array::from_fn(|_| OnceLock::new()),
            grade: None,
            mirror: look.is_some_and(|(mirror, _)| mirror),
            shadow: look.is_none_or(|(_, shadow)| shadow),
        }
    }

    fn warm(&self) {
        for pipe in ALL {
            let shadow = matches!(pipe, ShadowBox | ShadowChunk | ShadowSurface | ShadowSkinned);
            if !shadow || self.shadow {
                self.get(pipe, false);
            }
            if !shadow && self.mirror {
                self.get(pipe, true);
            }
        }
    }

    pub fn is_look(&self) -> bool {
        self.look
    }

    /// 倒影那一遍不做多重采样，正反面也与主画面相反。
    pub fn get(&self, pipe: Pipe, mirrored: bool) -> &RenderPipeline {
        let i = pipe as usize + if mirrored { ALL.len() } else { 0 };
        self.cells[i].get_or_init(|| self.build(pipe, mirrored))
    }

    fn build(&self, pipe: Pipe, mirrored: bool) -> RenderPipeline {
        let look = self.look;
        let shadow = matches!(pipe, ShadowBox | ShadowChunk | ShadowSurface | ShadowSkinned);
        let clear = matches!(pipe, BoxClear | ChunkClear | SurfaceClear | SkinnedClear | StripClear | Spark | Wire);
        let weighted = look && !mirrored && !shadow;
        let vertex = match pipe {
            Box | BoxClear | ShadowBox if look => "faux_vs_box",
            Box | BoxClear | ShadowBox => "vs_main",
            Chunk | ChunkClear | ShadowChunk if look => "faux_vs_chunk",
            Chunk | ChunkClear | ShadowChunk => "vs_chunk",
            Surface | SurfaceClear | ShadowSurface => "faux_vs_surface",
            Skinned | SkinnedClear | ShadowSkinned => "faux_vs_skinned",
            Line => "faux_vs_surface_line",
            SkinnedLine => "faux_vs_skinned_line",
            Strip | StripClear => "faux_vs_strip",
            Spark => "faux_vs_spark",
            Wire => "faux_vs_wire",
            Sky if look => "faux_vs_sky",
            Sky => "vs_sky",
        };
        let fragment = match pipe {
            Sky if look => "faux_sky",
            Sky => "fs_sky",
            Line | SkinnedLine => "faux_line",
            Wire => "faux_wire",
            Spark if !look => "faux_spark",
            Strip | StripClear if !look => "faux_strip",
            Box if look => "faux_solid_box",
            Box | BoxClear | Chunk | ChunkClear if !look => "fs_main",
            _ if clear && look => "faux_clear",
            _ => "faux_solid",
        };
        let buffers: &[VertexBufferLayout] = match pipe {
            Box | BoxClear | ShadowBox => &[BOX_LAYOUT],
            Chunk | ChunkClear | ShadowChunk => &[chunk::LAYOUT],
            Surface | SurfaceClear | ShadowSurface | Line => &[world::VERTEX, world::PLACE],
            Skinned | SkinnedClear | ShadowSkinned | SkinnedLine => {
                &[world::VERTEX, world::PLACE, world::SKIN]
            }
            Strip | StripClear => &[world::STRIP],
            Spark => &[world::SPARK],
            Wire => &[WIRE_LAYOUT],
            Sky => &[],
        };
        let cull_mode = match pipe {
            Line | SkinnedLine => Some(if mirrored { Face::Back } else { Face::Front }),
            Box if !look => Some(Face::Back),
            _ => None,
        };
        // 程序画风的不透明面不混合，移动端 GPU 可以整块剔除被挡住的像素。
        let blend = match (look, pipe) {
            // 描边带着权重一起叠加：深色的线权重都接近一，直接当成一。
            (_, Line | SkinnedLine) => Some(BlendState::PREMULTIPLIED_ALPHA_BLENDING),
            // 权重留用底下那一层的，叠上去的颜色按它折算，混合结果与不带权重时相同。
            (true, _) if clear && weighted => Some(BlendState {
                color: BlendComponent {
                    src_factor: BlendFactor::DstAlpha,
                    dst_factor: BlendFactor::OneMinusSrcAlpha,
                    operation: BlendOperation::Add,
                },
                alpha: BlendComponent {
                    src_factor: BlendFactor::Zero,
                    dst_factor: BlendFactor::One,
                    operation: BlendOperation::Add,
                },
            }),
            (true, _) if clear => Some(BlendState::PREMULTIPLIED_ALPHA_BLENDING),
            (true, _) | (false, Sky) => None,
            (false, _) => Some(BlendState::ALPHA_BLENDING),
        };
        self.device.create_render_pipeline(&RenderPipelineDescriptor {
            label: Some(vertex),
            layout: Some(if shadow || pipe == Wire || (pipe == Sky && !look) { &self.depth } else { &self.scene }),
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
                topology: match pipe {
                    Spark => PrimitiveTopology::TriangleStrip,
                    Wire => PrimitiveTopology::LineList,
                    _ => PrimitiveTopology::TriangleList,
                },
                cull_mode,
                ..Default::default()
            },
            depth_stencil: Some(DepthStencilState {
                format: DEPTH,
                depth_write_enabled: !clear && pipe != Sky,
                depth_compare: if matches!(pipe, Sky | Wire) { CompareFunction::LessEqual } else { CompareFunction::Less },
                stencil: Default::default(),
                bias: if shadow { DepthBiasState { constant: 2, slope_scale: 1.5, clamp: 0. } } else { Default::default() },
            }),
            multisample: MultisampleState { count: if weighted { effects::SAMPLES } else { 1 }, ..Default::default() },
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
