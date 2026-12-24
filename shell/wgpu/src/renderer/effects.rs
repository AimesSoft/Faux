use super::pipes::Layouts;
use wgpu::*;

pub(super) const HDR: TextureFormat = TextureFormat::Rgba16Float;
pub(super) const DEPTH: TextureFormat = TextureFormat::Depth32Float;

pub(super) struct Effects {
    extract: RenderPipeline,
    /// 从带权重的画面里取亮部。
    extract_look: RenderPipeline,
    spread: RenderPipeline,
    grade: RenderPipeline,
    params: Buffer,
    pub targets: Targets,
}

pub(super) struct Targets {
    pub hdr: TextureView,
    pub depth: TextureView,
    /// 程序画风的多重采样颜色与深度，画完就地解析进 `hdr`。
    pub samples: Option<[TextureView; 2]>,
    pub shadow: TextureView,
    /// 人物近处那一级阴影，只有程序画风用。
    pub near: TextureView,
    pub sample: BindGroup,
    pub width: u32,
    pub height: u32,
    bloom: TextureView,
    extract: BindGroup,
    /// 摊开后的泛光，以及取原始亮部的绑定。
    glow: TextureView,
    spread: BindGroup,
    grade: BindGroup,
    /// 程序调色用的画面与泛光。
    look: BindGroup,
    pub key: Key,
}

/// 宽、高、质量档，以及是不是程序画风。
pub(super) type Key = (u32, u32, i32, bool);

/// 程序画风的主画面每个像素几个采样点。
pub(super) const SAMPLES: u32 = 4;

/// 只在一遍绘制内部使用的附件。苹果 GPU 上它只活在片上内存里，不占显存也不走带宽。
pub(super) fn scratch(device: &Device, width: u32, height: u32, format: TextureFormat, samples: u32) -> TextureView {
    let desc = TextureDescriptor {
        label: Some("scratch"),
        format,
        size: Extent3d { width, height, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: samples,
        dimension: TextureDimension::D2,
        usage: TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    };
    #[cfg(target_vendor = "apple")]
    if let Some(texture) = memoryless(device, &desc) {
        return texture.create_view(&Default::default());
    }
    device.create_texture(&desc).create_view(&Default::default())
}

#[cfg(target_vendor = "apple")]
fn memoryless(device: &Device, desc: &TextureDescriptor) -> Option<Texture> {
    use hal::api::Metal;
    use metal::{MTLGPUFamily, MTLPixelFormat, MTLStorageMode, MTLTextureType, MTLTextureUsage};
    let format = match desc.format {
        HDR => MTLPixelFormat::RGBA16Float,
        DEPTH => MTLPixelFormat::Depth32Float,
        _ => return None,
    };
    let kind = if desc.sample_count > 1 { MTLTextureType::D2Multisample } else { MTLTextureType::D2 };
    let Extent3d { width, height, .. } = desc.size;
    let make = |device: Option<&hal::metal::Device>| {
        let raw = device?.raw_device().lock();
        // 英特尔 Mac 与模拟器没有片上内存。
        if cfg!(target_abi = "sim") || !raw.supports_family(MTLGPUFamily::Apple1) {
            return None;
        }
        let info = metal::TextureDescriptor::new();
        info.set_texture_type(kind);
        info.set_pixel_format(format);
        info.set_width(width as u64);
        info.set_height(height as u64);
        info.set_sample_count(desc.sample_count as u64);
        info.set_storage_mode(MTLStorageMode::Memoryless);
        info.set_usage(MTLTextureUsage::RenderTarget);
        Some(raw.new_texture(&info))
    };
    // 安全性：贴图由同一个设备按 `desc` 建成；每一遍都先清除再绘制，不会读到旧内容。
    unsafe {
        let raw = device.as_hal::<Metal, _, _>(make)?;
        let size = hal::CopyExtent { width, height, depth: 1 };
        let texture = hal::metal::Device::texture_from_raw(raw, desc.format, kind, 1, 1, size);
        Some(device.create_texture_from_hal::<Metal>(texture, desc))
    }
}

pub(super) fn texture(device: &Device, width: u32, height: u32, format: TextureFormat) -> TextureView {
    device
        .create_texture(&TextureDescriptor {
            label: Some("scene_target"),
            format,
            size: Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D2,
            usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        })
        .create_view(&Default::default())
}

pub(super) fn shadow_layout(device: &Device) -> BindGroupLayout {
    device.create_bind_group_layout(&BindGroupLayoutDescriptor {
        label: Some("shadow"),
        entries: &[
            BindGroupLayoutEntry {
                binding: 0,
                visibility: ShaderStages::FRAGMENT,
                ty: BindingType::Texture {
                    sample_type: TextureSampleType::Depth,
                    view_dimension: TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            BindGroupLayoutEntry {
                binding: 1,
                visibility: ShaderStages::FRAGMENT,
                ty: BindingType::Sampler(SamplerBindingType::Comparison),
                count: None,
            },
            BindGroupLayoutEntry {
                binding: 2,
                visibility: ShaderStages::FRAGMENT,
                ty: BindingType::Texture {
                    sample_type: TextureSampleType::Depth,
                    view_dimension: TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
        ],
    })
}

pub(super) fn bind(device: &Device, layout: &BindGroupLayout, resources: &[BindingResource]) -> BindGroup {
    device.create_bind_group(&BindGroupDescriptor {
        label: None,
        layout,
        entries: &resources
            .iter()
            .enumerate()
            .map(|(i, r)| BindGroupEntry {
                binding: i as u32,
                resource: r.clone(),
            })
            .collect::<Vec<_>>(),
    })
}

impl Targets {
    fn new(
        device: &Device,
        layouts: &Layouts,
        extract: &RenderPipeline,
        grade: &RenderPipeline,
        params: &Buffer,
        key: Key,
    ) -> Self {
        use BindingResource::{Sampler, TextureView as Tex};
        let (w, h, q, look) = key;
        let scale = match q {
            0 => 0.60,
            1 => 0.78,
            _ => 1.0,
        };
        let width = ((w as f32 * scale) as u32).max(1);
        let height = ((h as f32 * scale) as u32).max(1);
        let hdr = texture(device, width, height, HDR);
        // 程序画风不读深度，只留一个占位。
        let depth = if look { texture(device, 1, 1, DEPTH) } else { texture(device, width, height, DEPTH) };
        let samples = look.then(|| [HDR, DEPTH].map(|format| scratch(device, width, height, format, SAMPLES)));
        let small = if look { [(width / 6).max(1), (height / 6).max(1)] } else { [1, 1] };
        let bloom = texture(device, (width / 6).max(1), (height / 6).max(1), HDR);
        let glow = texture(device, small[0], small[1], HDR);
        let side = shadow_side(q);
        let shadow = texture(device, side, side, DEPTH);
        let near = if look { texture(device, side, side, DEPTH) } else { texture(device, 1, 1, DEPTH) };
        let linear = SamplerDescriptor {
            min_filter: FilterMode::Linear,
            mag_filter: FilterMode::Linear,
            ..Default::default()
        };
        let sampler = device.create_sampler(&linear);
        let compare = device.create_sampler(&SamplerDescriptor {
            compare: Some(CompareFunction::LessEqual),
            ..linear
        });
        let sample = bind(device, &layouts.shadow, &[Tex(&shadow), Sampler(&compare), Tex(&near)]);
        let spread = bind(device, &extract.get_bind_group_layout(0), &[Tex(&bloom), Sampler(&sampler)]);
        let extract = bind(
            device,
            &extract.get_bind_group_layout(0),
            &[Tex(&hdr), Sampler(&sampler)],
        );
        let grade = bind(
            device,
            &grade.get_bind_group_layout(0),
            &[
                Tex(&hdr),
                Sampler(&sampler),
                Tex(&bloom),
                Tex(&depth),
                params.as_entire_binding(),
            ],
        );
        let look = bind(device, &layouts.grade, &[Tex(&hdr), Sampler(&sampler), Tex(&glow)]);
        Self {
            key,
            look,
            width,
            height,
            hdr,
            depth,
            samples,
            shadow,
            near,
            sample,
            bloom,
            extract,
            glow,
            spread,
            grade,
        }
    }
}

pub(super) fn fullscreen(
    d: &Device,
    module: &ShaderModule,
    vs: &str,
    fs: &str,
    format: TextureFormat,
    layout: Option<&PipelineLayout>,
) -> RenderPipeline {
    d.create_render_pipeline(&RenderPipelineDescriptor {
        label: Some(fs),
        layout,
        vertex: VertexState {
            module,
            entry_point: Some(vs),
            compilation_options: Default::default(),
            buffers: &[],
        },
        fragment: Some(FragmentState {
            module,
            entry_point: Some(fs),
            compilation_options: Default::default(),
            targets: &[Some(format.into())],
        }),
        primitive: Default::default(),
        multisample: Default::default(),
        depth_stencil: None,
        multiview: None,
        cache: None,
    })
}

impl Effects {
    pub fn new(device: &Device, layouts: &Layouts, key: Key) -> Self {
        let params = device.create_buffer(&BufferDescriptor {
            label: None,
            size: 16,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let module = super::shader::compile(device, "grade", include_str!("../grade.wgsl"));
        let extract = fullscreen(device, &module, "vs_main", "fs_bright", HDR, None);
        let same = device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("bright"),
            bind_group_layouts: &[&extract.get_bind_group_layout(0)],
            push_constant_ranges: &[],
        });
        let extract_look = fullscreen(device, &module, "vs_main", "fs_bright_look", HDR, Some(&same));
        let spread = fullscreen(device, &module, "vs_main", "fs_spread", HDR, Some(&same));
        let grade = fullscreen(
            device,
            &module,
            "vs_main",
            "fs_grade",
            TextureFormat::Rgba8Unorm,
            None,
        );
        let targets = Targets::new(device, layouts, &extract, &grade, &params, key);
        Self {
            extract,
            extract_look,
            spread,
            grade,
            params,
            targets,
        }
    }
    pub fn prepare(&mut self, d: &Device, layouts: &Layouts, key: Key) {
        if self.targets.key != key {
            self.targets = Targets::new(d, layouts, &self.extract, &self.grade, &self.params, key);
        }
    }
    pub fn finish(
        &self,
        enc: &mut CommandEncoder,
        q: &Queue,
        dest: &TextureView,
        settings: [f32; 4],
        clock: Option<&super::clock::Clock>,
        look: Option<(&RenderPipeline, [&BindGroup; 2])>,
    ) {
        q.write_buffer(&self.params, 0, bytemuck::bytes_of(&settings));
        let mut draw = |name, view: &TextureView, pipeline: &RenderPipeline, groups: &[&BindGroup]| {
            let mut pass = enc.begin_render_pass(&RenderPassDescriptor {
                label: Some("grade"),
                color_attachments: &[Some(RenderPassColorAttachment {
                    view,
                    resolve_target: None,
                    ops: Operations {
                        load: LoadOp::Clear(Color::BLACK),
                        store: StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: clock.and_then(|clock| clock.stamp(name)),
                occlusion_query_set: None,
            });
            pass.set_pipeline(pipeline);
            for (i, group) in groups.iter().enumerate() {
                pass.set_bind_group(i as u32, *group, &[]);
            }
            pass.draw(0..3, 0..1);
        };
        let targets = &self.targets;
        if settings[1] > 0.5 && (look.is_none() || settings[3] > 0.) {
            let extract = if look.is_some() { &self.extract_look } else { &self.extract };
            draw("bloom", &targets.bloom, extract, &[&targets.extract]);
            if look.is_some() {
                draw("glow", &targets.glow, &self.spread, &[&targets.spread]);
            }
        }
        match look {
            None => draw("grade", dest, &self.grade, &[&targets.grade]),
            Some((pipeline, [frame, mirror])) => {
                draw("grade", dest, pipeline, &[frame, &targets.look, &targets.sample, mirror])
            }
        }
    }
}

/// 阴影图的边长。
fn shadow_side(quality: i32) -> u32 {
    match quality {
        1 => 1024,
        2 => 2048,
        _ => 1,
    }
}

/// 以 `center` 为中心、半径 `r` 的日光正交投影，按贴图格子对齐，移动时边缘不闪。
pub(super) fn sun_matrix(center: [f32; 3], r: f32, l: [f32; 3], quality: i32) -> [[f32; 4]; 4] {
    let size = shadow_side(quality).max(1024) as f32;
    let x = if l[2].abs() + l[0].abs() < 0.0001 {
        [1., 0., 0.]
    } else {
        super::normalize3([l[2], 0., -l[0]])
    };
    let y = [l[1] * x[2], l[2] * x[0] - l[0] * x[2], -l[1] * x[0]];
    let dot = |v: [f32; 3]| (0..3).map(|i| v[i] * center[i]).sum::<f32>();
    let snap = |t: f32| (t * size / (2. * r)).round() * 2. / size;
    let col = |i: usize| [x[i] / r, y[i] / r, -l[i] / 180., 0.];
    [
        col(0),
        col(1),
        col(2),
        [-snap(dot(x)), -snap(dot(y)), 0.5 + dot(l) / 180., 1.],
    ]
}

/// 相机前方的大范围阴影，更远处由雾平滑接管。
pub(super) fn wide_sun(eye: [f32; 3], forward: [f32; 3], l: [f32; 3], quality: i32) -> [[f32; 4]; 4] {
    let r = if quality == 2 { 46. } else { 30. };
    sun_matrix([0, 1, 2].map(|i| eye[i] + forward[i] * r * 0.42), r, l, quality)
}

/// 近处那一级一格贴图多大。
pub(super) fn texel(r: f32, quality: i32) -> f32 {
    2. * r / shadow_side(quality) as f32
}
