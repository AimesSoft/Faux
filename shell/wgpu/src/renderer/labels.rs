//! 清晰文字：整行交给系统排版，按物理像素栅格化成一张小贴图，用到时常驻，久不用就丢。
use super::*;
use crate::protocol::{LabelAt, LabelCmd};
use std::rc::Rc;

/// 每行贴图占一个外壳保留的槽位，从这里往上编号。
const FIRST_SLOT: i32 = i32::MIN + 16;
/// 多少帧没有出现就释放。
const KEEP: u64 = 240;

/// 一行文字的覆盖率位图：物理像素尺寸、排版宽度和基线上下的高度。
struct Bitmap {
    size: [u32; 2],
    width: f32,
    line: f32,
    coverage: Vec<u8>,
}

struct Line {
    slot: i32,
    /// 贴图与排版的尺寸，单位都是字号。
    size: [f32; 2],
    width: f32,
    step: f32,
    used: u64,
}

/// 字体、物理字号和文本。
type Key = (bool, u32, Rc<str>);

#[derive(Default)]
pub(super) struct Labels {
    lines: HashMap<Key, Option<Line>>,
    next: i32,
    free: Vec<i32>,
    frame: u64,
}

/// 字的四周多留几个像素，斜体与带钩的笔画不会被裁掉。
const PAD: u32 = 3;

impl Labels {
    pub fn begin(&mut self, textures: &mut HashMap<i32, wgpu::BindGroup>) {
        self.frame += 1;
        let (frame, free) = (self.frame, &mut self.free);
        self.lines.retain(|_, line| {
            let Some(line) = line else { return true };
            let keep = line.used + KEEP > frame;
            if !keep {
                textures.remove(&line.slot);
                free.push(line.slot);
            }
            keep
        });
        // 栅格化失败的记录没有贴图，攒多了整批清掉。
        if self.lines.len() > 4096 {
            self.lines.retain(|_, line| line.is_some());
        }
    }

    /// 摆好一条文字的各行；`ratio` 是一个逻辑像素有几个物理像素。
    pub fn lay(
        &mut self,
        gpu: &GpuRenderer,
        added: &mut Vec<(i32, wgpu::BindGroup)>,
        cmd: &LabelCmd,
        at: [f32; 2],
        out: &mut Vec<Rect2DCmd>,
    ) {
        let ratio = gpu.width as f32 / gpu.logical_width;
        let pixels = (cmd.size * ratio).round().clamp(4., 512.) as u32;
        let (share, middle) = match cmd.at {
            LabelAt::Screen(_, share) => (share, false),
            LabelAt::World(_) => (0.5, true),
        };
        let rows = cmd.text.split('\n').count() as f32;
        let mut y = at[1];
        for (i, text) in cmd.text.split('\n').enumerate() {
            let text = text.trim_end_matches('\r');
            let key = (cmd.serif, pixels, Rc::from(text));
            let line = self.lines.entry(key).or_insert_with(|| {
                let bitmap = raster(text, pixels, cmd.serif)?;
                let slot = self.free.pop().unwrap_or_else(|| {
                    self.next += 1;
                    FIRST_SLOT + self.next
                });
                let rgba: Vec<u8> = bitmap.coverage.iter().flat_map(|&a| [255, 255, 255, a]).collect();
                let [w, h] = bitmap.size;
                added.push((
                    slot,
                    GpuRenderer::upload_rgba_texture(
                        &gpu.device, &gpu.queue, &gpu.layouts.image, &gpu.sampler_linear, w, h, &rgba,
                    ),
                ));
                let unit = pixels as f32;
                Some(Line {
                    slot,
                    size: [w as f32 / unit, h as f32 / unit],
                    width: bitmap.width / unit,
                    step: bitmap.line / unit,
                    used: 0,
                })
            });
            // 没有系统字体时按内置位图的等宽格子排。
            let (width, step) = match line {
                Some(line) => (line.width, line.step),
                None => (text.chars().count() as f32, 1.25),
            };
            if i == 0 && middle {
                y -= rows * step * cmd.size * 0.5;
            }
            let x = at[0] - width * cmd.size * share;
            if let Some(line) = line {
                line.used = self.frame;
                let pad = PAD as f32 / pixels as f32 * cmd.size;
                // 左上角对齐到物理像素，静止的字没有发虚的边。
                let snap = |v: f32| (v * ratio).round() / ratio;
                out.push(Rect2DCmd {
                    x: snap(x) - pad,
                    y: snap(y) - pad,
                    w: line.size[0] * cmd.size,
                    h: line.size[1] * cmd.size,
                    color: cmd.color,
                    tex: line.slot,
                    uv: [0., 0., 1., 1.],
                });
            } else {
                for (k, ch) in text.chars().enumerate().filter(|(_, ch)| *ch != ' ') {
                    out.push(Rect2DCmd {
                        x: x + k as f32 * cmd.size,
                        y,
                        w: cmd.size,
                        h: cmd.size,
                        color: cmd.color,
                        tex: BUILTIN_FONT_SLOT,
                        uv: font8x8::glyph_uv(ch),
                    });
                }
            }
            y += step * cmd.size;
        }
    }
}

#[cfg(not(target_vendor = "apple"))]
fn raster(_text: &str, _pixels: u32, _serif: bool) -> Option<Bitmap> {
    None
}

#[cfg(target_vendor = "apple")]
use apple::raster;

#[cfg(target_vendor = "apple")]
mod apple {
    use super::{Bitmap, PAD};
    use std::ffi::{CStr, c_char, c_void};
    use std::ptr::{null, null_mut};
    type Ref = *mut c_void;

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        static kCFBooleanTrue: Ref;
        static kCFTypeDictionaryKeyCallBacks: c_void;
        static kCFTypeDictionaryValueCallBacks: c_void;
        fn CFStringCreateWithBytes(alloc: Ref, bytes: *const u8, len: isize, encoding: u32, external: u8) -> Ref;
        fn CFDictionaryCreate(
            alloc: Ref, keys: *const Ref, values: *const Ref, count: isize, on_key: *const c_void, on_value: *const c_void,
        ) -> Ref;
        fn CFAttributedStringCreate(alloc: Ref, text: Ref, attributes: Ref) -> Ref;
        fn CFStringGetCString(text: Ref, out: *mut c_char, size: isize, encoding: u32) -> u8;
        fn CFRelease(value: Ref);
    }
    #[link(name = "CoreText", kind = "framework")]
    unsafe extern "C" {
        static kCTFontAttributeName: Ref;
        static kCTForegroundColorFromContextAttributeName: Ref;
        fn CTFontCreateWithName(name: Ref, size: f64, matrix: *const c_void) -> Ref;
        fn CTFontCopyPostScriptName(font: Ref) -> Ref;
        fn CTLineCreateWithAttributedString(text: Ref) -> Ref;
        fn CTLineGetTypographicBounds(line: Ref, up: *mut f64, down: *mut f64, gap: *mut f64) -> f64;
        fn CTLineDraw(line: Ref, context: Ref);
    }
    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGColorSpaceCreateDeviceGray() -> Ref;
        fn CGBitmapContextCreate(
            data: *mut u8, width: usize, height: usize, bits: usize, stride: usize, space: Ref, info: u32,
        ) -> Ref;
        fn CGContextSetGrayFillColor(context: Ref, gray: f64, alpha: f64);
        fn CGContextSetTextPosition(context: Ref, x: f64, y: f64);
    }
    const UTF8: u32 = 0x0800_0100;

    /// 用完即还的 Core Foundation 对象。
    struct Owned(Ref);
    impl Owned {
        fn new(value: Ref) -> Option<Self> {
            (!value.is_null()).then_some(Self(value))
        }
    }
    impl Drop for Owned {
        fn drop(&mut self) {
            unsafe { CFRelease(self.0) }
        }
    }

    fn string(text: &str) -> Option<Owned> {
        Owned::new(unsafe { CFStringCreateWithBytes(null_mut(), text.as_ptr(), text.len() as isize, UTF8, 0) })
    }

    /// 依次试各个字体；系统没有的名字会换成别的字体，按名字认出来跳过。
    fn font(size: f64, serif: bool) -> Option<Owned> {
        let names: &[&str] = if serif {
            &["STSongti-SC-Regular", "STSong", "TimesNewRomanPSMT"]
        } else {
            &["PingFangSC-Medium", "HelveticaNeue"]
        };
        for name in names {
            let made = Owned::new(unsafe { CTFontCreateWithName(string(name)?.0, size, null()) })?;
            let mut real = [0 as c_char; 128];
            unsafe {
                let actual = Owned::new(CTFontCopyPostScriptName(made.0))?;
                CFStringGetCString(actual.0, real.as_mut_ptr(), 128, UTF8);
                if CStr::from_ptr(real.as_ptr()).to_str() == Ok(*name) {
                    return Some(made);
                }
            }
        }
        Owned::new(unsafe { CTFontCreateWithName(string("Helvetica")?.0, size, null()) })
    }

    pub(super) fn raster(text: &str, pixels: u32, serif: bool) -> Option<Bitmap> {
        // 各对象都由当前函数持有；位图在上下文释放之前不移动。
        unsafe {
            let font = font(pixels as f64, serif)?;
            let keys = [kCTFontAttributeName, kCTForegroundColorFromContextAttributeName];
            let values = [font.0, kCFBooleanTrue];
            let attributes = Owned::new(CFDictionaryCreate(
                null_mut(),
                keys.as_ptr(),
                values.as_ptr(),
                2,
                &raw const kCFTypeDictionaryKeyCallBacks,
                &raw const kCFTypeDictionaryValueCallBacks,
            ))?;
            let content = Owned::new(CFAttributedStringCreate(null_mut(), string(text)?.0, attributes.0))?;
            let line = Owned::new(CTLineCreateWithAttributedString(content.0))?;
            let (mut up, mut down, mut gap) = (0., 0., 0.);
            let width = CTLineGetTypographicBounds(line.0, &mut up, &mut down, &mut gap);
            let size = [(width.ceil() as u32 + 2 * PAD).min(4096), (up + down).ceil() as u32 + 2 * PAD];
            let [w, h] = size.map(|v| v as usize);
            let mut coverage = vec![0u8; w * h];
            let space = Owned::new(CGColorSpaceCreateDeviceGray())?;
            let context = Owned::new(CGBitmapContextCreate(coverage.as_mut_ptr(), w, h, 8, w, space.0, 0))?;
            CGContextSetGrayFillColor(context.0, 1., 1.);
            // 上下文原点在左下角，行内基线落在下沿往上 down 处。
            CGContextSetTextPosition(context.0, PAD as f64, PAD as f64 + down.ceil());
            CTLineDraw(line.0, context.0);
            drop(context);
            Some(Bitmap { size, width: width as f32, line: (up + down + gap) as f32, coverage })
        }
    }

    #[cfg(test)]
    #[test]
    fn a_line_of_mixed_text_has_ink_and_a_sensible_size() {
        let one = raster("月", 40, false).unwrap();
        let both = raster("月 Moon", 40, true).unwrap();
        assert!(one.coverage.iter().any(|&a| a > 200));
        assert!(both.coverage.iter().any(|&a| a > 200));
        assert!((one.width - 40.).abs() < 4. && both.width > one.width * 2.);
        // 四周的留白没有被笔画占满。
        let w = one.size[0] as usize;
        assert!(one.coverage[..w].iter().all(|&a| a == 0));
    }
}
