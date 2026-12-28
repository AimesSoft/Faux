//! One previous 3D submission, for "before / after" inspection. Keep GPU
//! handles, never an executable session, input, UI text or a filesystem path
//! to a save. Camera movement reprojects both worlds independently. The
//! reference has its own materials, even after an artwork slot is repainted.
use super::*;

pub(super) const SLOT: i32 = RESERVED;

#[derive(PartialEq)]
struct View {
    eye: [f32; 3],
    yaw: f32,
    pitch: f32,
    projection: Projection,
    surface: [u32; 2],
    logical: [f32; 2],
    env: [f32; 3],
}

pub(super) struct Layer {
    view: View,
    texture: wgpu::Texture,
    pub(super) binding: wgpu::BindGroup,
}

pub(super) struct ReferenceScene {
    draw: Box<FrameCommands>,
    meshes: HashMap<i32, GpuStaticMesh>,
    textures: HashMap<i32, wgpu::BindGroup>,
    pub(super) layer: Option<Layer>,
}
fn freeze(frame: &FrameCommands) -> FrameCommands {
    FrameCommands {
        camera: frame.camera,
        clear_color: frame.clear_color,
        light: frame.light,
        environment: frame.environment.clone(),
        environment_texture: frame.environment_texture,
        environment_data: frame.environment_data,
        shadow_view: frame.shadow_view,
        boxes: frame.boxes.clone(),
        draw_meshes: frame.draw_meshes.clone(),
        mesh_states: frame.mesh_states.clone(),
        ..FrameCommands::default()
    }
}
fn align(draw: &mut FrameCommands, current: &FrameCommands) {
    draw.camera = current.camera;
    if let (Some(before), Some(now)) = (&mut draw.environment, &current.environment)
        && before.path == now.path
    {
        // The last vector contains the screen origin and grid pitch.
        before.values[4..7].copy_from_slice(&now.values[4..7]);
    }
    if let (Some(before), Some(now)) = (&mut draw.shadow_view, &current.shadow_view) {
        before[..3].copy_from_slice(&now[..3]);
    }
}

impl GpuRenderer {
    fn comparison_texture(&self, view: View) -> Layer {
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("faux_previous_view"),
            size: self.scene_tex.size(),
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.scene_tex.format(),
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let target = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let binding = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("faux_previous_binding"),
            layout: &self.layouts.image,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&target),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler_nearest),
                },
            ],
        });
        Layer {
            view,
            texture,
            binding,
        }
    }
    pub(super) fn comparison_layer(
        &mut self,
        target: &wgpu::TextureView,
        frame: &FrameCommands,
        root: &Path,
    ) -> f32 {
        let mut reveal = 0;
        for (name, _, value) in &frame.signals {
            match name.as_str() {
                "scene.freeze" => {
                    self.comparison = Some(ReferenceScene {
                        draw: Box::new(freeze(frame)),
                        textures: self.textures.clone(),
                        meshes: frame
                            .draw_meshes
                            .iter()
                            .filter_map(|id| {
                                self.cached_meshes.get(id).map(|mesh| (*id, mesh.clone()))
                            })
                            .collect(),
                        layer: None,
                    });
                }
                "scene.release" => self.comparison = None,
                "scene.compare" => reveal = (*value).clamp(0, 10000),
                _ => {}
            }
        }
        if reveal == 0 {
            return 0.;
        }
        let Some(mut before) = self.comparison.take() else {
            return 0.;
        };
        let current = View {
            eye: frame.camera.eye,
            yaw: frame.camera.yaw,
            pitch: frame.camera.pitch,
            projection: frame.camera.projection,
            surface: [self.width, self.height],
            logical: [self.logical_width, self.logical_height],
            env: frame
                .environment
                .as_ref()
                .map(|e| [e.values[4], e.values[5], e.values[6]])
                .unwrap_or_default(),
        };
        if before
            .layer
            .as_ref()
            .is_none_or(|layer| layer.view != current)
        {
            align(&mut before.draw, frame);
            let previous = before
                .layer
                .take()
                .filter(|v| v.view.surface == current.surface);
            let layer = if let Some(mut layer) = previous {
                layer.view = current;
                layer
            } else {
                self.comparison_texture(current)
            };
            std::mem::swap(&mut before.meshes, &mut self.cached_meshes);
            std::mem::swap(&mut before.textures, &mut self.textures);
            self.draw_layers(target, &before.draw, root, Some(&layer.texture), 0.);
            std::mem::swap(&mut before.meshes, &mut self.cached_meshes);
            std::mem::swap(&mut before.textures, &mut self.textures);
            before.layer = Some(layer);
        }
        self.comparison = Some(before);
        reveal as f32 / 10000.
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::EnvironmentCmd;
    #[test]
    fn freezes_world_but_not_the_interface_or_messages() {
        let mut old = FrameCommands::default();
        old.signals
            .push(("save".to_owned(), "secret label".to_owned(), 4));
        old.draw_meshes = vec![5, 7];
        old.environment = Some(EnvironmentCmd {
            path: "tide".into(),
            plane: 1.,
            values: [1., 2., 3., 4., 5., 6., 7., 8.],
        });
        old.shadow_view = Some([1., 1., 1., 2., 3., 4.]);
        let mut before = freeze(&old);
        assert!(before.signals.is_empty());
        assert_eq!(before.draw_meshes, vec![5, 7]);
        let mut now = FrameCommands::default();
        now.environment = Some(EnvironmentCmd {
            path: "tide".into(),
            plane: -3.,
            values: [10.; 8],
        });
        now.shadow_view = Some([9.; 6]);
        now.camera.eye = [2., 4., 6.];
        align(&mut before, &now);
        assert_eq!(before.camera.eye, now.camera.eye);
        assert_eq!(before.shadow_view, Some([9., 9., 9., 2., 3., 4.]));
        let env = before.environment.unwrap();
        assert_eq!(env.plane, 1.);
        assert_eq!(env.values, [1., 2., 3., 4., 10., 10., 10., 8.]);
    }
}
