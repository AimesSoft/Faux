//! 系统中文字体按出现的字符填图集。常驻时只查 UV，不逐帧创建文字纹理。
use super::*;
use std::{
    ffi::c_void,
    ptr::{null, null_mut},
};
type Object = *mut c_void;
const CELL: usize = 64;
const SIDE: usize = CELL * 16;
pub(super) const SLOT: i32 = i32::MIN + 1;

#[repr(C)]
struct Point {
    x: f64,
    y: f64,
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFStringCreateWithCString(allocator: Object, s: *const i8, encoding: u32) -> Object;
    fn CFRelease(value: Object);
}
#[link(name = "CoreText", kind = "framework")]
unsafe extern "C" {
    fn CTFontCreateWithName(name: Object, size: f64, matrix: *const c_void) -> Object;
    fn CTFontGetGlyphsForCharacters(
        font: Object,
        chars: *const u16,
        glyphs: *mut u16,
        count: isize,
    ) -> bool;
    fn CTFontDrawGlyphs(
        font: Object,
        glyphs: *const u16,
        positions: *const Point,
        count: usize,
        context: Object,
    );
}
#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGColorSpaceCreateDeviceGray() -> Object;
    fn CGBitmapContextCreate(
        data: *mut u8,
        width: usize,
        height: usize,
        bits: usize,
        stride: usize,
        space: Object,
        info: u32,
    ) -> Object;
    fn CGContextSetGrayFillColor(context: Object, gray: f64, alpha: f64);
}

#[derive(Default)]
pub(super) struct Atlas {
    indices: HashMap<char, usize>,
}

impl Atlas {
    // 位图由当前调用持有，在 CGContext 释放前不移动；只提交有效的 UTF-16 数组。
    fn raster(&self) -> Vec<u8> {
        let mut pixels = vec![0; SIDE * SIDE];
        unsafe {
            let name =
                CFStringCreateWithCString(null_mut(), c"PingFangSC-Medium".as_ptr(), 0x08000100);
            let font = CTFontCreateWithName(name, 54., null());
            let space = CGColorSpaceCreateDeviceGray();
            let context = CGBitmapContextCreate(pixels.as_mut_ptr(), SIDE, SIDE, 8, SIDE, space, 0);
            CGContextSetGrayFillColor(context, 1., 1.);
            for (&ch, &i) in &self.indices {
                let mut utf16 = [0u16; 2];
                let codes = ch.encode_utf16(&mut utf16);
                let mut glyphs = [0u16; 2];
                CTFontGetGlyphsForCharacters(
                    font,
                    codes.as_ptr(),
                    glyphs.as_mut_ptr(),
                    codes.len() as isize,
                );
                let origin = Point {
                    x: (i % 16 * CELL + 5) as f64,
                    y: (SIDE - (i / 16 + 1) * CELL + 12) as f64,
                };
                CTFontDrawGlyphs(font, glyphs.as_ptr(), &origin, 1, context);
            }
            for value in [context, space, font, name] {
                CFRelease(value);
            }
        }
        pixels
            .into_iter()
            .flat_map(|a| [255, 255, 255, a])
            .collect()
    }

    pub fn prepare(&mut self, frame: &FrameCommands) -> Option<Vec<u8>> {
        let chars = || {
            frame
                .texts_2d
                .iter()
                .flat_map(|t| t.text.chars())
                .filter(|c| !c.is_ascii())
        };
        if chars().all(|ch| self.indices.contains_key(&ch)) {
            return None;
        }
        if self.indices.len() + chars().count() > 256 {
            self.indices.clear();
        }
        for ch in chars() {
            let next = self.indices.len();
            if next >= 256 {
                break;
            }
            self.indices.entry(ch).or_insert(next);
        }
        Some(self.raster())
    }

    pub fn upload(&self, renderer: &GpuRenderer, rgba: &[u8]) -> wgpu::BindGroup {
        GpuRenderer::upload_rgba_texture(
            &renderer.device,
            &renderer.queue,
            &renderer.layouts.image,
            &renderer.sampler_linear,
            SIDE as u32,
            SIDE as u32,
            rgba,
        )
    }
    pub fn emit(&self, cmd: &Text2DCmd, batches: &mut Vec<(i32, Vec<Vertex2D>)>, vw: f32, vh: f32) {
        let size = 8. * cmd.scale;
        let (mut x, mut y) = (cmd.x, cmd.y);
        for ch in cmd.text.chars() {
            if ch == '\n' {
                x = cmd.x;
                y += size * 1.3;
                continue;
            }
            if ch == '\r' {
                continue;
            }
            let (tex, uv, w) = if let Some(&i) = self.indices.get(&ch) {
                let u = (i % 16) as f32 / 16.;
                let v = (i / 16) as f32 / 16.;
                (SLOT, [u, v, u + 1. / 16., v + 1. / 16.], size)
            } else {
                (BUILTIN_FONT_SLOT, font8x8::glyph_uv(ch), size * 0.62)
            };
            if ch != ' ' {
                push_rect_2d_batch(
                    batches,
                    &Rect2DCmd {
                        x,
                        y,
                        w,
                        h: size,
                        color: cmd.color,
                        tex,
                        uv,
                    },
                    vw,
                    vh,
                );
            }
            x += w;
        }
    }
}
