//! 可选的场景合成层。镜面反转三角形绕序，复用原 3D 顶点、纹理与深度附件。
//! 只有项目主动提交了着色器才分配附加的颜色图和不透明表面材质图，尺寸/路径变化时重建。
use super::*;
use crate::protocol::ENVIRONMENT_SLOTS;

pub(super) struct Environment {
    pub(super) path: String,
    pub(super) size: [u32; 2],
    pub world: wgpu::TextureView,
    pub material: wgpu::TextureView,
    pub mirror: wgpu::TextureView,
    pub shadow: wgpu::TextureView,
    pub(super) with_shadows: bool,
    pub(super) uniforms: wgpu::Buffer,
    images: wgpu::BindGroup,
    shader: wgpu::RenderPipeline,
}

impl Environment {
    pub(super) fn create(
        gpu: &GpuRenderer,
        depth_view: &wgpu::TextureView,
        root: &Path,
        path: &str,
        with_shadows: bool,
    ) -> Result<Self, String> {
        let source = std::fs::read_to_string(asset_path(root, path)?).map_err(|e| e.to_string())?;
        let device = &gpu.device;
        let texture = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            count: None,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
        };
        let depth = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            count: None,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Depth,
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("environment_layout"),
            entries: &[
                texture(0),
                texture(1),
                depth(4),
                depth(5),
                wgpu::BindGroupLayoutEntry {
                    binding: 6,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    count: None,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Uint,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    count: None,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    count: None,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                },
            ],
        });
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let shader = GpuRenderer::compile_post_pipeline(
            device,
            &[&layout, &gpu.layouts.image],
            format,
            path,
            &source,
        )?;
        let color = |label, format| {
            device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some(label),
                    size: wgpu::Extent3d {
                        width: gpu.width,
                        height: gpu.height,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                        | wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                })
                .create_view(&Default::default())
        };
        let world = color("environment_world", format);
        let mirror = color("environment_mirror", format);
        let material = color("environment_material", wgpu::TextureFormat::R32Uint);
        let edge = if with_shadows { SHADOW_EDGE } else { 1 };
        let shadow = device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("environment_shadow"),
                size: wgpu::Extent3d {
                    width: edge,
                    height: edge,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Depth32Float,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
            .create_view(&Default::default());
        let uniforms = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("environment_uniforms"),
            size: 192 + 16 * ENVIRONMENT_SLOTS as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let images = device.create_bind_group(&wgpu::BindGroupDescriptor {
            layout: &layout,
            label: Some("environment_images"),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&world),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&mirror),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&gpu.sampler_nearest),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: uniforms.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(depth_view),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::TextureView(&shadow),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: wgpu::BindingResource::TextureView(&material),
                },
            ],
        });
        Ok(Self {
            path: path.into(),
            size: [gpu.width, gpu.height],
            world,
            material,
            mirror,
            shadow,
            with_shadows,
            uniforms,
            images,
            shader,
        })
    }

    pub fn composite(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        atlas: &wgpu::BindGroup,
    ) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("faux_pass_environment"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        pass.set_pipeline(&self.shader);
        pass.set_bind_group(0, &self.images, &[]);
        pass.set_bind_group(1, atlas, &[]);
        pass.draw(0..3, 0..1);
    }
}

pub(super) const SHADOW_EDGE: u32 = 1536;

type Mat4 = [[f32; 4]; 4];
// 相机矩阵在 CPU 上每帧求逆一次。先把列主序数据转换成增广行矩阵，避免直接在深度图上反推相机参数。
pub(super) fn unproject_matrix(input: Mat4) -> Mat4 {
    let mut a = [[0_f64; 8]; 4];
    for row in 0..4 {
        for col in 0..4 {
            a[row][col] = input[col][row] as f64;
        }
        a[row][row + 4] = 1.;
    }
    for k in 0..4 {
        let pivot = (k..4)
            .max_by(|x, y| a[*x][k].abs().total_cmp(&a[*y][k].abs()))
            .unwrap();
        if a[pivot][k].abs() < 1e-12 {
            return mat4_identity();
        }
        a.swap(k, pivot);
        let inv = 1. / a[k][k];
        for cell in &mut a[k] {
            *cell *= inv;
        }
        let line = a[k];
        for (i, row) in a.iter_mut().enumerate() {
            if i == k {
                continue;
            }
            let f = row[k];
            for col in 0..8 {
                row[col] -= f * line[col];
            }
        }
    }
    std::array::from_fn(|c| std::array::from_fn(|r| a[r][c + 4] as f32))
}

pub(super) fn light_camera([x, y, z, yaw, pitch, span]: [f32; 6]) -> Mat4 {
    let r = 48.;
    let eye = [
        x + r * yaw.sin() * pitch.cos(),
        y - r * pitch.sin(),
        z + r * yaw.cos() * pitch.cos(),
    ];
    let view = mat4_look_fps(eye, yaw, pitch);
    mat4_mul(mat4_orthographic(span.max(0.1), 1., 0.1, 96.), view)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reconstruct_both_camera_types() {
        let view = mat4_look_fps(
            [39.19, 32., 39.19],
            std::f32::consts::FRAC_PI_4,
            -std::f32::consts::FRAC_PI_6,
        );
        for proj in [
            mat4_orthographic(12., 1.6, 0.1, 200.),
            mat4_perspective(0.9, 1.6, 0.1, 200.),
        ] {
            let matrix = mat4_mul(proj, view);
            let ident = mat4_mul(unproject_matrix(matrix), matrix);
            for c in 0..4 {
                for r in 0..4 {
                    assert!(
                        (ident[c][r] - mat4_identity()[c][r]).abs() < 0.004,
                        "{ident:?}"
                    );
                }
            }
        }
    }
    #[test]
    fn sun_frustum_tracks_center() {
        let m = light_camera([2., 0., -1., 3.4, -0.7, 20.]);
        for row in 0..3 {
            let clip = 2. * m[0][row] - m[2][row] + m[3][row];
            assert!((clip - [0., 0., (48. - 0.1) / 95.9][row]).abs() < 0.0001);
        }
    }
}
