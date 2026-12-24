//! 曲面、带骨骼的曲面与成片摆放：校验程序交付的整数数组，整理成可直接上传的顶点。
use crate::protocol::FrameCommands;
use bytemuck::{Pod, Zeroable};

/// 材质从这个编号起是半透明。
pub(crate) const CLEAR: u16 = 64;
pub(crate) const MAX_BONES: usize = 128;
/// 一块骨头的 3×4 矩阵。
pub(crate) const BONE: usize = 12;

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub(crate) struct Vertex {
    /// x、y、z 和材质。
    pub at: [u16; 4],
    pub normal: [i8; 4],
    /// 红、绿、蓝和附加值。
    pub color: [u8; 4],
    pub uv: [u16; 2],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub(crate) struct Skin {
    pub bones: [u8; 4],
    pub weights: [u8; 4],
}

/// 上传时的附带数据：有没有骨骼，用哪张贴图（None 表示顶点不带贴图坐标）。
#[derive(Clone, Copy)]
pub(crate) struct Kind {
    pub skinned: bool,
    pub texture: Option<i32>,
}

impl Kind {
    /// 每个顶点几个整数。
    fn stride(self) -> usize {
        4 + if self.skinned { 2 } else { 0 } + self.texture.is_some() as usize
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Ball {
    pub center: [f32; 3],
    pub radius: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Upload {
    pub id: i32,
    pub rev: i32,
    pub origin: [f32; 3],
    /// 一格坐标多长。
    pub step: f32,
    pub texture: i32,
    pub vertices: Vec<Vertex>,
    /// 与顶点一一对应；没有骨骼时为空。
    pub skin: Vec<Skin>,
    /// 前 `opaque` 个索引是不透明的面，其中前 `lined` 个要描边。
    pub indices: Vec<u32>,
    pub lined: u32,
    pub opaque: u32,
    pub ball: Ball,
    /// 每块骨头带动的顶点在绑定姿势下的包围球；用不到的骨头半径为负。
    pub bones: Vec<Ball>,
}

/// 常驻摆放的一份：位置、大小、朝向和附加值。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Spot {
    pub pos: [f32; 3],
    pub size: f32,
    pub yaw: f32,
    pub extra: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Scatter {
    pub id: i32,
    pub rev: i32,
    pub mesh: i32,
    pub spots: Vec<Spot>,
    /// 按平面格子分好的段：起点、份数，以及各份位置的包围球。
    pub tiles: Vec<(u32, u32, Ball)>,
    /// 最大的一份有多大。
    pub size: f32,
}

#[derive(Clone, Copy)]
struct Extent([f32; 3], [f32; 3]);
impl Extent {
    const EMPTY: Self = Self([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
    fn add(&mut self, p: [f32; 3]) {
        for (i, v) in p.into_iter().enumerate() {
            self.0[i] = self.0[i].min(v);
            self.1[i] = self.1[i].max(v);
        }
    }
    fn ball(&self) -> Ball {
        if self.0[0] > self.1[0] {
            return Ball { center: [0.; 3], radius: -1. };
        }
        let mid = |i: usize| (self.0[i] + self.1[i]) * 0.5;
        let half = |i: usize| ((self.1[i] - self.0[i]) * 0.5).powi(2);
        Ball { center: [mid(0), mid(1), mid(2)], radius: (half(0) + half(1) + half(2)).sqrt() }
    }
}

fn parse(kind: Kind, origin: [f32; 3], scale: f32, words: &[u32], indices: &[u32]) -> Option<Upload> {
    let stride = kind.stride();
    let step = scale / 256.;
    if words.len() % stride != 0
        || indices.len() % 3 != 0
        || !origin.iter().all(|v| v.is_finite())
        || !(step.is_finite() && step > 0.)
    {
        return None;
    }
    let mut vertices = Vec::with_capacity(words.len() / stride);
    let mut skin = Vec::with_capacity(if kind.skinned { words.len() / stride } else { 0 });
    let mut extent = Extent::EMPTY;
    let mut bones: Vec<Extent> = vec![];
    for v in words.chunks_exact(stride) {
        let (material, normal, color) = ((v[1] >> 16) as u16, v[2].to_le_bytes(), v[3].to_le_bytes());
        if material > 127 || normal[..3].contains(&0) || normal[3] != 0 || color[3] > 127 {
            return None;
        }
        let at = [v[0] as u16, (v[0] >> 16) as u16, v[1] as u16, material];
        let point = [0, 1, 2].map(|i| origin[i] + at[i] as f32 * step);
        extent.add(point);
        if kind.skinned {
            let mut joints = v[4].to_le_bytes();
            let [a, b, c, top] = v[5].to_le_bytes();
            let rest = 255i32 - a as i32 - b as i32 - c as i32;
            if top != 0 || rest < 0 {
                return None;
            }
            let weights = [a, b, c, rest as u8];
            for (joint, weight) in joints.iter_mut().zip(weights) {
                if weight == 0 {
                    *joint = 0;
                    continue;
                }
                let i = *joint as usize;
                if i >= MAX_BONES {
                    return None;
                }
                if bones.len() <= i {
                    bones.resize(i + 1, Extent::EMPTY);
                }
                bones[i].add(point);
            }
            skin.push(Skin { bones: joints, weights });
        }
        let uv = match kind.texture {
            None => [0; 2],
            Some(_) => {
                let word = v[stride - 1];
                let half = (word >> 16) as u16;
                if half > 32767 {
                    return None;
                }
                [word as u16, half << 1 | half >> 14]
            }
        };
        vertices.push(Vertex {
            at,
            normal: [normal[0], normal[1], normal[2], 128].map(|n| (n as i16 - 128) as i8),
            color: [color[2], color[1], color[0], color[3]],
            uv,
        });
    }
    if indices.iter().any(|&i| i as usize >= vertices.len()) {
        return None;
    }
    // 不透明的面排在前面；一面的材质以第一个顶点为准，与着色器里的平插一致。
    let clear = |face: &&[u32]| vertices[face[0] as usize].at[3] >= CLEAR;
    let mut order = Vec::with_capacity(indices.len());
    // 三个顶点的附加值都是零的面不描边，根本不提交。
    let lined = |face: &&[u32]| face.iter().any(|&i| vertices[i as usize].color[3] > 0);
    indices.chunks_exact(3).filter(|f| !clear(f) && lined(f)).for_each(|f| order.extend_from_slice(f));
    let edge = order.len() as u32;
    indices.chunks_exact(3).filter(|f| !clear(f) && !lined(f)).for_each(|f| order.extend_from_slice(f));
    let opaque = order.len() as u32;
    if order.len() < indices.len() {
        indices.chunks_exact(3).filter(clear).for_each(|f| order.extend_from_slice(f));
    }
    Some(Upload {
        id: 0,
        rev: 0,
        origin,
        step,
        texture: kind.texture.unwrap_or(-1),
        vertices,
        skin,
        indices: order,
        lined: edge,
        opaque,
        ball: extent.ball(),
        bones: bones.iter().map(Extent::ball).collect(),
    })
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn collect(
    cmd: &mut FrameCommands,
    id: i32,
    rev: i32,
    kind: Kind,
    origin: [f32; 3],
    scale: f32,
    vertices: &[u32],
    indices: &[u32],
) {
    match parse(kind, origin, scale, vertices, indices) {
        Some(mesh) => cmd.surfaces.push(Upload { id, rev, ..mesh }),
        None => eprintln!("faux-wgpu: 曲面 {id} 的网格数据无效"),
    }
}

/// 读一个网格文件，布局见 `load_mesh` 的声明。
pub(crate) fn read(id: i32, bytes: &[u8]) -> Result<Upload, &'static str> {
    let Some(body) = bytes.strip_prefix(b"FXM1") else { return Err("不是 FXM1 网格文件") };
    let (words, rest) = body.as_chunks::<4>();
    let words: Vec<u32> = words.iter().map(|w| u32::from_le_bytes(*w)).collect();
    if !rest.is_empty() || words.len() < 8 {
        return Err("文件长度不对");
    }
    let (head, data) = words.split_at(8);
    let [flags, texture, x, y, z, scale, vertices, indices] = *head else { unreachable!() };
    if flags > 3 {
        return Err("不认识的标志");
    }
    let kind = Kind { skinned: flags & 1 != 0, texture: (flags & 2 != 0).then_some(texture as i32) };
    let split = vertices as u64 * kind.stride() as u64;
    if split + indices as u64 != data.len() as u64 {
        return Err("文件长度不对");
    }
    let (vertices, indices) = data.split_at(split as usize);
    let origin = [x, y, z].map(f32::from_bits);
    let mesh = parse(kind, origin, f32::from_bits(scale), vertices, indices).ok_or("网格数据无效")?;
    Ok(Upload { id, ..mesh })
}

/// 一段摆放在平面上占多大的格子；剔除以段为单位。
const TILE: f32 = 12.;

pub(crate) fn collect_scatter(cmd: &mut FrameCommands, id: i32, rev: i32, mesh: i32, words: &[u32]) {
    let invalid = || eprintln!("faux-wgpu: 常驻摆放 {id} 的数据无效");
    if words.len() % 4 != 0 {
        return invalid();
    }
    let mut spots = Vec::with_capacity(words.len() / 4);
    for v in words.chunks_exact(4) {
        let [yaw, size, extra, top] = v[3].to_le_bytes();
        if size == 0 || extra > 127 || top != 0 {
            return invalid();
        }
        spots.push(Spot {
            pos: [v[0], v[1], v[2]].map(|c| c as i32 as f32 / 256.),
            size: size as f32 / 64.,
            yaw: yaw as f32 * std::f32::consts::TAU / 256.,
            extra: extra as f32 / 127.,
        });
    }
    let cell = |s: &Spot| ((s.pos[0] / TILE).floor() as i32, (s.pos[2] / TILE).floor() as i32);
    spots.sort_by_key(cell);
    let mut tiles = vec![];
    let mut first = 0;
    for part in spots.chunk_by(|a, b| cell(a) == cell(b)) {
        let mut extent = Extent::EMPTY;
        part.iter().for_each(|s| extent.add(s.pos));
        tiles.push((first, part.len() as u32, extent.ball()));
        first += part.len() as u32;
    }
    let size = spots.iter().fold(0., |m: f32, s| m.max(s.size));
    cmd.scatters.push(Scatter { id, rev, mesh, spots, tiles, size });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::RenderCacheState;

    const PLAIN: Kind = Kind { skinned: false, texture: None };
    const UP: u32 = 128 | 255 << 8 | 128 << 16;

    fn point(x: u32, y: u32, z: u32, material: u32) -> [u32; 4] {
        [x | y << 16, z | material << 16, UP, 0x7f_11_22_33]
    }

    #[test]
    fn surface_words_become_vertices_and_translucent_faces_go_last() {
        let words = [point(0, 0, 0, 64), point(256, 0, 0, 3), point(0, 65535, 512, 3), point(9, 9, 9, 3)].concat();
        let mesh = parse(PLAIN, [1., 2., 3.], 2., &words, &[0, 1, 2, 1, 2, 3]).unwrap();
        assert_eq!(std::mem::size_of::<Vertex>(), 20);
        assert_eq!((mesh.indices, mesh.opaque), (vec![1, 2, 3, 0, 1, 2], 3));
        assert_eq!(mesh.vertices[2].at, [0, 65535, 512, 3]);
        assert_eq!(mesh.vertices[2].normal, [0, 127, 0, 0]);
        assert_eq!(mesh.vertices[2].color, [0x11, 0x22, 0x33, 0x7f]);
        assert_eq!(mesh.ball.center[0], 2.);
        assert_eq!(mesh.ball.center[2], 5.);
    }

    #[test]
    fn faces_without_outlines_go_after_the_outlined_ones() {
        let bare = |x: u32, material: u32| [x, material << 16, UP, 0];
        let words = [bare(0, 3), bare(1, 3), bare(2, 3), point(3, 0, 0, 3), point(4, 0, 0, 64)].concat();
        let mesh = parse(PLAIN, [0.; 3], 1., &words, &[4, 3, 2, 0, 1, 2, 1, 2, 3]).unwrap();
        assert_eq!((mesh.indices, mesh.lined, mesh.opaque), (vec![1, 2, 3, 0, 1, 2, 4, 3, 2], 3, 6));
    }

    #[test]
    fn bad_surfaces_are_dropped_without_entering_the_cache() {
        let good = [point(0, 0, 0, 0), point(1, 0, 0, 0), point(0, 0, 1, 0)].concat();
        let reject = |kind, origin: [f32; 3], scale, words: &[u32], indices: &[u32]| {
            let mut frame = FrameCommands::default();
            collect(&mut frame, 5, 1, kind, origin, scale, words, indices);
            assert!(frame.surfaces.is_empty());
            let mut state = RenderCacheState::default();
            state.record_frame(&frame);
            assert!(!state.is_mesh_cached(5, 1));
        };
        reject(PLAIN, [0.; 3], 1., &good, &[0, 1, 3]);
        reject(PLAIN, [0.; 3], 1., &good, &[0, 1]);
        reject(PLAIN, [0.; 3], 0., &good, &[0, 1, 2]);
        reject(PLAIN, [f32::NAN, 0., 0.], 1., &good, &[0, 1, 2]);
        reject(PLAIN, [0.; 3], 1., &good[1..], &[]);
        reject(PLAIN, [0.; 3], 1., &point(0, 0, 0, 128), &[0, 0, 0]);
        let skinned = Kind { skinned: true, texture: None };
        let bone = |bones: u32, weights: u32| [&point(0, 0, 0, 0)[..], &[bones, weights]].concat();
        reject(skinned, [0.; 3], 1., &bone(200, 255), &[0, 0, 0]);
        reject(skinned, [0.; 3], 1., &bone(0, 200 | 200 << 8), &[0, 0, 0]);
        let mesh = parse(skinned, [0.; 3], 1., &bone(200 << 8 | 7 << 24, 0), &[0, 0, 0]).unwrap();
        assert_eq!(mesh.skin[0], Skin { bones: [0, 0, 0, 7], weights: [0, 0, 0, 255] });
        assert_eq!(mesh.bones.len(), 8);
        assert!(mesh.bones[0].radius < 0. && mesh.bones[7].radius >= 0.);
    }

    #[test]
    fn mesh_files_match_uploads_and_reject_damage() {
        let vertex = [&point(1, 2, 3, 5)[..], &[4, 255, 7 | 9 << 16]].concat();
        let head = [3, 12, 1f32.to_bits(), 0, 0, 2f32.to_bits(), 1, 3];
        let words = [&head[..], &vertex, &[0, 0, 0]].concat();
        let file = |words: &[u32]| [b"FXM1", bytemuck::cast_slice::<u32, u8>(words)].concat();
        let mesh = read(9, &file(&words)).unwrap();
        let kind = Kind { skinned: true, texture: Some(12) };
        assert_eq!(mesh, Upload { id: 9, ..parse(kind, [1., 0., 0.], 2., &vertex, &[0, 0, 0]).unwrap() });
        assert_eq!((mesh.rev, mesh.texture, mesh.bones.len()), (0, 12, 5));
        assert!(read(9, b"FXM2").is_err());
        assert!(read(9, &file(&words)[..words.len() * 4 - 2]).is_err());
        for (at, bad) in [(0, 4), (6, u32::MAX), (7, 4), (12, 500), (17, 1)] {
            let mut broken = words.clone();
            broken[at] = bad;
            assert!(read(9, &file(&broken)).is_err(), "{at}");
        }
    }

    #[test]
    fn texture_coordinates_cover_the_whole_range() {
        let kind = Kind { skinned: false, texture: Some(4) };
        let words = [&point(0, 0, 0, 0)[..], &[65535 | 32767 << 16]].concat();
        let mesh = parse(kind, [0.; 3], 1., &words, &[0, 0, 0]).unwrap();
        assert_eq!((mesh.vertices[0].uv, mesh.texture), ([65535, 65535], 4));
    }

    #[test]
    fn scatter_is_cut_into_tiles_and_shares_the_revision_table() {
        let mut frame = FrameCommands::default();
        let far = -(40i32 * 256) as u32;
        let words = [0, 0, 0, 64 << 8, far, 128, 0, 64 | 128 << 8 | 127 << 16, 256, 0, 0, 1 << 8];
        collect_scatter(&mut frame, 8, 3, 2, &words);
        let set = &frame.scatters[0];
        assert_eq!(set.tiles.iter().map(|t| (t.0, t.1)).collect::<Vec<_>>(), [(0, 1), (1, 2)]);
        assert_eq!((set.spots[0].pos, set.spots[0].size, set.spots[0].extra), ([-40., 0.5, 0.], 2., 1.));
        let mut state = RenderCacheState::default();
        state.record_frame(&frame);
        assert!(state.is_mesh_cached(8, 3));
        collect_scatter(&mut frame, 9, 1, 2, &[0, 0, 0, 0]);
        assert_eq!(frame.scatters.len(), 1);
    }
}
