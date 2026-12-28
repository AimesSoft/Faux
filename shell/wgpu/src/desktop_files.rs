//! 桌面服务的数据文件。只读写宿主指定的存档目录，脚本不能传入路径。
//! 偏好是少量整数键值对。玩法层的磁盘槽使用与历史记录相同的 Faux 快照，原子落盘。
use crate::host::SessionHost;
use std::{
    collections::{BTreeMap, HashSet},
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
};

static NEXT: AtomicUsize = AtomicUsize::new(0);
const MAX_SAVE: u64 = 128 * 1024 * 1024;

fn valid_word(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 40
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
}

fn plain_file(path: &Path, limit: u64) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.is_file() && m.len() <= limit)
}

fn atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let root = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    if path.is_symlink() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    fs::create_dir_all(root)?;
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let tmp = root.join(format!(".desktop-{}-{id}.tmp", std::process::id()));
    let mut file = fs::File::create_new(&tmp)?;
    let done = (|| {
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, path)
    })();
    if done.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    done
}

fn slot_paths(root: &Path, name: &str) -> Option<[PathBuf; 2]> {
    valid_word(name).then(|| {
        [
            root.join(format!("{name}.fauxsave.json")),
            root.join(format!("{name}.fauxsave.prev.json")),
        ]
    })
}

fn keep_previous(primary: &Path, backup: &Path) {
    if !plain_file(primary, MAX_SAVE) {
        return;
    }
    let Ok(bytes) = fs::read(primary) else { return };
    // 某些用户会直接编辑 JSON。拒绝用空白或截断的文件覆盖可恢复的备份。
    let Ok(v) = serde_json::from_slice::<FileIndex>(&bytes) else {
        return;
    };
    if !v.entities.get().trim_start().starts_with('[') {
        return;
    }
    if let Err(e) = atomic(backup, &bytes) {
        eprintln!("faux-wgpu: 无法保留上一份存档 {e}");
    }
}

// 只返回指定的短文本字段与游戏缩略图。其余资源与实体只越过 JSON 边界，
// 不构建完整世界，也不允许调用方按任意资源名枚举文件内容。
#[derive(serde::Deserialize)]
struct FileIndex<'a> {
    version: u32,
    #[serde(borrow)]
    resources: Vec<ResourceIndex<'a>>,
    #[serde(borrow)]
    entities: &'a serde_json::value::RawValue,
}

#[derive(serde::Deserialize)]
struct ResourceIndex<'a> {
    name: std::borrow::Cow<'a, str>,
    #[serde(borrow)]
    value: &'a serde_json::value::RawValue,
}

#[derive(Debug, PartialEq)]
pub enum Preview {
    Missing,
    Broken,
    Legacy,
    Page(Vec<(&'static str, String)>),
}

pub fn preview(root: &Path, name: &str, previous: bool) -> Preview {
    let Some(paths) = slot_paths(root, name) else {
        return Preview::Missing;
    };
    let path = &paths[usize::from(previous)];
    if !plain_file(path, MAX_SAVE) {
        return match fs::symlink_metadata(path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Preview::Missing,
            _ => Preview::Broken,
        };
    }
    let Ok(bytes) = fs::read(path) else {
        return Preview::Broken;
    };
    let Ok(index) = serde_json::from_slice::<FileIndex<'_>>(&bytes) else {
        return Preview::Broken;
    };
    if index.version == 0 || !index.entities.get().starts_with('[') {
        return Preview::Broken;
    }
    let Some(entry) = index
        .resources
        .iter()
        .find(|r| r.name.rsplit('.').next() == Some("save_preview"))
    else {
        return Preview::Legacy;
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(entry.value.get()) else {
        return Preview::Legacy;
    };
    let Some(fields) = value["Record"]["fields"].as_array() else {
        return Preview::Legacy;
    };
    let mut result = Vec::new();
    for (key, limit) in [
        ("caption", 32),
        ("detail", 64),
        ("task", 64),
        ("map", 192),
        ("label", 24),
        ("image", 90000),
    ] {
        if let Some(line) = fields
            .iter()
            .find(|pair| pair[0].as_str() == Some(key))
            .and_then(|pair| pair[1]["Text"].as_str())
        {
            let text: String = line
                .chars()
                .filter(|ch| !ch.is_control())
                .take(limit)
                .collect();
            if key == "image"
                && !crate::thumbnail::decode(&text)
                    .is_ok_and(|v| v.width() <= 240 && v.height() <= 150)
            {
                continue;
            }
            if !text.is_empty() {
                result.push((key, text));
            }
        }
    }
    if result.iter().any(|(key, _)| *key == "caption") {
        Preview::Page(result)
    } else {
        Preview::Legacy
    }
}

#[derive(Default)]
pub struct DesktopFiles {
    recovered: HashSet<PathBuf>,
    pending: Option<WriteJob>,
}

struct WriteJob {
    primary: PathBuf,
    name: String,
    task: std::thread::JoinHandle<Result<(), String>>,
}
struct Snapshot {
    primary: PathBuf,
    backup: PathBuf,
    data: Vec<u8>,
    keep_backup: bool,
}
impl Snapshot {
    fn write(self) -> Result<(), String> {
        if self.primary.is_symlink() || self.data.len() > MAX_SAVE as usize {
            return Err("存档过大或路径无效".to_string());
        }
        if !self.keep_backup {
            keep_previous(&self.primary, &self.backup);
        }
        atomic(&self.primary, &self.data).map_err(|e| e.to_string())
    }
}
impl Drop for DesktopFiles {
    fn drop(&mut self) {
        let _ = self.complete(true);
    }
}
impl DesktopFiles {
    // The view snapshot is acquired synchronously. The worker has no session
    // reference. A conflicting operation waits for its durable acknowledgement.
    fn snapshot(&self, host: &SessionHost, name: &str) -> Result<Snapshot, String> {
        let [primary, backup] = host
            .save_dir()
            .and_then(|dir| slot_paths(dir, name))
            .ok_or("存档名无效")?;
        let keep_backup = self.recovered.contains(&primary);
        if primary.is_symlink() {
            return Err("拒绝向链接写入存档".into());
        }
        Ok(Snapshot {
            primary,
            backup,
            data: host.bookmark()?,
            keep_backup,
        })
    }
    pub fn schedule(&mut self, host: &SessionHost, name: &str) -> Result<(), String> {
        if self.pending.is_some() {
            return Err("尚有未完成的存档".to_owned());
        }
        let snapshot = self.snapshot(host, name)?;
        let primary = snapshot.primary.clone();
        let task = std::thread::Builder::new()
            .name("faux-save".into())
            .spawn(move || snapshot.write())
            .map_err(|e| e.to_string())?;
        self.pending = Some(WriteJob {
            task,
            primary,
            name: name.to_owned(),
        });
        Ok(())
    }
    pub fn complete(&mut self, wait: bool) -> Option<(String, bool)> {
        if !wait && !self.pending.as_ref()?.task.is_finished() {
            return None;
        }
        let job = self.pending.take()?;
        let result = job
            .task
            .join()
            .unwrap_or_else(|_| Err("存档线程异常".into()));
        match &result {
            Ok(()) => {
                self.recovered.remove(&job.primary);
            }
            Err(e) => eprintln!("faux-wgpu: 存档 {} 写入失败 {e}", job.name),
        }
        Some((job.name, result.is_ok()))
    }

    pub fn exists(&self, host: &SessionHost, name: &str) -> bool {
        host.save_dir()
            .and_then(|dir| slot_paths(dir, name))
            .is_some_and(|slots| slots.iter().any(|p| plain_file(p, MAX_SAVE)))
    }
    pub fn load(&mut self, host: &mut SessionHost, name: &str, previous: bool) -> i32 {
        let Some([primary, backup]) = host.save_dir().and_then(|dir| slot_paths(dir, name)) else {
            return 0;
        };
        for (number, path) in [(1, &primary), (2, &backup)] {
            if previous && number == 1 {
                continue;
            }
            if plain_file(path, MAX_SAVE)
                && let Ok(full) = path.canonicalize()
                && let Some(slot) = full.to_str()
                && host.load_save(slot).is_ok()
            {
                // 主动回看旧档时不改写两份文件。下次再存时保留本来的主档。
                if previous {
                    return 3;
                }
                if number == 2 {
                    self.recovered.insert(primary.clone());
                } else {
                    self.recovered.remove(&primary);
                }
                return number;
            }
        }
        0
    }
    pub fn save(&mut self, host: &SessionHost, name: &str) -> Result<(), String> {
        let _ = self.complete(true);
        let frame = self.snapshot(host, name)?;
        let primary = frame.primary.clone();
        frame.write()?;
        self.recovered.remove(&primary);
        Ok(())
    }
}

pub fn read_preferences(root: &Path) -> BTreeMap<String, i32> {
    let path = root.join("settings.json");
    if !plain_file(&path, 8192) {
        return BTreeMap::new();
    }
    let data = fs::read(&path)
        .ok()
        .and_then(|s| serde_json::from_slice::<serde_json::Value>(&s).ok());
    data.as_ref()
        .and_then(|v| v.as_object())
        .into_iter()
        .flatten()
        .filter_map(|(k, v)| {
            let n = i32::try_from(v.as_i64()?).ok()?;
            valid_word(k).then_some((k.to_owned(), n))
        })
        .take(32)
        .collect()
}

pub fn write_preferences(root: &Path, entries: &BTreeMap<String, i32>) -> io::Result<()> {
    if entries.len() > 32 || entries.keys().any(|k| !valid_word(k)) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let bytes = serde_json::to_vec_pretty(entries)?;
    atomic(&root.join("settings.json"), &bytes)
}

/// 相簿固定在本局的用户存档目录中，仅允许创建新照片。
pub fn save_photo(root: &Path, rgba: &[u8], width: u32, height: u32) -> io::Result<String> {
    use image::{ImageEncoder, codecs::png::PngEncoder};
    let dir = root.join("Photos");
    if dir.is_symlink()
        || width == 0
        || height == 0
        || usize::try_from(u64::from(width) * u64::from(height))
            .ok()
            .and_then(|n| n.checked_mul(4))
            != Some(rgba.len())
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    fs::create_dir_all(&dir)?;
    let when = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let name = format!("Photo-{when}-{id}.png");
    let path = dir.join(&name);
    let mut file = fs::File::create_new(&path)?;
    let saved = (|| {
        let mut writer = io::BufWriter::new(&mut file);
        PngEncoder::new(&mut writer)
            .write_image(rgba, width, height, image::ExtendedColorType::Rgba8)
            .map_err(io::Error::other)?;
        writer.flush()?;
        writer.get_ref().sync_all()
    })();
    if let Err(error) = saved {
        drop(file);
        let _ = fs::remove_file(&path);
        return Err(error);
    }
    Ok(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn temp(s: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("fx-desktop-{s}-{}", std::process::id()));
        fs::create_dir_all(&p).unwrap();
        p
    }
    #[test]
    fn album_keeps_native_pixels_and_separate_files() {
        let p = temp("photos");
        let pixels = [255, 128, 14, 255, 8, 25, 190, 255];
        let a = save_photo(&p, &pixels, 2, 1).unwrap();
        let b = save_photo(&p, &pixels, 2, 1).unwrap();
        assert_ne!(a, b);
        assert_eq!(
            image::open(p.join("Photos").join(a))
                .unwrap()
                .to_rgba8()
                .as_raw()
                .as_slice(),
            pixels
        );
        assert!(save_photo(&p, &pixels, 1, 1).is_err());
        fs::remove_dir_all(p).unwrap();
    }
    #[test]
    fn scoped_integer_settings() {
        let p = temp("settings");
        let pairs = BTreeMap::from([
            ("volume".to_string(), 50),
            ("reduce_flicker".to_string(), 1),
        ]);
        write_preferences(&p, &pairs).unwrap();
        assert_eq!(read_preferences(&p), pairs);
        assert!(write_preferences(&p, &BTreeMap::from([("../x".to_string(), 3)])).is_err());
        fs::write(
            p.join("settings.json"),
            br#"{"volume":7, "message":"test","other":3.2,"/bad":3}"#,
        )
        .unwrap();
        assert_eq!(
            read_preferences(&p),
            BTreeMap::from([("volume".to_string(), 7)])
        );
        fs::remove_dir_all(&p).unwrap();
    }
    #[test]
    fn preview_only_publishes_explicit_captions_and_handles_bad_or_old_files() {
        let root = temp("index");
        let [a, b] = slot_paths(&root, "page1").unwrap();
        assert_eq!(preview(&root, "page1", false), Preview::Missing);
        let good = serde_json::json!({"version":1,"entities":[], "resources":[
             {"name":"game.mail","value":{"Record":{"fields":[["label",{"Text":"hidden"}]]}}},
             {"name":"game.files.save_preview","value":{"Record":{"fields":[
                 ["caption", {"Text":"春\n三日"}], ["internal",{"Text":"hidden"}],
                 ["label", {"Text":"星".repeat(48)}], ["map",{"Int":"123"}]
             ]}}}
        ]});
        atomic(&a, &serde_json::to_vec(&good).unwrap()).unwrap();
        assert_eq!(
            preview(&root, "page1", false),
            Preview::Page(vec![
                ("caption", "春三日".into()),
                ("label", "星".repeat(24))
            ])
        );
        assert_eq!(preview(&root, "../page1", false), Preview::Missing);
        assert_eq!(preview(&root, "page1", true), Preview::Missing);
        atomic(&b, br#"{"version":1,"resources":[],"entities":[]}"#).unwrap();
        assert_eq!(preview(&root, "page1", true), Preview::Legacy);
        atomic(&a, b"{").unwrap();
        assert_eq!(preview(&root, "page1", false), Preview::Broken);
        assert_eq!(preview(&root, "page1", true), Preview::Legacy);
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn damaged_snapshot_does_not_overwrite_backup() {
        let p = temp("slots");
        assert!(slot_paths(&p, "../journal").is_none());
        let [a, b] = slot_paths(&p, "journal").unwrap();
        let good = br#"{"version":1,"resources":[],"entities":[]}"#;
        atomic(&a, good).unwrap();
        keep_previous(&a, &b);
        atomic(&a, b"{").unwrap();
        keep_previous(&a, &b);
        assert_eq!(fs::read(&b).unwrap(), good);
        fs::remove_dir_all(&p).unwrap();
    }
    #[cfg(unix)]
    #[test]
    fn links_cannot_replace_preferences() {
        let p = temp("links");
        let outside = p.join("untouched");
        fs::write(&outside, b"unchanged").unwrap();
        std::os::unix::fs::symlink(&outside, p.join("settings.json")).unwrap();
        assert!(write_preferences(&p, &BTreeMap::new()).is_err());
        std::os::unix::fs::symlink(&p, p.join("Photos")).unwrap();
        assert!(save_photo(&p, &[0; 4], 1, 1).is_err());
        assert_eq!(fs::read(outside).unwrap(), b"unchanged");
        fs::remove_dir_all(p).unwrap();
    }
}
