//! 把游戏自己的颜色缓冲区缩成可随存档携带的 PNG 数据地址。
//! 不读取桌面与文件。调用者先决定裁切宽高，像素中心对齐，保留最近邻画面。
use base64::prelude::*;
use image::{
    DynamicImage, ExtendedColorType, ImageEncoder, ImageFormat, ImageReader, Limits,
    codecs::png::PngEncoder,
};
use std::io::Cursor;

pub const PREFIX: &str = "data:image/png;base64,";
const MAX_PIXELS: u32 = 256_000;
const MAX_SIDE: u32 = 768;
const MAX_PNG: usize = 1_120_000;

fn bounded(w: u32, h: u32) -> bool {
    (1..=MAX_SIDE).contains(&w) && (1..=MAX_SIDE).contains(&h) && w * h <= MAX_PIXELS
}

pub fn dimensions(arg: &str) -> Option<(u32, u32)> {
    let (x, y) = arg.split_once('x')?;
    let size = (x.parse::<u32>().ok()?, y.parse::<u32>().ok()?);
    bounded(size.0, size.1).then_some(size)
}

pub fn encode(rgba: &[u8], width: u32, height: u32, (w, h): (u32, u32)) -> Result<String, String> {
    if !bounded(w, h)
        || width == 0
        || height == 0
        || (width as usize)
            .checked_mul(height as usize)
            .and_then(|n| n.checked_mul(4))
            != Some(rgba.len())
    {
        return Err("缩图尺寸无效".into());
    }
    let scale = (width as f64 / w as f64).min(height as f64 / h as f64);
    let x0 = (width as f64 - w as f64 * scale) * 0.5;
    let y0 = (height as f64 - h as f64 * scale) * 0.5;
    let mut rgb = Vec::with_capacity((w * h * 3) as usize);
    for y in 0..h {
        let sy = ((y0 + (y as f64 + 0.5) * scale) as u32).min(height - 1) as usize;
        for x in 0..w {
            let sx = ((x0 + (x as f64 + 0.5) * scale) as u32).min(width - 1) as usize;
            let index = (sy * width as usize + sx) * 4;
            rgb.extend_from_slice(&rgba[index..index + 3]);
        }
    }
    let mut png = Vec::new();
    PngEncoder::new(&mut png)
        .write_image(&rgb, w, h, ExtendedColorType::Rgb8)
        .map_err(|e| e.to_string())?;
    if png.len() > MAX_PNG {
        return Err("缩图文件过大".into());
    }
    let mut data = String::from(PREFIX);
    BASE64_STANDARD.encode_string(png, &mut data);
    Ok(data)
}

/// 存档可由用户编辑。读取图集前先限制编码长度、PNG 头部尺寸和解码器分配量。
pub fn decode(payload: &str) -> Result<DynamicImage, String> {
    let body = payload.strip_prefix(PREFIX).ok_or("缺少 PNG 数据头")?;
    if body.len() > MAX_PNG.div_ceil(3) * 4 {
        return Err("缩图文件过大".into());
    }
    let bytes = BASE64_STANDARD.decode(body).map_err(|e| e.to_string())?;
    if bytes.len() < 33
        || !bytes.starts_with(b"\x89PNG\r\n\x1a\n\x00\x00\x00\x0dIHDR")
        || !bounded(
            u32::from_be_bytes(bytes[16..20].try_into().unwrap()),
            u32::from_be_bytes(bytes[20..24].try_into().unwrap()),
        )
    {
        return Err("缩图的 PNG 头部无效".into());
    }
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(8 * 1024 * 1024);
    let mut reader = ImageReader::with_format(Cursor::new(bytes), ImageFormat::Png);
    reader.limits(limits);
    reader.decode().map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn center_crop_and_round_trip() {
        let rgba: Vec<_> = (0..16).flat_map(|n| [n, 100 + n, 200 + n, 255]).collect();
        let file = encode(&rgba, 8, 2, (2, 2)).unwrap();
        let img = decode(&file).unwrap().to_rgba8();
        assert_eq!(img.dimensions(), (2, 2));
        assert_eq!(
            img.as_raw().as_slice(),
            [&rgba[12..20], &rgba[44..52]].concat()
        );
        let tiny = decode(&encode(&rgba, 4, 4, (2, 2)).unwrap())
            .unwrap()
            .to_rgb8();
        assert_eq!(tiny.get_pixel(0, 0).0, [5, 105, 205]);
    }

    #[test]
    fn rejects_malformed_data_and_large_headers() {
        assert_eq!(dimensions("640x400"), Some((640, 400)));
        for size in [
            "1x-3",
            "0x10",
            "1024x1",
            "1x1024",
            "640x401",
            "65536x65536",
            "",
        ] {
            assert_eq!(dimensions(size), None);
        }
        for payload in [
            "/tmp/secret",
            "data:text/plain,hello",
            PREFIX,
            "data:image/png;base64,AAAA",
        ] {
            assert!(decode(payload).is_err());
        }
        let file = encode(&[0; 4], 1, 1, (2, 2)).unwrap();
        let mut raw = BASE64_STANDARD.decode(&file[PREFIX.len()..]).unwrap();
        raw[16..20].copy_from_slice(&u32::MAX.to_be_bytes());
        assert!(decode(&(PREFIX.to_owned() + &BASE64_STANDARD.encode(raw))).is_err());
        assert!(encode(&[1; 3], 1, 1, (1, 1)).is_err());
        assert!(encode(&[], u32::MAX, u32::MAX, (1, 1)).is_err());
    }
}
