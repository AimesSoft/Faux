//! 工程发布与草稿分离。仓库只替换一个小的发布记录。草稿自带所依赖的
//! 整份基础归档，即使原仓库搬走也能继续读出共同基础与用户的改动。
use super::super::Release;
use crate::resume::digest;
use faux::SourceFile;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

const HEAD: &str = "current.json";
const BASE: &str = ".faux-base.json";
const MANIFEST: &str = ".faux-project.json";
static TEMP: AtomicU64 = AtomicU64::new(0);

#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Record {
    program: String,
    revision: String,
    archive: String,
}

impl Record {
    fn new(release: &Release, bytes: &[u8]) -> Result<Self, String> {
        Ok(Self {
            program: release.version().into(),
            revision: revision(release)?.into(),
            archive: digest(bytes),
        })
    }

    fn decode(&self, bytes: &str) -> Result<Release, String> {
        if digest(bytes.as_bytes()) != self.archive {
            return Err("发布记录与工程归档内容不一致".into());
        }
        let release = Release::decode(bytes)?;
        if release.version() != self.program || revision(&release)? != self.revision {
            return Err("发布记录与工程归档的程序版本或工程修订不一致".into());
        }
        Ok(release)
    }

    // 通常已读过完全相同的基础。旧格式重编码后可能有差异，这时重新打开并复核。
    fn confirms(&self, path: &Path, base: &Release) -> Result<bool, String> {
        if self.program != base.version() || self.revision != revision(base)? {
            return Ok(false);
        }
        let bytes = read(path)?;
        if bytes != base.encode()? || digest(bytes.as_bytes()) != self.archive {
            self.decode(&bytes)?;
        }
        Ok(true)
    }
}

fn revision(release: &Release) -> Result<&str, String> {
    release
        .project_revision()
        .ok_or_else(|| "此版本没有附带源码工程".into())
}

/// files 的次序就是编译顺序。新建工程时省略 base，签出后 base 固定为签出版本。
#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Manifest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    base: Option<Record>,
    files: Vec<Input>,
}

#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Input {
    path: String,
    #[serde(default)]
    is_mod: bool,
}

fn inventory(inputs: &[Input]) -> Result<BTreeSet<&str>, String> {
    let paths = inputs.iter().map(|input| input.path.as_str());
    super::inventory(paths.clone())?;
    let hosts = inputs.iter().take_while(|input| !input.is_mod).count();
    if hosts == 0 {
        return Err("工程需要至少一个基础模块".into());
    }
    if let Some(host) = inputs[hosts..].iter().find(|input| !input.is_mod) {
        return Err(format!("基础模块 {} 应排在扩展之前", host.path));
    }
    Ok(paths.collect())
}

fn error(path: &Path) -> impl FnOnce(io::Error) -> String + '_ {
    move |err| format!("{}：{err}", path.display())
}

fn read(path: &Path) -> Result<String, String> {
    fs::read_to_string(path).map_err(error(path))
}

fn write_new(path: &Path, data: &[u8]) -> Result<(), String> {
    let mut output = File::create_new(path).map_err(error(path))?;
    output.write_all(data).map_err(error(path))
}

#[cfg(unix)]
fn sync_dir(dir: &Path) -> io::Result<()> {
    File::open(dir)?.sync_all()
}

// 仓库内的操作都持有写锁。临时文件与目标同目录，异常退出留下的临时文件不参与读取。
fn replace(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let parent = path.parent().unwrap();
    let (temp, mut output) = loop {
        let id = TEMP.fetch_add(1, Ordering::Relaxed);
        let temp = parent.join(format!(".faux-{}-{id}.tmp", std::process::id()));
        match File::create_new(&temp) {
            Ok(file) => break (temp, file),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(error(&temp)(e)),
        }
    };
    let result = output.write_all(bytes).and_then(|_| output.sync_all());
    drop(output);
    if let Err(e) = result.and_then(|_| fs::rename(&temp, path)) {
        let _ = fs::remove_file(&temp);
        return Err(error(path)(e));
    }
    #[cfg(unix)]
    sync_dir(parent).map_err(|err| format!("{} 已保存，目录同步失败：{err}", path.display()))?;
    Ok(())
}

/// 发布记录中 S 与 P 必须同时匹配。读取不依赖锁、草稿、文件时间或本地编译缓存。
#[derive(Clone)]
pub struct ProjectStore {
    root: PathBuf,
}

impl ProjectStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    fn archive(&self, record: &Record) -> Result<PathBuf, String> {
        if record.archive.len() != 64 || !record.archive.bytes().all(|c| c.is_ascii_hexdigit()) {
            return Err("工程归档标识无效".into());
        }
        Ok(self
            .root
            .join("releases")
            .join(format!("{}.json", record.archive)))
    }

    fn head(&self) -> Result<Option<Record>, String> {
        let path = self.root.join(HEAD);
        let bytes = match fs::read(&path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            result => result.map_err(error(&path))?,
        };
        serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|e| format!("发布记录无效：{e}"))
    }

    pub fn current(&self) -> Result<Release, String> {
        let record = self.head()?.ok_or("工程尚未发布")?;
        record.decode(&read(&self.archive(&record)?)?)
    }

    // 先保存并同步独立归档，允许崩溃后复用同一内容。不扫描目录挑选“最近”版本。
    fn save_archive(&self, record: &Record, bytes: &[u8]) -> Result<(), String> {
        let path = self.archive(record)?;
        match fs::read(&path) {
            Ok(old) if old == bytes => Ok(()),
            Ok(_) => Err(format!("已有归档内容不一致：{}", path.display())),
            Err(e) if e.kind() == io::ErrorKind::NotFound => replace(&path, bytes),
            Err(e) => Err(error(&path)(e)),
        }
    }

    // 文件句柄持有发布锁，直到调用者切换记录或放弃候选。
    fn prepare(
        &self,
        base: Option<&Release>,
        candidate: &Release,
    ) -> Result<(File, Vec<u8>), String> {
        let bytes = candidate.encode()?;
        let record = Record::new(candidate, bytes.as_bytes())?;
        record.decode(&bytes)?;
        let head = serde_json::to_vec(&record).map_err(|e| e.to_string())?;
        let releases = self.root.join("releases");
        fs::create_dir_all(&releases).map_err(error(&releases))?;
        // 进程终止时内核释放锁。锁文件本身不删除，以免出现两个独立的锁。
        let path = self.root.join("publish.lock");
        let lock = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .map_err(error(&path))?;
        lock.lock().map_err(error(&path))?;
        match (base, self.head()?) {
            (None, None) => (),
            (Some(base), Some(current)) if current.confirms(&self.archive(&current)?, base)? => {
                candidate.check_project_base(base)?;
            }
            _ => return Err("Stale：基础程序版本或工程修订已过期，请保留草稿并重新比较".into()),
        }
        self.save_archive(&record, bytes.as_bytes())?;
        // 首次发布时，先保证 releases 目录自身的入口已写入，再允许记录指向其中的文件。
        #[cfg(unix)]
        if base.is_none() {
            sync_dir(&self.root).map_err(error(&self.root))?;
        }
        Ok((lock, head))
    }

    /// 首次发布传 None。此后传入生成候选时读取的基础版，竞争失败不改变当前记录。
    pub fn publish(&self, base: Option<&Release>, candidate: &Release) -> Result<(), String> {
        self.publish_checked(base, candidate, || Ok(()))
    }

    /// 输入来自仍可修改的文件时，在归档完成后、切换记录前复核同一批输入。
    /// 检查期间持有仓库写锁，检查函数只能读取输入，不能再次发布。
    pub fn publish_checked(
        &self,
        base: Option<&Release>,
        candidate: &Release,
        check: impl FnOnce() -> Result<(), String>,
    ) -> Result<(), String> {
        let (_lock, head) = self.prepare(base, candidate)?;
        check()?;
        replace(&self.root.join(HEAD), &head)
    }

    /// 等待仓库写锁期间，编辑器可能又保存了另一批内容。切换前复核，
    /// 原文件始终由编辑器管理。未采用的归档不参与恢复。
    pub fn publish_draft(
        &self,
        draft: &Path,
        base: &Release,
        files: &[SourceFile],
        candidate: &Release,
    ) -> Result<(), String> {
        self.publish_checked(Some(base), candidate, || {
            Self::verify_draft(draft, base, files)
        })
    }

    /// 签出到不存在或空的目录。已经写出的任何草稿都不会被覆盖。
    pub fn checkout(&self, draft: &Path) -> Result<Release, String> {
        let release = self.current()?;
        Self::checkout_release(&release, draft)?;
        Ok(release)
    }

    pub fn checkout_release(release: &Release, draft: &Path) -> Result<(), String> {
        Self::checkout_files(release, &release.project_files()?, draft)
    }

    /// 写到另一个目录供编辑器继续修改。即使内容未通过类型检查，也能保存整个批次。
    pub fn checkout_files(
        base: &Release,
        files: &[SourceFile],
        draft: &Path,
    ) -> Result<(), String> {
        let bytes = base.encode()?;
        let manifest = Manifest {
            base: Some(Record::new(base, bytes.as_bytes())?),
            files: files
                .iter()
                .map(|f| Input {
                    path: f.path.clone(),
                    is_mod: f.is_mod,
                })
                .collect(),
        };
        inventory(&manifest.files)?;
        let metadata = serde_json::to_vec_pretty(&manifest).map_err(|e| e.to_string())?;
        fs::create_dir_all(draft).map_err(error(draft))?;
        if fs::read_dir(draft).map_err(error(draft))?.next().is_some() {
            return Err(format!(
                "草稿目录非空，请保留已有修改并改用空目录：{}",
                draft.display()
            ));
        }
        write_new(&draft.join(BASE), bytes.as_bytes())?;
        for file in files {
            let path = draft.join(&file.path);
            let dir = path.parent().unwrap();
            fs::create_dir_all(dir).map_err(error(dir))?;
            write_new(&path, file.text.as_bytes())?;
        }
        write_new(&draft.join(MANIFEST), &metadata)
    }

    /// 草稿自带共同基础，允许读取过期草稿。是否已过期在提交时判断。
    pub fn open_draft(draft: &Path) -> Result<(Release, Vec<SourceFile>), String> {
        let (manifest, files) = read_batch(draft)?;
        let base = manifest.base.ok_or("草稿清单缺少签出时的基础版本")?;
        Ok((base.decode(&read(&draft.join(BASE))?)?, files))
    }

    /// 生成候选耗时可能较长。提交前重新确认用户交付的基础及整批文件。
    pub fn verify_draft(draft: &Path, base: &Release, files: &[SourceFile]) -> Result<(), String> {
        let (manifest, now) = read_batch(draft)?;
        let record = manifest.base.ok_or("草稿清单缺少签出时的基础版本")?;
        if now != files || !record.confirms(&draft.join(BASE), base)? {
            return Err("Stale：检查期间草稿发生变化，请重新预览".into());
        }
        Ok(())
    }

    pub fn initial_files(root: &Path) -> Result<Vec<SourceFile>, String> {
        let (manifest, files) = read_batch(root)?;
        if manifest.base.is_some() || root.join(BASE).try_exists().map_err(error(root))? {
            return Err("此目录是已签出的草稿，请基于签出版本应用修改".into());
        }
        Ok(files)
    }
}

// 提交动作标记批次结束。清单固定顺序，目录清点只用于发现遗忘登记的增删或移动。
fn collect(root: &Path) -> Result<(Manifest, Vec<SourceFile>), String> {
    let path = root.join(MANIFEST);
    let manifest: Manifest = serde_json::from_str(&read(&path)?)
        .map_err(|e| format!("工程清单 {} 无效：{e}", path.display()))?;
    let mut expected = inventory(&manifest.files)?;
    let mut dirs = vec![root.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(&dir).map_err(error(&dir))? {
            let entry = entry.map_err(error(&dir))?;
            let kind = entry.file_type().map_err(error(&dir))?;
            let path = entry.path();
            if kind.is_dir() {
                dirs.push(path);
            } else if super::source_path(&path) {
                let name = path
                    .strip_prefix(root)
                    .unwrap()
                    .to_str()
                    .ok_or("工程路径需要 UTF-8")?
                    .replace(std::path::MAIN_SEPARATOR, "/");
                if !kind.is_file() || !expected.remove(name.as_str()) {
                    return Err(format!(
                        "请检查文件并在 {MANIFEST} 中登记 {name} 和编译次序"
                    ));
                }
            }
        }
    }
    if let Some(missing) = expected.first() {
        return Err(format!("工程清单中的文件不存在：{missing}"));
    }
    let files = manifest
        .files
        .iter()
        .map(|input| {
            Ok(SourceFile {
                path: input.path.clone(),
                text: read(&root.join(&input.path))?,
                is_mod: input.is_mod,
            })
        })
        .collect::<Result<_, String>>()?;
    Ok((manifest, files))
}

fn read_batch(root: &Path) -> Result<(Manifest, Vec<SourceFile>), String> {
    let batch = collect(root)?;
    if collect(root)? != batch {
        return Err("读取期间工程文件集发生变化，请保存整批草稿后重试".into());
    }
    Ok(batch)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::{env, process, sync::Barrier, thread};

    struct Workspace(PathBuf);

    impl Workspace {
        fn new() -> Self {
            loop {
                let id = TEMP.fetch_add(1, Ordering::Relaxed);
                let root = env::temp_dir().join(format!("faux-store-{}-{id}", process::id()));
                match fs::create_dir(&root) {
                    Ok(()) => return Self(root),
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                    Err(e) => panic!("{}: {e}", root.display()),
                }
            }
        }

        fn published(&self) -> (ProjectStore, Release) {
            let store = ProjectStore::new(self.0.join("store"));
            let initial = Release::compile_project(&[source(5)]).unwrap();
            store.publish(None, &initial).unwrap();
            (store, initial)
        }
    }

    impl Drop for Workspace {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn source(value: i32) -> SourceFile {
        SourceFile {
            path: "src/服务.fox".into(),
            text: format!(
                "module service : sim\r\n// 原稿\r\nvar total: i32 = 0\r\nfn sample()->i32 {{ total += {value}; total }}\r\n"
            ),
            is_mod: false,
        }
    }

    fn edit(base: &Release, file: SourceFile) -> Release {
        base.with_project_files(&[file], &Default::default(), &json!([]))
            .unwrap()
    }

    fn check(release: &Release, expected: i32) {
        assert_eq!(release.project_files().unwrap(), [source(expected)]);
        assert_eq!(
            release
                .instantiate()
                .unwrap()
                .invoke("service::sample", &[])
                .unwrap(),
            expected
        );
    }

    #[test]
    fn checkout_preserves_legacy_paths_and_detects_new_fox_files() {
        let ws = Workspace::new();
        let mut file = source(5);
        file.path = "src/服务.fx".into();
        let base = Release::compile_project(&[file.clone()]).unwrap();
        let archive = Release::decode(&base.encode().unwrap()).unwrap();
        let draft = ws.0.join("draft");
        ProjectStore::checkout_files(&archive, &[file.clone()], &draft).unwrap();
        let (restored, files) = ProjectStore::open_draft(&draft).unwrap();
        assert_eq!(restored.project_revision(), base.project_revision());
        assert_eq!(files, [file]);
        fs::write(draft.join("addon.fox"), "module addon : sim").unwrap();
        let err = ProjectStore::open_draft(&draft).err().unwrap();
        assert!(err.contains("addon.fox"), "{err}");
    }

    #[test]
    fn manifest_covers_the_whole_batch_in_compilation_order() {
        let ws = Workspace::new();
        let root = &ws.0;
        let read = || ProjectStore::initial_files(root);
        let manifest = |files: serde_json::Value| {
            fs::write(root.join(MANIFEST), json!({"files": files}).to_string()).unwrap();
        };
        fs::create_dir(root.join("src")).unwrap();
        // 单独的点文件没有扩展名，无法作为 .fox 源码在清单中登记。
        fs::write(root.join(".fox"), "metadata").unwrap();
        let file = source(5);
        fs::write(root.join(&file.path), &file.text).unwrap();
        let host = json!({"path": file.path});
        let addon = json!({"path":"addon.fox","is_mod":true});
        manifest(json!([host, addon]));
        assert!(read().unwrap_err().contains("addon.fox"));
        fs::write(root.join("addon.fox"), "unfinished").unwrap();
        let files = read().unwrap();
        assert_eq!(files[0], file);
        assert_eq!(files[1].path, "addon.fox");
        assert!(files[1].is_mod);
        for invalid in [
            json!([]),
            json!([host]),
            json!([addon, host]),
            json!([host, host, addon]),
            json!([{"path":"../outside.fox"}, addon]),
        ] {
            manifest(invalid);
            assert!(read().is_err());
        }
        fs::rename(root.join("addon.fox"), root.join("patch.fox")).unwrap();
        manifest(json!([host, addon]));
        assert!(read().unwrap_err().contains("patch.fox"));
        manifest(json!([host, {"path":"patch.fox","is_mod":true}]));
        assert_eq!(read().unwrap()[1].path, "patch.fox");
        fs::remove_file(root.join("patch.fox")).unwrap();
        assert!(read().is_err());
        manifest(json!([host]));
        assert_eq!(read().unwrap(), [file]);
        assert!(ProjectStore::open_draft(root).is_err());
    }

    #[test]
    fn drafts_are_portable_and_can_keep_invalid_unsaved_text() {
        let ws = Workspace::new();
        let (store, base) = ws.published();
        let draft = ws.0.join("draft");
        fs::create_dir(&draft).unwrap();
        store.checkout(&draft).unwrap();
        assert!(ProjectStore::initial_files(&draft).is_err());
        let mut file = source(7);
        fs::write(draft.join(&file.path), &file.text).unwrap();
        let (_, batch) = ProjectStore::open_draft(&draft).unwrap();
        let next = edit(&base, batch[0].clone());
        ProjectStore::verify_draft(&draft, &base, &batch).unwrap();
        fs::write(draft.join(&file.path), "fn 未完成(").unwrap();
        assert!(
            ProjectStore::verify_draft(&draft, &base, &batch)
                .unwrap_err()
                .contains("Stale")
        );
        assert!(store.publish_draft(&draft, &base, &batch, &next).is_err());
        check(&store.current().unwrap(), 5);
        assert!(store.checkout(&draft).is_err());
        fs::remove_dir_all(&store.root).unwrap();
        file.text = "fn 未完成(".into();
        let (original, edited) = ProjectStore::open_draft(&draft).unwrap();
        check(&original, 5);
        assert_eq!(edited, [file]);
        ProjectStore::verify_draft(&draft, &base, &edited).unwrap();
        let copy = ws.0.join("copy");
        ProjectStore::checkout_files(&original, &edited, &copy).unwrap();
        assert_eq!(ProjectStore::open_draft(&copy).unwrap().1, edited);
        let other = next.encode().unwrap();
        fs::write(copy.join(BASE), &other).unwrap();
        assert!(ProjectStore::open_draft(&copy).is_err());
        assert!(ProjectStore::verify_draft(&copy, &base, &edited).is_err());
        let mut manifest = collect(&copy).unwrap().0;
        manifest.base.as_mut().unwrap().archive = digest(other.as_bytes());
        fs::write(copy.join(MANIFEST), serde_json::to_vec(&manifest).unwrap()).unwrap();
        assert!(ProjectStore::open_draft(&copy).is_err());
        assert!(ProjectStore::verify_draft(&copy, &base, &edited).is_err());
    }

    #[test]
    fn competing_editors_publish_only_one_successor_and_keep_both_drafts() {
        let ws = Workspace::new();
        let (store, base) = ws.published();
        for value in [7, 9] {
            let draft = ws.0.join(value.to_string());
            store.checkout(&draft).unwrap();
            let file = source(value);
            fs::write(draft.join(file.path), file.text).unwrap();
        }
        let ready = Barrier::new(2);
        let submit = |value: i32| {
            ready.wait();
            let draft = ws.0.join(value.to_string());
            let (base, files) = ProjectStore::open_draft(&draft).unwrap();
            let next = edit(&base, files[0].clone());
            store.publish_draft(&draft, &base, &files, &next)
        };
        let (a, b) = thread::scope(|scope| {
            let first = scope.spawn(|| submit(7));
            let second = submit(9);
            (first.join().unwrap(), second)
        });
        let winner = match (a, b) {
            (Ok(()), Err(e)) if e.contains("Stale") => 7,
            (Err(e), Ok(())) if e.contains("Stale") => 9,
            results => panic!("竞争发布结果异常：{results:?}"),
        };
        let current = store.current().unwrap();
        check(&current, winner);
        check(&base, 5);
        for value in [7, 9] {
            let (original, files) =
                ProjectStore::open_draft(&ws.0.join(value.to_string())).unwrap();
            check(&original, 5);
            assert_eq!(files, [source(value)]);
        }
    }

    #[test]
    fn same_program_different_text_requires_the_exact_project_base() {
        let ws = Workspace::new();
        let (store, base) = ws.published();
        let mut file = source(5);
        file.text.push_str("// 说明\r\n");
        let annotated = edit(&base, file);
        assert_eq!(base.version(), annotated.version());
        assert_ne!(base.project_revision(), annotated.project_revision());
        let stale = edit(&base, source(9));
        store.publish(Some(&base), &annotated).unwrap();
        assert!(
            store
                .publish(Some(&base), &stale)
                .unwrap_err()
                .contains("Stale")
        );
        assert!(store.publish(Some(&annotated), &stale).is_err());
        assert_eq!(
            store.current().unwrap().project_revision(),
            annotated.project_revision()
        );
        store
            .publish(Some(&annotated), &edit(&annotated, source(7)))
            .unwrap();
        check(&store.current().unwrap(), 7);
    }

    #[test]
    fn corrupted_pairs_and_partial_archives_are_never_used_or_overwritten() {
        let ws = Workspace::new();
        let (store, base) = ws.published();
        let next = edit(&base, source(7));
        let original = store.head().unwrap().unwrap();
        let old_path = store.archive(&original).unwrap();
        let next_record = Record::new(&next, next.encode().unwrap().as_bytes()).unwrap();
        let path = store.archive(&next_record).unwrap();
        fs::write(&path, b"{").unwrap();
        assert!(store.publish(Some(&base), &next).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"{");
        check(&store.current().unwrap(), 5);
        fs::remove_file(path).unwrap();
        assert!(store.publish(Some(&base), &next.without_project()).is_err());
        assert!(store.publish(None, &next).is_err());
        for field in ["program", "revision", "archive"] {
            let mut invalid = serde_json::to_value(&original).unwrap();
            invalid[field] = serde_json::to_value(&next_record).unwrap()[field].clone();
            fs::write(store.root.join(HEAD), invalid.to_string()).unwrap();
            assert!(store.current().is_err());
            assert!(store.publish(Some(&base), &next).is_err());
        }
        fs::write(
            store.root.join(HEAD),
            serde_json::to_vec(&original).unwrap(),
        )
        .unwrap();
        fs::write(&old_path, next.encode().unwrap()).unwrap();
        assert!(store.current().is_err());
        assert!(store.publish(Some(&base), &next).is_err());
    }

    #[test]
    fn process_exit_on_each_side_of_the_record_switch() {
        const CHILD: &str = "FAUX_STORE_EXIT_TEST_ROOT";
        if let Some(root) = env::var_os(CHILD) {
            let store = ProjectStore::new(root);
            let base = store.current().unwrap();
            let next = edit(&base, source(7));
            let (_lock, head) = store.prepare(Some(&base), &next).unwrap();
            if env::var_os("FAUX_STORE_SWITCH").is_some() {
                replace(&store.root.join(HEAD), &head).unwrap();
            } else {
                fs::write(
                    store.root.join(".faux-unfinished.tmp"),
                    &head[..head.len() / 2],
                )
                .unwrap();
            }
            // 不运行析构，锁必须随子进程结束而释放。
            process::exit(73);
        }

        let ws = Workspace::new();
        let (store, base) = ws.published();
        let first = store.head().unwrap().unwrap();
        let mut running = base.instantiate().unwrap();
        assert_eq!(running.invoke("service::sample", &[]).unwrap(), 5);
        let work = running.begin("request").unwrap();
        let archives = || fs::read_dir(store.root.join("releases")).unwrap().count();
        let child = thread::current().name().unwrap().to_owned();
        for switched in [false, true] {
            let mut cmd = process::Command::new(env::current_exe().unwrap());
            cmd.args(["--exact", &child])
                .env(CHILD, &store.root)
                .env_remove("FAUX_STORE_SWITCH");
            if switched {
                cmd.env("FAUX_STORE_SWITCH", "yes");
            }
            let result = cmd.output().unwrap();
            assert_eq!(result.status.code(), Some(73), "{result:?}");
            let reopened = ProjectStore::new(&store.root);
            assert_eq!(archives(), 2);
            check(&reopened.current().unwrap(), if switched { 7 } else { 5 });
            check(running.current_release().unwrap(), 5);
            assert_eq!(
                running.resume(&work, "service::sample", &[]).unwrap(),
                if switched { 15 } else { 10 }
            );
            check(
                &first
                    .decode(&read(&reopened.archive(&first).unwrap()).unwrap())
                    .unwrap(),
                5,
            );
        }
        assert!(
            store
                .publish(Some(&base), &edit(&base, source(9)))
                .unwrap_err()
                .contains("Stale")
        );
    }
}
