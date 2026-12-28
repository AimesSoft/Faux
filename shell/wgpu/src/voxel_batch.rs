//! Batch the same upright boxes that a view can record with begin_mesh/draw_box.
//! Each of four words holds 8 legacy six-bit tiles with an optional bank bit
//! at positions 48..55 per tile. A column uses three more words for its
//! optional liquid weights. The view owns simulation, palette, gaps and revisions.
//! Never read the live world from here: requests come from one view snapshot.
use crate::protocol::{BoxCmd, MeshUploadCmd};
use faux::code::Value;
use faux_runtime::Value as RtValue;

pub(crate) trait Packed {
    fn scalar(&self) -> Option<i64>;
    fn words(&self, len: usize) -> Option<Vec<i64>>;
}

impl Packed for Value {
    fn scalar(&self) -> Option<i64> {
        match self {
            Value::Int(x) => i64::try_from(*x).ok(),
            Value::Fix(x) => Some(*x),
            _ => None,
        }
    }
    fn words(&self, len: usize) -> Option<Vec<i64>> {
        let Value::Array(_, a) = self else {
            return None;
        };
        if a.len() != len {
            return None;
        }
        a.iter().map(|(_, v)| v.scalar()).collect()
    }
}

impl Packed for RtValue {
    fn scalar(&self) -> Option<i64> {
        if let Self::Word(w) = self {
            Some(*w as i64)
        } else {
            None
        }
    }
    fn words(&self, len: usize) -> Option<Vec<i64>> {
        let Self::Array(a) = self else { return None };
        if a.len() != len {
            return None;
        }
        a.iter().map(Packed::scalar).collect()
    }
}

const N: usize = 48;
const AREA: usize = N * N;
const Q: f64 = 4294967296.0;
const CLEAR: [f32; 4] = [1.0; 4];
const CUT: [f32; 4] = [0.92, 0.92, 0.98, 1.0];

// Two scatter masks. Pattern slots 0..1 use sparse patches, 2..3 use outcrops.
// Each triplet supplies (material, first atlas index, stride), with -1 disabling it.
fn cover(m: i32, x: i32, z: i32, top: i32, patterns: &[i64]) -> i32 {
    let a = x + (N / 2) as i32;
    let b = z + (N / 2) as i32;
    for (i, rule) in patterns.chunks_exact(3).enumerate() {
        if rule[0] != i64::from(m) {
            continue;
        }
        let choice = if i < 2 {
            match (a * 47 + b * 71 + (x * z + 576) * 3) % 7 {
                2 | 6 => 0,
                1 => 1,
                3 => 2,
                _ => break,
            }
        } else {
            let j = (a * 13 + b * 7 + (a * b + 3 * a + b * b) / 5) % 16;
            if j == 0 {
                break;
            }
            j % 7
        };
        return rule[1] as i32 + choice * (rule[2] as i32);
    }
    top + m
}

#[derive(Clone, Copy, Default)]
struct Tile {
    id: u8,
    gap: i64,
}

pub(crate) fn enqueue<T: Packed>(args: &[T], uploads: &mut Vec<MeshUploadCmd>) -> Option<()> {
    let [
        first,
        cut,
        sea,
        slab,
        runoff,
        molten,
        top,
        side,
        layers,
        weights,
        depth,
        revs,
        patterns,
        drops,
    ] = args
    else {
        return None;
    };
    let first = i32::try_from(first.scalar()?).ok()?;
    let cut = cut.scalar()? as i32;
    let sea = sea.scalar()? as i32;
    let slab = slab.scalar()?;
    let fluids = [runoff.scalar()?, molten.scalar()?];
    let top = top.scalar()? as i32;
    let side = side.scalar()? as i32;
    if !(0..=i32::MAX - 36).contains(&first)
        || !(-8..=23).contains(&cut)
        || !(-9..=24).contains(&sea)
        || !(1..=64i64 << 32).contains(&slab)
        || !(0..=i32::MAX - 64).contains(&top)
        || !(0..=i32::MAX - 64).contains(&side)
        || fluids.iter().any(|m| !(0..=63).contains(m))
        || uploads.iter().any(|u| (first..first + 36).contains(&u.id))
    {
        return None;
    }
    let revs = revs.words(36)?;
    if revs.iter().all(|n| (*n as i32) < 0) {
        return Some(());
    }
    let patterns = patterns.words(12).or_else(|| patterns.words(140))?;
    let drops = drops.words(32)?;
    if patterns
        .iter()
        .any(|&p| !(-1..=1_000_000).contains(&(p as i32)))
        || drops.iter().any(|v| *v < 0 || *v >= slab)
    {
        return None;
    }
    let layers = layers.words(AREA * 4)?;
    let weights = weights.words(AREA * 3)?;
    let depth = depth.words(AREA)?;
    let mut cells = vec![[Tile::default(); 33]; AREA + 1];
    // Padded row and column are air. The last column is the world exterior.
    let mut roof = [-9i32; AREA];
    for (k, col) in cells[..AREA].iter_mut().enumerate() {
        for h in (0..32).rev() {
            let row = layers[k * 4 + h / 8];
            let mut id = ((row >> (6 * (h % 8))) & 63) as u8;
            if patterns.len() == 140 && (row >> (48 + h % 8)) & 1 != 0 {
                id += 64;
            }
            if id == 0 {
                continue;
            }
            roof[k] = roof[k].max(h as i32 - 8);
            let mut gap = 0;
            if col[h + 1].id != id && (id as i64 == fluids[0] || id as i64 == fluids[1]) {
                let p = (weights[k * 3 + h / 12] >> (4 * (h % 12))) & 15;
                let i = usize::from(id as i64 != fluids[0]);
                gap = drops[i * 16 + p as usize];
            }
            col[h] = Tile { id, gap };
        }
    }
    for (chunk, revision) in revs.iter().enumerate() {
        let rev = *revision as i32;
        if rev < 0 {
            continue;
        }
        let mut boxes = Vec::with_capacity(96);
        let ox = chunk / 6 * 8;
        let oz = chunk % 6 * 8;
        for a in ox..ox + 8 {
            for b in oz..oz + 8 {
                let k = a * N + b;
                let col = &cells[k];
                let x = a as i32 - 24;
                let z = b as i32 - 24;
                let lo = if cut == 23 && depth[k] != 0 {
                    sea.max(-8)
                } else {
                    -8
                };
                let mut hi = cut.min(roof[k]);
                while hi >= lo && col[(hi + 8) as usize].id == 0 {
                    hi -= 1
                }
                if hi < lo {
                    continue;
                }
                let sides = [
                    (if a + 1 < N { k + N } else { AREA }, 16),
                    (if b + 1 < N { k + 1 } else { AREA }, 4),
                    (if a > 0 { k - N } else { AREA }, 32),
                    (if b > 0 { k - 1 } else { AREA }, 8),
                ];
                for y in lo..=hi {
                    let h = (y + 8) as usize;
                    let Tile { id, gap } = col[h];
                    if id == 0 {
                        continue;
                    }
                    let mut face_mask = u8::from(y == hi || col[h + 1].id == 0);
                    for &(other, bit) in &sides {
                        let near = cells[other][h];
                        if near.id == 0 || near.gap > gap {
                            face_mask |= bit
                        }
                    }
                    if face_mask == 0 {
                        continue;
                    }
                    let mat = id as i32;
                    let center = i64::from(y) * slab - (slab + gap) / 2;
                    let (upper, wall) = if mat < 64 {
                        (cover(mat, x, z, top, &patterns[..12]), side + mat)
                    } else {
                        let i = 12 + 2 * (mat as usize - 64);
                        let pair = (patterns[i] as i32, patterns[i + 1] as i32);
                        if pair.0 <= 0 || pair.1 <= 0 {
                            (top + 63, side + 63)
                        } else {
                            pair
                        }
                    };
                    boxes.push(BoxCmd {
                        layer: 3,
                        pos: [x as f32, (center as f64 / Q) as f32, z as f32],
                        size: [1.0, ((slab - gap) as f64 / Q) as f32, 1.0],
                        rot: [0.0; 3],
                        color: if y == hi && hi < roof[k] { CUT } else { CLEAR },
                        tex_top: upper,
                        tex_side: wall,
                        tex_bottom: -1,
                        face_mask,
                    });
                }
            }
        }
        uploads.push(MeshUploadCmd {
            id: first + chunk as i32,
            rev,
            boxes,
        });
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn value(n: i64) -> RtValue {
        RtValue::Word(n as u64)
    }
    fn filled(n: i64, len: usize) -> RtValue {
        RtValue::Array(vec![value(n); len])
    }
    fn slot(v: &mut RtValue, k: usize, n: i64) {
        if let RtValue::Array(a) = v {
            a[k] = value(n)
        }
    }
    fn frame() -> Vec<RtValue> {
        let mut args = vec![
            value(200),
            value(23),
            value(0),
            value(1 << 32),
            value(25),
            value(26),
            value(600),
            value(664),
            filled(0, AREA * 4),
            filled(0, AREA * 3),
            filled(0, AREA),
            filled(-1, 36),
            filled(-1, 12),
            filled(0, 32),
        ];
        slot(&mut args[11], 0, 8);
        args
    }
    #[test]
    fn handles_masks_chunk_edges_and_empty_replacements() {
        let mut args = frame();
        let mut uploads = Vec::new();
        // Two consecutive floors, with an adjoining column in a different chunk.
        slot(&mut args[8], 7 * 4 + 1, 1 | (2 << 6));
        slot(&mut args[8], 8 * 4 + 1, 2);
        enqueue(&args, &mut uploads).unwrap();
        assert_eq!(uploads.len(), 1);
        let block = &uploads[0];
        assert_eq!((block.id, block.rev), (200, 8));
        assert_eq!(block.boxes.len(), 2);
        assert_eq!(block.boxes[0].face_mask, 16 | 32 | 8);
        assert_eq!(block.boxes[1].face_mask, 16 | 32 | 8 | 4 | 1);
        assert_eq!(block.boxes[1].pos, [-24., 0.5, -17.]);
        assert_eq!(block.boxes[1].tex_top, 602);
        assert!(enqueue(&args, &mut uploads).is_none());
        uploads.clear();
        args[1] = value(0);
        enqueue(&args, &mut uploads).unwrap();
        assert_eq!(uploads[0].boxes.len(), 1);
        assert_eq!(uploads[0].boxes[0].color, CUT);
        assert_eq!(uploads[0].boxes[0].face_mask, 16 | 32 | 8 | 1);
        uploads.clear();
        args[1] = value(-1);
        enqueue(&args, &mut uploads).unwrap();
        assert!(uploads[0].boxes.is_empty());
    }
    #[test]
    fn partial_liquid_and_incomplete_frames() {
        let mut args = frame();
        slot(&mut args[8], 0, 25);
        slot(&mut args[9], 0, 4);
        slot(&mut args[13], 4, 1 << 30);
        slot(&mut args[8], 4, 2);
        let mut out = Vec::new();
        enqueue(&args, &mut out).unwrap();
        assert_eq!(out[0].boxes[0].size[1], 0.75);
        assert_eq!(out[0].boxes[1].face_mask & 8, 8);
        out.clear();
        args[3] = value(0);
        assert!(enqueue(&args, &mut out).is_none());
        args[3] = value(1 << 32);
        args[8] = filled(1, 8);
        assert!(enqueue(&args, &mut out).is_none());
        assert!(out.is_empty());
    }
}
