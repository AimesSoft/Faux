use super::pipes::Layouts;
use wgpu::*;

pub(super) const HDR: TextureFormat = TextureFormat::Rgba16Float;
pub(super) const DEPTH: TextureFormat = TextureFormat::Depth32Float;

pub(super) struct Effects {
    extract: RenderPipeline,
    grade: RenderPipeline,
    params: Buffer,
    pub targets: Targets,
}

pub(super) struct Targets {
    pub hdr: TextureView,
    pub depth: TextureView,
    pub shadow: TextureView,
    pub sample: BindGroup,
    pub width: u32,
    pub height: u32,
    bloom: TextureView,
    extract: BindGroup,
    grade: BindGroup,
    /// 程序调色用的画面与泛光。
    look: BindGroup,
    pub key: (u32, u32, i32),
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
        key: (u32, u32, i32),
    ) -> Self {
        use BindingResource::{Sampler, TextureView as Tex};
        let (w, h, q) = key;
        let scale = match q {
            0 => 0.60,
            1 => 0.78,
            _ => 1.0,
        };
        let width = ((w as f32 * scale) as u32).max(1);
        let height = ((h as f32 * scale) as u32).max(1);
        let hdr = texture(device, width, height, HDR);
        let depth = texture(device, width, height, DEPTH);
        let bloom = texture(device, (width / 6).max(1), (height / 6).max(1), HDR);
        let side = match q {
            1 => 1024,
            2 => 2048,
            _ => 1,
        };
        let shadow = texture(device, side, side, DEPTH);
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
        let sample = bind(device, &layouts.shadow, &[Tex(&shadow), Sampler(&compare)]);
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
        let look = bind(device, &layouts.grade, &[Tex(&hdr), Sampler(&sampler), Tex(&bloom)]);
        Self {
            key,
            look,
            width,
            height,
            hdr,
            depth,
            shadow,
            sample,
            bloom,
            extract,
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
    pub fn new(device: &Device, layouts: &Layouts, key: (u32, u32, i32)) -> Self {
        let params = device.create_buffer(&BufferDescriptor {
            label: None,
            size: 16,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let module = device.create_shader_module(ShaderModuleDescriptor {
            label: Some("grade"),
            source: ShaderSource::Wgsl(include_str!("../grade.wgsl").into()),
        });
        let extract = fullscreen(device, &module, "vs_main", "fs_bright", HDR, None);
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
            grade,
            params,
            targets,
        }
    }
    pub fn prepare(&mut self, d: &Device, layouts: &Layouts, key: (u32, u32, i32)) {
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
        look: Option<(&RenderPipeline, [&BindGroup; 2])>,
    ) {
        q.write_buffer(&self.params, 0, bytemuck::bytes_of(&settings));
        let mut draw = |view: &TextureView, pipeline: &RenderPipeline, groups: &[&BindGroup]| {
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
                timestamp_writes: None,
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
            draw(&targets.bloom, &self.extract, &[&targets.extract]);
        }
        match look {
            None => draw(dest, &self.grade, &[&targets.grade]),
            Some((pipeline, [frame, mirror])) => {
                draw(dest, pipeline, &[frame, &targets.look, &targets.sample, mirror])
            }
        }
    }
}

// 相机前方的近景使用稳定正交投影；远处由雾平滑接管。
pub(super) fn sun_matrix(
    eye: [f32; 3],
    forward: [f32; 3],
    l: [f32; 3],
    quality: i32,
) -> [[f32; 4]; 4] {
    let r = if quality == 2 { 46. } else { 30. };
    let size = if quality == 2 { 2048. } else { 1024. };
    let x = if l[2].abs() + l[0].abs() < 0.0001 {
        [1., 0., 0.]
    } else {
        super::normalize3([l[2], 0., -l[0]])
    };
    let y = [l[1] * x[2], l[2] * x[0] - l[0] * x[2], -l[1] * x[0]];
    let dot = |v: [f32; 3]| {
        (0..3)
            .map(|i| v[i] * (eye[i] + forward[i] * r * 0.42))
            .sum::<f32>()
    };
    let snap = |t: f32| (t * size / (2. * r)).round() * 2. / size;
    let col = |i: usize| [x[i] / r, y[i] / r, -l[i] / 180., 0.];
    [
        col(0),
        col(1),
        col(2),
        [-snap(dot(x)), -snap(dot(y)), 0.5 + dot(l) / 180., 1.],
    ]
}
