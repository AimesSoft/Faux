//! 直接编辑签出的完整源码。所有写入只落在新目录、新文件或仓库发布记录。
use super::read;
use faux::SourceFile;
use faux_pipeline::release::{
    Change, ProjectStore, Release, decode_document, project_diff, project_file_diff, validate_path,
};
use serde_json::{Value, json};
use std::{collections::BTreeMap, fs::File, io::Write, path::Path};

const USAGE: &str = "用法：faux-pipeline release project
  build 仓库 工程目录 [相对路径.fox… [--mods 扩展.fox…]]
  checkout 仓库 新草稿目录
  inspect 仓库
  preview|publish 仓库 草稿目录 [--moves 移动.json] [--edits 编辑.json]
  merge 仓库 草稿目录 新草稿目录 [--moves 移动.json] [--edits 编辑.json]
  export 仓库 新版本.json [--source | --structured]
  import 仓库 版本.json [--source] [--base 完整基础版本.json]
build 未指定路径时读取 .faux-project.json。移动表从原路径映射到新路径。
--source 只保存工程与对应记录，导入时从源码重建。--structured 另存不含工程的结构化定义。
--edits 可用编辑数组或含 base、projectRevision、edits 的变更。合并过期草稿时必须绑定当前版本。
merge 另存合并后的文件，重新检查但不发布。发布时须再给出相同的移动表和结构化编辑。";

fn pair(release: &Release) -> Value {
    json!({"version":release.version(),"projectRevision":release.project_revision()})
}

// 移动表、附加编辑和导入的归档可能在草稿目录之外，目录清点看不到它们。
#[derive(Default)]
struct PublicationInputs<'a>(Vec<(&'a Path, String)>);

impl<'a> PublicationInputs<'a> {
    fn load(&mut self, path: &'a str) -> Result<&str, String> {
        let path = Path::new(path);
        self.0.push((path, read(path)?));
        Ok(&self.0.last().unwrap().1)
    }

    fn verify(&self) -> Result<(), String> {
        for (path, text) in &self.0 {
            if read(path).as_ref() != Ok(text) {
                return Err(format!(
                    "Stale：检查期间输入文件已改变或无法读取，请重新检查 {}",
                    path.display()
                ));
            }
        }
        Ok(())
    }
}

fn inputs(root: &Path, paths: &[String]) -> Result<Vec<SourceFile>, String> {
    if paths.is_empty() {
        return ProjectStore::initial_files(root);
    }
    let mut files = vec![];
    let mut is_mod = false;
    for (i, path) in paths.iter().enumerate() {
        if path == "--mods" {
            if i == 0 || i + 1 == paths.len() || is_mod {
                return Err(USAGE.into());
            }
            is_mod = true;
            continue;
        }
        validate_path(path)?;
        files.push(SourceFile {
            path: path.clone(),
            text: read(&root.join(path))?,
            is_mod,
        });
    }
    Ok(files)
}

fn draft(
    store: &ProjectStore,
    draft: &Path,
    merged: Option<&Path>,
    publish: bool,
    mut options: &[String],
) -> Result<Value, String> {
    let mut moves = None;
    let mut edits = None;
    let mut attached = PublicationInputs::default();
    while let [flag, path, rest @ ..] = options {
        match flag.as_str() {
            "--moves" if moves.is_none() => {
                moves = Some(decode_document::<BTreeMap<String, String>>(
                    attached.load(path)?.as_bytes(),
                )?)
            }
            "--edits" if edits.is_none() => {
                edits = Some(decode_document(attached.load(path)?.as_bytes())?)
            }
            _ => return Err(USAGE.into()),
        }
        options = rest;
    }
    if !options.is_empty() {
        return Err(USAGE.into());
    }
    let (base, files) = ProjectStore::open_draft(draft)?;
    let current = store.current()?;
    let original = base.project_files()?;
    let mut report = json!({
        "base":pair(&base), "current":pair(&current), "files":project_file_diff(&original, &files)
    });
    let result = (|| -> Result<(), String> {
        let stale = base.version() != current.version()
            || base.project_revision() != current.project_revision();
        if stale {
            report["publishedFiles"] = project_file_diff(&original, &current.project_files()?);
            if merged.is_none() {
                return Err("Stale：基础程序版本或工程修订已过期，请用 merge 另存草稿".into());
            }
        }
        let extra = match edits {
            None => json!([]),
            Some(array @ Value::Array(_)) if !stale => array,
            Some(Value::Array(_)) => {
                return Err(
                    "Stale：合并过期草稿时，请用当前发布版本和工程修订重新确认附加编辑".into(),
                );
            }
            Some(object) => {
                let change: Change =
                    serde_json::from_value(object).map_err(|e| format!("变更格式错误：{e}"))?;
                if change.base() != current.version()
                    || change.project_revision() != current.project_revision()
                {
                    return Err("Stale：附加编辑的版本或工程修订已过期".into());
                }
                change.edits().clone()
            }
        };
        let combined;
        let batch = if let Some(dir) = merged {
            combined = current.merge_project(&base, &files)?;
            ProjectStore::checkout_files(&current, &combined, dir)?;
            report["draft"] = json!(dir);
            &combined
        } else {
            &files
        };
        let candidate = current.with_project_files(batch, &moves.unwrap_or_default(), &extra)?;
        report["files"] = project_diff(&current, &candidate)?;
        report["impact"] = current.impact(&candidate);
        report["version"] = json!(candidate.version());
        report["projectRevision"] = json!(candidate.project_revision());
        if publish {
            // 生成候选或等待仓库锁时，外部编辑器可能已有新保存的文件。
            store.publish_checked(Some(&base), &candidate, || {
                ProjectStore::verify_draft(draft, &base, &files)?;
                attached.verify()
            })?;
        }
        Ok(())
    })();
    if let Err(error) = result {
        if publish
            && !report["publishedFiles"].is_array()
            && let Ok(latest) = store.current()
            && (latest.version() != base.version()
                || latest.project_revision() != base.project_revision())
            && let Ok(published) = latest.project_files()
        {
            report["current"] = pair(&latest);
            report["publishedFiles"] = project_file_diff(&original, &published);
        }
        // 重绑错误附有候选位置，保留完整的结构化报告供编辑器继续处理。
        report["error"] = decode_document(error.as_bytes()).unwrap_or_else(|_| json!(error));
        println!("{report}");
        return Err(error);
    }
    Ok(report)
}

pub(super) fn run(args: &[String]) -> Result<(), String> {
    if matches!(args, [arg] if arg == "--help" || arg == "-h") {
        println!("{USAGE}");
        return Ok(());
    }
    let [op, root, args @ ..] = args else {
        return Err(USAGE.into());
    };
    let store = ProjectStore::new(root);
    let result = match (op.as_str(), args) {
        ("build", [dir, paths @ ..]) => {
            let files = inputs(Path::new(dir), paths)?;
            let candidate = Release::compile_project(&files)?;
            store.publish_checked(None, &candidate, || {
                if files != inputs(Path::new(dir), paths)? {
                    return Err("Stale：检查期间工程发生变化，请重新提交整批文件".into());
                }
                Ok(())
            })?;
            pair(&candidate)
        }
        ("inspect", []) => store.current()?.project_info()?,
        ("checkout", [dir]) => pair(&store.checkout(Path::new(dir))?),
        ("preview" | "publish", [dir, options @ ..]) => {
            draft(&store, Path::new(dir), None, op == "publish", options)?
        }
        ("merge", [dir, new, options @ ..]) => {
            draft(&store, Path::new(dir), Some(Path::new(new)), false, options)?
        }
        ("import", [file, rest @ ..]) => {
            let mut archives = PublicationInputs::default();
            let (source, base) = match rest {
                [] => (false, None),
                [flag] if flag == "--source" => (true, None),
                [flag, path] if flag == "--base" => {
                    (false, Some(Release::decode(archives.load(path)?)?))
                }
                [source, flag, path] | [flag, path, source]
                    if source == "--source" && flag == "--base" =>
                {
                    (true, Some(Release::decode(archives.load(path)?)?))
                }
                _ => return Err(USAGE.into()),
            };
            let bytes = archives.load(file)?;
            let candidate = if source {
                Release::decode_project(bytes)?
            } else {
                Release::decode(bytes)?
            };
            store.publish_checked(base.as_ref(), &candidate, || archives.verify())?;
            pair(&candidate)
        }
        ("export", [file, rest @ ..]) => {
            let current = store.current()?;
            let (version, data) = match rest {
                [] => (pair(&current), current.encode()?),
                [flag] if flag == "--source" => (pair(&current), current.encode_project()?),
                [flag] if flag == "--structured" => {
                    let bare = current.without_project();
                    (pair(&bare), bare.encode()?)
                }
                _ => return Err(USAGE.into()),
            };
            File::create_new(file)
                .and_then(|mut out| out.write_all(data.as_bytes()))
                .map_err(|e| format!("无法写入 {file}：{e}"))?;
            version
        }
        _ => return Err(USAGE.into()),
    };
    println!("{result}");
    Ok(())
}
