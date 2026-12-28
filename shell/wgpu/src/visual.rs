//! Small local colour studies for the text model and the player's own image imports.
//! No OCR, EXIF text, paths, URLs or executable data cross this boundary.
use image::{ImageFormat, ImageReader, Limits, Rgba, RgbaImage, imageops};
use std::{collections::BTreeMap, io::Cursor};

pub const ALPHABET: &[u8; 64] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz+-";

pub fn decode(bytes: &[u8], max_side: u32) -> Result<RgbaImage, &'static str> {
    let format = image::guess_format(bytes).map_err(|_| "不认识这张图片的格式。")?;
    if !matches!(
        format,
        ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::WebP
    ) {
        return Err("请使用 PNG、JPEG 或 WebP 图片。");
    }
    let mut limits = Limits::default();
    limits.max_image_width = Some(max_side);
    limits.max_image_height = Some(max_side);
    limits.max_alloc = Some(64 * 1024 * 1024);
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    reader.limits(limits);
    let image = reader.decode().map_err(|_| "图片过大或不完整。")?;
    if image.width() == 0 || image.height() == 0 {
        return Err("图片为空。");
    }
    Ok(image.into_rgba8())
}

// RGB quantization with weighted median cuts. Exact colours are preserved for
// already indexed art. Stable tie breaking makes old drafts reproducible.
#[derive(Clone, Copy)]
struct Bin {
    rgb: [u8; 3],
    weight: u32,
}
fn distance(p: [u8; 3], q: [u8; 3]) -> u32 {
    let [r, g, b] = std::array::from_fn(|i| u32::from(p[i].abs_diff(q[i])).pow(2));
    3 * r + 5 * g + 2 * b
}
fn axis(group: &[Bin]) -> (u64, usize) {
    let mut lo = [255; 3];
    let mut hi = [0; 3];
    let mut count = 0u64;
    for bin in group {
        for i in 0..3 {
            lo[i] = lo[i].min(bin.rgb[i]);
            hi[i] = hi[i].max(bin.rgb[i]);
        }
        count += bin.weight as u64;
    }
    (0..3)
        .map(|i| (count * u64::from(hi[i] - lo[i]).pow(2) * [3, 5, 2][i], i))
        .max()
        .unwrap()
}
fn palette(img: &RgbaImage, capacity: usize) -> Vec<[u8; 3]> {
    let mut counts = BTreeMap::new();
    for &Rgba([r, g, b, a]) in img.pixels() {
        if a >= 96 {
            *counts.entry([r, g, b]).or_insert(0u32) += 1;
        }
    }
    if counts.len() <= capacity {
        let mut hues: Vec<_> = counts.into_keys().collect();
        hues.sort_by_key(|&[r, g, b]| 3 * r as u32 + 6 * g as u32 + b as u32);
        return hues;
    }
    let bins: Vec<Bin> = counts
        .into_iter()
        .map(|(rgb, weight)| Bin { rgb, weight })
        .collect();
    let mut groups = vec![bins];
    while groups.len() < capacity {
        let Some((_, idx, channel)) = groups
            .iter()
            .enumerate()
            .filter(|(_, g)| g.len() > 1)
            .map(|(i, g)| {
                let (score, channel) = axis(g);
                (score, i, channel)
            })
            .max()
        else {
            break;
        };
        let group = &mut groups[idx];
        group.sort_by_key(|b| b.rgb[channel]);
        let mut sum = 0;
        let total: u32 = group.iter().map(|b| b.weight).sum();
        let i = group
            .iter()
            .position(|b| {
                sum += b.weight;
                sum * 2 >= total
            })
            .unwrap_or(0);
        let right = group.split_off((i + 1).min(group.len() - 1));
        groups.push(right);
    }
    let mut hues: Vec<[u8; 3]> = groups
        .iter()
        .map(|bins| {
            let n: u32 = bins.iter().map(|p| p.weight).sum();
            std::array::from_fn(|i| {
                ((bins.iter().map(|p| p.weight * p.rgb[i] as u32).sum::<u32>() + n / 2) / n) as u8
            })
        })
        .collect();
    hues.sort_by_key(|&[r, g, b]| 3 * r as u32 + 6 * g as u32 + b as u32);
    hues
}

pub struct Indexed {
    pub colors: Vec<[u8; 3]>,
    pub rows: Vec<String>,
    pub image: RgbaImage,
}
impl Indexed {
    pub fn manuscript(&self) -> String {
        use std::fmt::Write;
        let (w, h) = self.image.dimensions();
        let mut code = format!(
            "// 我的像素画\nfn build(){{\n    let art=free_art()\n    canvas(art,{w},{h})\n    let hues=\""
        );
        for [r, g, b] in &self.colors {
            let _ = write!(code, "{r:02X}{g:02X}{b:02X}");
        }
        code.push_str("\"\n");
        for (y, line) in self.rows.iter().enumerate() {
            if line.bytes().any(|b| b != b'.') {
                let _ = writeln!(code, "    art_line({y},hues,\"{line}\")");
            }
        }
        code.push_str("    expect(prop(focus_x(),focus_z())==0,\"这里已经有摆件了，请先选一块空地。\")\n    plant(focus_x(),focus_z(),art)\n}\n");
        code
    }
}
pub fn indexed(img: &RgbaImage, edge: u32, count: usize) -> Result<Indexed, &'static str> {
    let (w, h) = img.dimensions();
    let span = w.max(h);
    let fit = |n: u32| ((n * edge + span / 2) / span.max(1)).max(1);
    let mut out = if span <= edge {
        img.clone()
    } else {
        let (w, h) = (fit(w), fit(h));
        // Sample premultiplied colour at alpha edges to keep transparent sprites clean.
        let mut src = img.clone();
        for Rgba([r, g, b, a]) in src.pixels_mut() {
            for c in [r, g, b] {
                *c = ((u32::from(*c) * u32::from(*a) + 127) / 255) as u8;
            }
        }
        let mut small = imageops::resize(&src, w, h, imageops::FilterType::Triangle);
        for Rgba([r, g, b, a]) in small.pixels_mut() {
            if *a > 0 {
                for c in [r, g, b] {
                    *c = ((u32::from(*c) * 255 + u32::from(*a) / 2) / u32::from(*a)).min(255) as u8;
                }
            }
        }
        small
    };
    let colors = palette(&out, count.clamp(1, ALPHABET.len()));
    if colors.is_empty() {
        return Err("这张图没有可见的像素。");
    }
    let mut rows = Vec::new();
    for row in out.rows_mut() {
        let mut line = String::new();
        for px in row {
            let [r, g, b, a] = px.0;
            if a < 96 {
                *px = Rgba([0; 4]);
                line.push('.');
                continue;
            }
            let i = colors
                .iter()
                .enumerate()
                .min_by_key(|(_, c)| distance([r, g, b], **c))
                .unwrap()
                .0;
            line.push(ALPHABET[i] as char);
            let [r, g, b] = colors[i];
            *px = Rgba([r, g, b, 255]);
        }
        rows.push(line);
    }
    Ok(Indexed {
        colors,
        rows,
        image: out,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stable_transparent_palette_and_limits() {
        let img = RgbaImage::from_fn(80, 40, |x, y| {
            Rgba([x as u8, y as u8, 34, if x < 12 { 0 } else { 255 }])
        });
        let small = indexed(&img, 16, 6).unwrap();
        assert_eq!(small.image.dimensions(), (16, 8));
        assert_eq!(small.colors.len(), 6);
        assert!(
            small
                .rows
                .iter()
                .all(|line| line.starts_with("..") && line.len() == 16)
        );
        assert_eq!(indexed(&img, 16, 6).unwrap().rows, small.rows);
        assert!(indexed(&RgbaImage::new(1, 1), 16, 6).is_err());
        let exact = indexed(
            &RgbaImage::from_pixel(1, 1, Rgba([34, 55, 75, 255])),
            96,
            64,
        )
        .unwrap();
        assert_eq!(exact.colors, [[34, 55, 75]]);
        let pair = RgbaImage::from_fn(2, 1, |x, _| {
            if x == 0 {
                Rgba([0, 255, 0, 255])
            } else {
                Rgba([80, 0, 0, 255])
            }
        });
        let proof = indexed(&pair, 18, 8).unwrap();
        assert_eq!(proof.colors, [[80, 0, 0], [0, 255, 0]]);
        assert_eq!(proof.rows, ["10"]);
        let bytes = crate::thumbnail::encode(&[1, 2, 3, 255], 1, 1, (40, 20)).unwrap();
        use base64::prelude::*;
        let png = BASE64_STANDARD
            .decode(bytes.strip_prefix(crate::thumbnail::PREFIX).unwrap())
            .unwrap();
        assert!(decode(&png, 12).is_err());
        assert_eq!(decode(&png, 40).unwrap().dimensions(), (40, 20));
        assert!(decode(b"<!DOCTYPE html>", 330).is_err());
    }
}
