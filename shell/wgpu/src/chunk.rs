//! 一条实例对应程序已经构造好的一个面。不在宿主扫描方块或寻找相邻面。
use crate::protocol::FrameCommands;
use bytemuck::{Pod, Zeroable};
use wgpu::util::DeviceExt;

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable, PartialEq)]
struct Face {
    origin: [i16; 4],
    span: [u8; 4],
    color: [u8; 4],
}

pub(crate) const LAYOUT: wgpu::VertexBufferLayout<'static> = wgpu::VertexBufferLayout {
    array_stride: 16,
    step_mode: wgpu::VertexStepMode::Instance,
    attributes: &wgpu::vertex_attr_array![0 => Sint16x4, 1 => Uint8x4, 2 => Unorm8x4],
};

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Upload {
    pub id: i32,
    pub rev: i32,
    faces: Vec<Face>,
    bounds: Bounds,
    opaque: u32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Bounds {
    lo: [f32; 3],
    hi: [f32; 3],
}
impl Bounds {
    pub fn around(points: impl Iterator<Item = [f32; 3]>) -> Self {
        let mut out = Self { lo: [f32::INFINITY; 3], hi: [f32::NEG_INFINITY; 3] };
        for p in points {
            for i in 0..3 {
                out.lo[i] = out.lo[i].min(p[i] - 1.);
                out.hi[i] = out.hi[i].max(p[i] + 1.);
            }
        }
        out
    }
    pub fn visible(&self, m: &[[f32; 4]; 4]) -> bool {
        // 列主序矩阵；裁剪空间深度是 0..w，近面不加 w。
        for (axis, sign, w) in [
            (0, 1., 1.),
            (0, -1., 1.),
            (1, 1., 1.),
            (1, -1., 1.),
            (2, 1., 0.),
            (2, -1., 1.),
        ] {
            let plane = |i: usize| sign * m[i][axis] + w * m[i][3];
            let mut d = plane(3);
            for i in 0..3 {
                let a = plane(i);
                d += a * if a > 0. { self.hi[i] } else { self.lo[i] };
            }
            if d < 0. {
                return false;
            }
        }
        true
    }
    pub fn distance(&self, eye: [f32; 3]) -> f32 {
        (0..3)
            .map(|i| ((self.lo[i] + self.hi[i]) * 0.5 - eye[i]).powi(2))
            .sum()
    }
}

pub(crate) fn collect(
    cmd: &mut FrameCommands,
    id: i32,
    rev: i32,
    base: [i32; 3],
    mut words: impl ExactSizeIterator<Item = u32>,
) {
    let mut faces = Vec::with_capacity(words.len() / 3);
    let mut bounds = Bounds {
        lo: [f32::INFINITY; 3],
        hi: [f32::NEG_INFINITY; 3],
    };
    let invalid = || eprintln!("faux-wgpu: 分块 {id} 的面数据无效");
    if words.len() % 3 != 0 {
        return invalid();
    }
    let mut opaque = 0;
    while let Some(word) = words.next() {
        let [x, z, y, dir] = word.to_le_bytes();
        let span = words.next().unwrap().to_le_bytes();
        let [b, g, r, material] = words.next().unwrap().to_le_bytes();
        let [w, h, _, _] = span;
        if w == 0 || h == 0 || dir >= 6 || material > 2 {
            return invalid();
        }
        let extent = match dir / 2 {
            0 => [w, 0, h],
            1 => [w, h, 0],
            _ => [0, h, w],
        };
        let mut origin = [0, 0, 0, dir as i16];
        for i in 0..3 {
            let pos = base[i] as i64 + [x, y, z][i] as i64;
            let Ok(short) = i16::try_from(pos) else {
                return invalid();
            };
            origin[i] = short;
            bounds.lo[i] = bounds.lo[i].min(pos as f32 - 0.25);
            bounds.hi[i] = bounds.hi[i].max(pos as f32 + extent[i] as f32 + 0.25);
        }
        faces.push(Face {
            origin,
            span,
            color: [r, g, b, material],
        });
        if material != 1 {
            let end = faces.len() - 1;
            faces.swap(opaque, end);
            opaque += 1;
        }
    }
    cmd.chunks.push(Upload {
        id,
        rev,
        faces,
        bounds,
        opaque: opaque as u32,
    });
}

pub(crate) struct Mesh {
    pub rev: i32,
    pub bounds: Bounds,
    buffer: wgpu::Buffer,
    opaque: u32,
    count: u32,
}
impl Mesh {
    pub fn new(device: &wgpu::Device, upload: &Upload) -> Self {
        let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("chunk"),
            contents: bytemuck::cast_slice(&upload.faces),
            usage: wgpu::BufferUsages::VERTEX,
        });
        Self {
            buffer,
            rev: upload.rev,
            bounds: upload.bounds,
            opaque: upload.opaque,
            count: upload.faces.len() as u32,
        }
    }
    pub fn draw(&self, pass: &mut wgpu::RenderPass, water: bool) {
        let instances = if water {
            self.opaque..self.count
        } else {
            0..self.opaque
        };
        if instances.is_empty() {
            return;
        }
        pass.set_vertex_buffer(0, self.buffer.slice(..));
        pass.draw(0..6, instances);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::RenderCacheState;

    #[test]
    fn bounds_reject_all_six_planes_but_keep_intersections() {
        let m = [
            [1., 0., 0., 0.],
            [0., 1., 0., 0.],
            [0., 0., 1., 0.],
            [0., 0., 0., 1.],
        ];
        for axis in 0..3 {
            for side in [-1., 1.] {
                let mut b = Bounds {
                    lo: [-0.2; 3],
                    hi: [0.2; 3],
                };
                let edge = if axis == 2 && side < 0. { 0. } else { side };
                b.lo[axis] = edge + side * 0.3 - 0.2;
                b.hi[axis] = edge + side * 0.3 + 0.2;
                assert!(!b.visible(&m));
                b.lo[axis] = edge - 0.2;
                b.hi[axis] = edge + 0.2;
                assert!(b.visible(&m));
            }
        }
    }

    #[test]
    fn compact_face_order_and_revision() {
        assert_eq!(std::mem::size_of::<Face>(), 16);
        let mut frame = FrameCommands::default();
        collect(
            &mut frame,
            7,
            2,
            [-3, 2, 1],
            [0, 257, 0x010099cc, 0x02030201, 0x330204, 0x123456].into_iter(),
        );
        let upload = &frame.chunks[0];
        assert_eq!(upload.opaque, 1);
        assert_eq!(upload.faces[0].origin, [-2, 5, 3, 2]);
        assert_eq!(upload.faces[0].span, [4, 2, 51, 0]);
        assert_eq!(upload.faces[0].color, [18, 52, 86, 0]);
        let mut state = RenderCacheState::default();
        state.record_frame(&frame);
        assert!(state.is_mesh_cached(7, 2));
        assert!(!state.is_mesh_cached(7, 1));
        frame.chunks.clear();
        frame.removed.push(7);
        state.record_frame(&frame);
        assert!(!state.is_mesh_cached(7, 2));
    }
}
