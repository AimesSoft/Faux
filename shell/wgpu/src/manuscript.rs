//! Optional multiline pixel-font editing for desktop titles. The simulation
//! decides which actions are available. The creator VM has no access to this
//! input service, to player files, or to the clipboard.
#[path = "postcard.rs"]
mod postcard;
use crate::{protocol::HostInput, services::message};
use std::{
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    time::Instant,
};

const MAX_BYTES: usize = 24 * 1024;
const MAX_LINES: usize = 1024;
const VIEW: usize = 15;
const WIDTH: usize = 82;
const MAX_BOOKS: usize = 128;
const UNDO: usize = 36;
fn width(c: char) -> usize {
    if c.is_ascii() { 1 } else { 2 }
}
fn cells(text: &[char]) -> usize {
    text.iter().copied().map(width).sum()
}
fn clean(text: &str) -> String {
    text.replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\t', "    ")
        .chars()
        .filter(|c| {
            *c == '\n'
                || !c.is_control() && !matches!(*c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
        })
        .collect()
}
fn fits(text: &str) -> bool {
    text.len() <= MAX_BYTES && text.matches('\n').count() < MAX_LINES
}
pub fn paste(text: &str) -> Option<String> {
    if text.len() > MAX_BYTES {
        return None;
    }
    let normalized = clean(text);
    (!normalized.is_empty() && fits(&normalized)).then_some(normalized)
}

#[derive(Default, Clone)]
struct Text {
    chars: Vec<char>,
    cursor: usize,
    anchor: usize,
}
impl Text {
    fn string(&self) -> String {
        self.chars.iter().collect()
    }
    fn selected(&self) -> std::ops::Range<usize> {
        self.anchor.min(self.cursor)..self.anchor.max(self.cursor)
    }
    fn lines(&self) -> Vec<usize> {
        let mut rows = vec![0];
        rows.extend(
            self.chars
                .iter()
                .enumerate()
                .filter(|(_, c)| **c == '\n')
                .map(|(i, _)| i + 1),
        );
        rows
    }
    fn end(&self, rows: &[usize], y: usize) -> usize {
        rows.get(y + 1).map(|p| p - 1).unwrap_or(self.chars.len())
    }
    fn at(&self, rows: &[usize], y: usize, col: usize) -> usize {
        let mut pos = rows[y];
        let mut w = 0;
        while pos < self.end(rows, y) && w + width(self.chars[pos]) <= col {
            w += width(self.chars[pos]);
            pos += 1;
        }
        pos
    }
    fn pos(&self, rows: &[usize]) -> (usize, usize) {
        let y = rows.partition_point(|&i| i <= self.cursor) - 1;
        (y, cells(&self.chars[rows[y]..self.cursor]))
    }
    fn select(&mut self, to: usize, shift: bool) {
        self.cursor = to.min(self.chars.len());
        if !shift {
            self.anchor = self.cursor;
        }
    }
}
#[derive(Default)]
pub struct Manuscript {
    document: Text,
    undo: Vec<Text>,
    redo: Vec<Text>,
    top: usize,
    left: usize,
    preferred: Option<usize>,
    draw: bool,
    changed: bool,
    grant: Option<Instant>,
    library: Vec<PathBuf>,
    // Opening a preview never replaces the current draft. After confirmation
    // use exactly the selected bytes, even if the file changes in the meantime.
    invitation: Option<(usize, String)>,
    dropped: Option<(usize, postcard::Card)>,
    reveal_grant: Option<Instant>,
}
fn emit(out: &mut Vec<HostInput>, k: &str, t: &str, n: usize) {
    out.push(message(&format!("folio.{k}"), t, n as i32));
}
fn warn(out: &mut Vec<HostInput>, s: &str) {
    emit(out, "warn", s, 0)
}
impl Manuscript {
    pub fn allow_reveal(&mut self) {
        self.reveal_grant = Some(Instant::now());
    }
    // Only a native file drop or launch argument supplies this path. No script
    // accepts a path to read. A new drop cannot swap an open invitation.
    pub fn drop_photo(&mut self, path: &Path, out: &mut Vec<HostInput>) {
        if self.dropped.is_some() {
            return;
        }
        self.dropped = read_dropped(path).ok();
        if let Some((idx, _)) = &self.dropped {
            emit(out, "dropped", "", *idx)
        } else {
            warn(out, "请拖入完整的明信片或 PNG、JPEG、WebP 图片，最大 8 MiB、4096 像素。")
        }
    }
    fn preview(&mut self, card: postcard::Card, index: usize, out: &mut Vec<HostInput>) {
        self.invitation = Some((index, card.source));
        emit(out, "title", &card.title, index);
        emit(out, "front", &card.front, index);
    }
    pub fn allow_copy(&mut self) {
        self.grant = Some(Instant::now());
    }
    fn open(&mut self, code: &str, out: &mut Vec<HostInput>) {
        let src = clean(code);
        if !fits(&src) {
            warn(out, "一张图纸最多 24 KiB、1024 行。");
            return;
        }
        self.undo.clear();
        self.redo.clear();
        self.document = Text {
            chars: src.chars().collect(),
            ..Text::default()
        };
        self.left = 0;
        self.top = 0;
        self.preferred = None;
        self.draw = true;
        self.changed = true;
    }
    fn reveal(&mut self) {
        let (y, x) = self.document.pos(&self.document.lines());
        self.top = self.top.clamp((y + 1).saturating_sub(VIEW), y);
        self.left = self.left.clamp((x + 1).saturating_sub(WIDTH), x);
        if x < WIDTH {
            self.left = 0;
        }
        self.draw = true;
    }
    fn replace(&mut self, from: usize, to: usize, s: &str, out: &mut Vec<HostInput>) {
        let mut doc = self.document.clone();
        doc.chars.splice(from..to, s.chars());
        doc.select(from + s.chars().count(), false);
        if !fits(&doc.string()) {
            warn(out, "这张图纸写满了，请分成两张。");
            return;
        }
        self.undo.push(std::mem::replace(&mut self.document, doc));
        if self.undo.len() > UNDO {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.changed = true;
        self.preferred = None;
        self.reveal();
    }
    fn insert(&mut self, s: &str, out: &mut Vec<HostInput>) {
        let r = self.document.selected();
        self.replace(r.start, r.end, s, out)
    }
    fn pointer(&mut self, n: usize, shift: bool) {
        let d = &self.document;
        let rows = d.lines();
        let y = (self.top + (n / 128).min(VIEW - 1)).min(rows.len() - 1);
        let p = d.at(&rows, y, self.left + n % 128);
        self.document.select(p, shift);
        self.preferred = None;
        self.reveal();
    }
    fn key(&mut self, k: &str, n: usize, out: &mut Vec<HostInput>) {
        let cmd = n & 1 != 0;
        let shift = n & 2 != 0;
        let d = &self.document;
        let rows = d.lines();
        let (y, x) = d.pos(&rows);
        let span = d.selected();
        let c = d.cursor;
        if cmd && (k == "KeyZ" || k == "KeyY") {
            let (prev, after) = if shift || k == "KeyY" {
                (&mut self.redo, &mut self.undo)
            } else {
                (&mut self.undo, &mut self.redo)
            };
            if let Some(old) = prev.pop() {
                after.push(std::mem::replace(&mut self.document, old));
                self.changed = true;
                self.preferred = None;
                self.reveal();
            }
            return;
        }
        if cmd && k == "KeyA" {
            self.document.anchor = 0;
            self.document.cursor = self.document.chars.len();
            self.reveal();
            return;
        }
        if cmd && (k == "KeyC" || k == "KeyX") {
            if self
                .grant
                .take()
                .is_some_and(|t| t.elapsed().as_secs_f32() < 1.0)
            {
                let s = if span.is_empty() {
                    d.string()
                } else {
                    d.chars[span.clone()].iter().collect()
                };
                if arboard::Clipboard::new()
                    .and_then(|mut b| b.set_text(s))
                    .is_ok()
                {
                    if k == "KeyX" && !span.is_empty() {
                        self.insert("", out);
                    } else {
                        warn(out, "已复制原稿。");
                    }
                } else {
                    warn(out, "没能复制到剪贴板。");
                }
            }
            return;
        }
        let dest = match k {
            "Home" => {
                if cmd {
                    0
                } else {
                    rows[y]
                }
            }
            "End" => {
                if cmd {
                    d.chars.len()
                } else {
                    d.end(&rows, y)
                }
            }
            "ArrowLeft" => {
                if cmd {
                    rows[y]
                } else if !shift && !span.is_empty() {
                    span.start
                } else {
                    c.saturating_sub(1)
                }
            }
            "ArrowRight" => {
                if cmd {
                    d.end(&rows, y)
                } else if !shift && !span.is_empty() {
                    span.end
                } else {
                    c + 1
                }
            }
            "ArrowUp" | "ArrowDown" | "PageUp" | "PageDown" => {
                let hint = *self.preferred.get_or_insert(x);
                let step = if k.starts_with("Page") { VIEW - 1 } else { 1 };
                let target = if k.ends_with("Up") {
                    y.saturating_sub(step)
                } else {
                    (y + step).min(rows.len() - 1)
                };
                d.at(&rows, target, hint)
            }
            "Tab" => {
                self.insert("    ", out);
                return;
            }
            "Enter" | "NumpadEnter" => {
                let indent = d.chars[rows[y]..c]
                    .iter()
                    .take_while(|&&v| v == ' ')
                    .count();
                let more = if c > 0 && d.chars[c - 1] == '{' { 4 } else { 0 };
                self.insert(&format!("\n{}", " ".repeat((indent + more).min(96))), out);
                return;
            }
            "Backspace" | "Delete" => {
                if !span.is_empty() {
                    self.insert("", out);
                } else if k == "Backspace" && c > 0 {
                    self.replace(c - 1, c, "", out);
                } else if k == "Delete" && c < d.chars.len() {
                    self.replace(c, c + 1, "", out);
                }
                return;
            }
            _ => return,
        };
        if !k.ends_with("Up") && !k.ends_with("Down") {
            self.preferred = None;
        }
        self.document.select(dest, shift);
        self.reveal();
    }
    pub fn render(&mut self, out: &mut Vec<HostInput>) {
        if !std::mem::take(&mut self.draw) {
            return;
        }
        let d = &self.document;
        let rows = d.lines();
        let (cursor_y, cursor_x) = d.pos(&rows);
        let sel = d.selected();
        if std::mem::take(&mut self.changed) {
            emit(out, "buffer", &d.string(), 0);
        }
        emit(out, "view", "", self.top * 2048 + rows.len());
        emit(out, "column", "", self.left);
        emit(out, "cursor", "", cursor_y * 65536 + cursor_x);
        for j in 0..VIEW {
            let y = self.top + j;
            if y >= rows.len() {
                break;
            }
            let start = d.at(&rows, y, self.left);
            let end = d.at(&rows, y, self.left + WIDTH);
            let gap = self.left.saturating_sub(cells(&d.chars[rows[y]..start]));
            let code = d.chars[start..end].iter().collect::<String>();
            let line = if gap > 0 {
                code.chars().skip(1).fold(String::from(" "), |mut s, c| {
                    s.push(c);
                    s
                })
            } else {
                code
            };
            let text = line.trim_start();
            let hue = if text.starts_with("//") {
                1
            } else if text.starts_with("fn ") || text.starts_with("resource ") {
                2
            } else if text.starts_with("step(") || text.starts_with("say(") {
                3
            } else {
                0
            };
            emit(out, "line", &line, j + 32 * hue);
            if sel.start <= end && sel.end > start {
                let a = cells(&d.chars[start..sel.start.clamp(start, end)]).saturating_sub(gap);
                let b = cells(&d.chars[start..sel.end.clamp(start, end)]).saturating_sub(gap);
                emit(out, "selection", "", j * 16384 + a * 128 + b.max(a + 1));
            }
        }
    }
    pub fn dispatch(
        &mut self,
        root: Option<&Path>,
        kind: &str,
        s: &str,
        code: i32,
        out: &mut Vec<HostInput>,
    ) {
        let n = code.max(0) as usize;
        if kind == "postcard" {
            let Some(dir) = root else {
                warn(out, "当前无法保存明信片。");
                return;
            };
            match postcard::encode(s)
                .and_then(|bytes| write_unique(dir, "StarHarbor", "png", &bytes))
            {
                Ok(file) => emit(out, "sealed", &file, 0),
                Err(_) => warn(out, "没能保存明信片，请检查原稿和图纸夹。"),
            }
            return;
        }
        if s.len() > MAX_BYTES {
            warn(out, "图纸太大了。");
            return;
        }
        match kind {
            "quote" => {
                if self
                    .grant
                    .take()
                    .is_some_and(|t| t.elapsed().as_secs_f32() < 1.0)
                    && !s.is_empty()
                {
                    if arboard::Clipboard::new()
                        .and_then(|mut b| b.set_text(s.to_string()))
                        .is_ok()
                    {
                        if n > 0 {
                            emit(out, "cut", s, n)
                        } else {
                            warn(out, "已复制。")
                        }
                    } else {
                        warn(out, "没能复制到剪贴板。")
                    }
                }
            }
            "open" => self.open(s, out),
            "key" => self.key(s, n, out),
            "insert" => self.insert(&clean(s), out),
            "pick" | "drag" => self.pointer(n, kind == "drag"),
            "seek" => {
                let rows = self.document.lines();
                let y = n.saturating_sub(1).min(rows.len() - 1);
                self.document.select(rows[y], false);
                self.reveal();
            }
            "scroll" => {
                self.top = (self.top as i32 - code.clamp(-1024, 1024))
                    .clamp(0, self.document.lines().len().saturating_sub(VIEW) as i32)
                    as usize;
                self.draw = true;
            }
            "run" => {
                let source = self.document.string();
                if source.trim().is_empty() {
                    warn(out, "先写一段 Faux 吧。");
                } else {
                    emit(out, "run", &source, n);
                }
            }
            "archive" => {
                let Some(root) = root else {
                    warn(out, "当前无法将作品归档。");
                    return;
                };
                if n >= 128 || self.document.string() != s {
                    warn(out, "原稿有修改，请先导出改动或重新打开原作。");
                    return;
                }
                match export(root, s) {
                    Ok(file) => emit(out, "archived", &file, n),
                    Err(_) => warn(out, "图纸写入失败，作品仍在岛上。"),
                }
            }
            "export" => {
                let Some(root) = root else {
                    warn(out, "这里不能写出图纸。");
                    return;
                };
                match export(root, &self.document.string()) {
                    Ok(file) => emit(out, "saved", &file, 0),
                    Err(_) => warn(out, "没有写入图纸，请检查原稿和存档目录。"),
                }
            }
            "collect" => {
                if let Some((idx, card)) = self.dropped.take()
                    && root.is_some()
                    && code == 1
                {
                    self.preview(card, idx, out);
                }
            }
            "folder" => {
                if self
                    .reveal_grant
                    .take()
                    .is_some_and(|t| t.elapsed().as_secs_f32() < 1.0)
                    && root.is_some_and(|dir| reveal_folder(dir).is_ok())
                {
                    return;
                }
                warn(out, "图纸夹位于存档目录的 Blueprints 文件夹。");
            }
            "books" => {
                self.invitation = None;
                self.library = root.and_then(|path| shelf(path).ok()).unwrap_or_default();
                emit(out, "books", "", self.library.len());
                for (i, path) in self.library.iter().enumerate() {
                    if let Some(label) = path.file_stem().and_then(|s| s.to_str()) {
                        emit(out, if is_card(path) { "stamp" } else { "book" }, label, i);
                    }
                }
            }
            "take" => {
                self.invitation = None;
                if let Some(path) = self.library.get(n).filter(|p| is_card(p)) {
                    if let Some(card) = root
                        .and_then(|dir| read_document(dir, path).ok())
                        .and_then(|raw| postcard::decode(&raw).ok())
                    {
                        self.preview(card, n, out);
                    } else {
                        warn(out, "这张明信片读不出来，请使用未压缩过的原文件。");
                    }
                    return;
                }
                let src = self
                    .library
                    .get(n)
                    .and_then(|path| root.and_then(|dir| import(dir, path).ok()));
                if let Some(src) = src {
                    self.open(&src, out);
                    emit(out, "loaded", "", n);
                } else {
                    warn(out, "图纸已移动、格式错误或内容太长。");
                }
            }
            "unseal" => {
                if let Some((idx, src)) = self.invitation.take()
                    && root.is_some()
                    && idx == n
                {
                    if idx == PICTURE_SLOT {
                        emit(out, "picture", &src, idx);
                    } else {
                        self.open(&src, out);
                        emit(out, "loaded", "", n);
                    }
                } else {
                    warn(out, "请重新打开这张图片或明信片。");
                }
            }
            _ => {}
        }
    }
}

fn folder(root: &Path) -> io::Result<PathBuf> {
    let dir = root.join("Blueprints");
    if !dir.try_exists()? {
        fs::create_dir_all(&dir)?;
    }
    let meta = fs::symlink_metadata(&dir)?;
    if !meta.is_dir()
        || meta.is_symlink()
        || dir.canonicalize()? != root.canonicalize()?.join("Blueprints")
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(dir)
}
const PICTURE_SLOT: usize = MAX_BOOKS + 1;
const MAX_PICTURE: usize = 8 * 1024 * 1024;

/// Only the native file drop or explicit launch argument supplies a path. A picture and a postcard
/// follow different confirmation paths, chosen by the host, never by a title.
fn read_dropped(path: &Path) -> io::Result<(usize, postcard::Card)> {
    let extension = path.extension().and_then(|s| s.to_str()).unwrap_or("").to_ascii_lowercase();
    if !matches!(extension.as_str(), "png" | "jpg" | "jpeg" | "webp")
        || !fs::symlink_metadata(path)
            .is_ok_and(|m| m.is_file() && !m.is_symlink() && m.len() <= MAX_PICTURE as u64)
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(MAX_PICTURE as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_PICTURE {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    // Never fall back to a bitmap if a tagged card fails its integrity checks.
    if postcard::tagged(&bytes) {
        if !is_card(path) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        return postcard::decode(&bytes).map(|c| (MAX_BOOKS, c));
    }
    let raw = crate::visual::decode(&bytes, 4096).map_err(io::Error::other)?;
    let drawing = crate::visual::indexed(&raw, 96, 64).map_err(io::Error::other)?;
    let (w, h) = drawing.image.dimensions();
    let source = drawing.manuscript();
    if !fits(&source) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    // Show the exact quantized sprite, scaled by an integer. The matte is
    // only for the preview. It never becomes part of the transparent sprite.
    let scale = (568 / w).min(336 / h).min(16);
    let left = (640 - w * scale) / 2;
    let top = (400 - h * scale) / 2;
    let preview = image::RgbaImage::from_fn(640, 400, |x, y| {
        if x >= left && y >= top
            && let Some(p) = drawing.image.get_pixel_checked((x - left) / scale, (y - top) / scale)
            && p[3] > 0
        {
            return *p;
        }
        if (x / 20 + y / 20) % 2 == 0 {
            image::Rgba([185, 217, 207, 255])
        } else {
            image::Rgba([205, 231, 216, 255])
        }
    });
    let front = crate::thumbnail::encode(preview.as_raw(), 640, 400, (640, 400))
        .map_err(io::Error::other)?;
    let title = format!("{w} × {h}  ·  {} 色", drawing.colors.len());
    Ok((PICTURE_SLOT, postcard::Card { title, front, source }))
}
fn reveal_folder(root: &Path) -> io::Result<()> {
    let dir = folder(root)?;
    #[cfg(target_os = "macos")]
    let tool = PathBuf::from("/usr/bin/open");
    #[cfg(target_os = "windows")]
    let tool = PathBuf::from(std::env::var_os("SystemRoot").ok_or(io::ErrorKind::NotFound)?)
        .join("explorer.exe");
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let tool = PathBuf::from("/usr/bin/xdg-open");
    // Use an absolute executable and a single, fixed directory. No shell.
    let path = root.canonicalize()?.join("Blueprints");
    if path != dir.canonicalize()? {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    #[cfg(target_os = "windows")]
    let path = std::path::absolute(dir)?;
    let mut child = std::process::Command::new(tool).arg(path).spawn()?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}
fn is_card(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("png"))
}
fn valid(path: &Path) -> bool {
    let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
        return false;
    };
    !stem.is_empty()
        && stem.chars().count() <= 64
        && stem
            .chars()
            .all(|c| c.is_alphanumeric() || "-_ ".contains(c))
        && fs::symlink_metadata(path).is_ok_and(|m| {
            m.is_file()
                && !m.is_symlink()
                && (path.extension().is_some_and(|s| s == "fox") && m.len() <= MAX_BYTES as u64
                    || is_card(path)
                        && m.len() <= postcard::MAX_FILE as u64
                        && postcard::recognized(path))
        })
}
fn shelf(root: &Path) -> io::Result<Vec<PathBuf>> {
    let mut paths = fs::read_dir(folder(root)?)?
        .take(2048)
        .flatten()
        .map(|p| p.path())
        .filter(|v| valid(v))
        .collect::<Vec<_>>();
    paths.sort_by(|a, b| b.cmp(a));
    paths.truncate(MAX_BOOKS);
    Ok(paths)
}
fn read_document(root: &Path, path: &Path) -> io::Result<Vec<u8>> {
    if path.parent() != Some(&folder(root)?) || !valid(path) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let file = fs::File::open(path)?;
    let max = if is_card(path) {
        postcard::MAX_FILE
    } else {
        MAX_BYTES
    };
    let mut raw = Vec::new();
    file.take(max as u64 + 1).read_to_end(&mut raw)?;
    if raw.len() > max {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(raw)
}
fn import(root: &Path, path: &Path) -> io::Result<String> {
    if is_card(path) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let raw =
        String::from_utf8(read_document(root, path)?).map_err(|_| io::ErrorKind::InvalidData)?;
    let s = clean(raw.trim_start_matches('\u{feff}'));
    if !fits(&s) || s.trim().is_empty() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(s)
}
fn export(root: &Path, src: &str) -> io::Result<String> {
    if src.trim().is_empty() || !fits(src) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    write_unique(root, "island", "fox", src.as_bytes())
}
fn write_unique(root: &Path, prefix: &str, ext: &str, bytes: &[u8]) -> io::Result<String> {
    let dir = folder(root)?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    for id in 0..64 {
        let name = format!("{prefix}-{stamp}-{id:02}.{ext}");
        let path = dir.join(&name);
        match fs::File::create_new(&path) {
            Ok(mut file) => {
                let result = file.write_all(bytes).and_then(|_| file.sync_all());
                drop(file);
                if let Err(e) = result {
                    let _ = fs::remove_file(&path);
                    return Err(e);
                }
                return Ok(name);
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mixed_width_selection_and_history() {
        let mut edit = Manuscript::default();
        let out = &mut vec![];
        edit.open("fn build(){\n    猫 A\n}\n", out);
        edit.pointer(128 + 6, false);
        assert_eq!(edit.document.cursor, 17);
        edit.key("ArrowLeft", 2, out);
        edit.insert("橘猫", out);
        assert_eq!(edit.document.string(), "fn build(){\n    橘猫 A\n}\n");
        edit.key("KeyZ", 1, out);
        assert!(edit.document.string().contains("    猫 A"));
        edit.key("KeyZ", 3, out);
        edit.key("ArrowUp", 0, out);
        assert_eq!(edit.document.cursor, 8);
        edit.key("KeyA", 1, out);
        edit.insert("fn build(){", out);
        edit.key("Enter", 0, out);
        assert_eq!(edit.document.string(), "fn build(){\n    ");
        assert_eq!(paste("  猫\r\n\t狗\n").unwrap(), "  猫\n    狗\n");
        assert!(paste(&"我".repeat(9000)).is_none());
        edit.insert(&"\n".repeat(MAX_LINES), out);
        assert_eq!(edit.document.string(), "fn build(){\n    ");
    }
    #[test]
    fn own_pictures_need_confirmation_and_never_supply_code_or_paths() {
        use image::{Rgba, RgbaImage};
        let root = std::env::temp_dir().join(format!("faux-picture-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let image = RgbaImage::from_fn(24, 18, |x, _| if x < 3 { Rgba([0;4]) } else { Rgba([24,79,163,255]) });
        for extension in ["png", "jpg", "webp"] {
            let file = root.join(format!("untrusted_name.{extension}"));
            let art = image::DynamicImage::ImageRgba8(image.clone());
            if extension == "jpg" {
                art.to_rgb8().save(&file).unwrap();
            } else {
                art.save(&file).unwrap();
            }
            let (idx, card) = read_dropped(&file).unwrap();
            assert_eq!(idx, PICTURE_SLOT);
            assert!(card.source.contains("canvas(art,24,18)"));
            assert!(!card.source.contains("untrusted_name"));
            let preview = crate::thumbnail::decode(&card.front).unwrap();
            assert_eq!((preview.width(),preview.height()), (640,400));
            if extension != "jpg" {
                assert!(card.source.contains("184FA3"));
                assert!(card.source.contains("...000000"));
            }
            let mut folio = Manuscript::default();
            let mut out = vec![];
            folio.drop_photo(&file, &mut out);
            folio.dispatch(Some(&root), "collect", "", 0, &mut out);
            assert!(folio.invitation.is_none());
            folio.drop_photo(&file, &mut out);
            folio.dispatch(Some(&root), "collect", "", 1, &mut out);
            assert!(folio.document.string().is_empty());
            assert!(out.iter().all(|x| matches!(x,HostInput::Service(k,_,_) if k!="folio.picture" && k!="folio.run")));
            fs::write(&file, b"fn build(){say(\"invalid\")}").unwrap();
            folio.dispatch(Some(&root), "unseal", "", PICTURE_SLOT as i32, &mut out);
            assert!(matches!(out.last(),Some(HostInput::Service(k,s,129)) if k=="folio.picture" && *s==card.source));
            assert!(folio.document.string().is_empty());
            assert!(read_dropped(&file).is_err());
        }
        let path = root.join("damaged.png");
        let front = crate::thumbnail::encode(&[0;4],1,1,(640,400)).unwrap();
        let mut bad = postcard::encode(&format!("图片\n{front}\nfn build(){{}}")).unwrap();
        bad[72] ^= 1;
        fs::write(&path,bad).unwrap();
        assert!(read_dropped(&path).is_err());
        fs::File::create(&path).unwrap().set_len(MAX_PICTURE as u64+1).unwrap();
        assert!(read_dropped(&path).is_err());
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn preview_and_physical_drop_are_read_only_until_unsealed() {
        let root = std::env::temp_dir().join(format!("faux-drop-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let file = root.join("船长 (1).png");
        let front = crate::thumbnail::encode(&[77; 4], 1, 1, (640, 400)).unwrap();
        let write = |t: &str| {
            fs::write(
                &file,
                postcard::encode(&format!("船长\n{front}\n{t}")).unwrap(),
            )
            .unwrap()
        };
        let mut folio = Manuscript::default();
        let out = &mut vec![];
        let first = "fn build(){say(\"原稿\")}";
        write(first);
        folio.drop_photo(&file, out);
        assert_eq!(out.len(), 1);
        out.clear();
        folio.dispatch(Some(&root), "collect", "", 1, out);
        assert_eq!(out.len(), 2);
        assert!(folio.document.string().is_empty());
        write("fn build(){}");
        folio.drop_photo(&file, out);
        folio.dispatch(Some(&root), "collect", "", 0, out);
        folio.dispatch(Some(&root), "unseal", "", 128, out);
        assert_eq!(folio.document.string(), first);
        assert!(
            out.iter()
                .all(|x| matches!(x,HostInput::Service(k,_,_) if k!="folio.run"))
        );
        assert!(!root.join("Blueprints").exists());
        #[cfg(unix)]
        {
            let link = root.join("bad.png");
            std::os::unix::fs::symlink(&file, &link).unwrap();
            assert!(read_dropped(&link).is_err());
        }
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn shelf_has_no_paths_or_overwrite() {
        let root = std::env::temp_dir().join(format!("faux-ed-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let source = "fn build(){say(\"好\")}";
        let name = export(&root, source).unwrap();
        let second = export(&root, source).unwrap();
        assert_ne!(name, second);
        let dir = folder(&root).unwrap();
        fs::write(dir.join("escape.fox.bak"), source).unwrap();
        fs::write(dir.join("huge.fox"), "a".repeat(MAX_BYTES + 1)).unwrap();
        fs::write(root.join("elsewhere.fox"), source).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(root.join("elsewhere.fox"), dir.join("link.fox")).unwrap();
        assert!(import(&root, &root.join("elsewhere.fox")).is_err());
        assert_eq!(shelf(&root).unwrap().len(), 2);
        assert_eq!(import(&root, &dir.join(name)).unwrap(), source);
        fs::remove_dir_all(root).unwrap();
    }
}
