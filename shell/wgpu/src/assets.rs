//! 挂载时读完目录。程序运行期间不再访问文件系统。
use faux::code::{Tag, Value};
use faux_runtime::Value as Raw;
use sha2::{Digest, Sha256};
use std::{cell::RefCell, collections::BTreeMap, fs, path::Path, sync::Arc};

pub(crate) fn relative(path: &str) -> bool {
    !path.contains(['\\', ':', '\0']) && path.split('/').all(|s| !matches!(s, "" | "." | ".."))
}

#[derive(Debug)]
struct Pack {
    name: String,
    digest: String,
    paths: Vec<String>,
    files: BTreeMap<String, Vec<u8>>,
}

fn scan(root: &Path, dir: &Path, files: &mut BTreeMap<String, Vec<u8>>) -> std::io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let kind = entry.file_type()?;
        if kind.is_symlink() || !path.canonicalize()?.starts_with(root) {
            return Err(std::io::Error::other(format!(
                "资源包不允许链接或越界路径 {}",
                path.display()
            )));
        }
        if kind.is_dir() {
            scan(root, &path, files)?;
        } else if kind.is_file() {
            let key = path
                .strip_prefix(root)
                .unwrap()
                .to_str()
                .ok_or_else(|| std::io::Error::other("资源路径不是 UTF-8"))?;
            let key = key.replace(std::path::MAIN_SEPARATOR, "/");
            if !relative(&key) {
                return Err(std::io::Error::other("资源路径非法"));
            }
            files.insert(key, fs::read(path)?);
        } else {
            return Err(std::io::Error::other("资源包只允许普通文件和目录"));
        }
    }
    Ok(())
}

/// 便于多个后端复用同一份已挂载内容。重启使用同一快照，替换文件要重新挂载。
#[derive(Clone, Default, Debug)]
pub struct Packs(Vec<Arc<Pack>>);

impl Packs {
    pub fn mount(&mut self, name: &str, dir: &Path) -> Result<(), String> {
        if name.is_empty() || self.0.iter().any(|p| p.name == name) {
            return Err("资源包名称为空或重复".into());
        }
        let root = dir
            .canonicalize()
            .map_err(|e| format!("{}: {e}", dir.display()))?;
        let mut files = BTreeMap::new();
        scan(&root, &root, &mut files).map_err(|e| format!("{name}: {e}"))?;
        let mut hash = Sha256::new();
        for (path, content) in &files {
            for bytes in [path.as_bytes(), content] {
                hash.update((bytes.len() as u64).to_le_bytes());
                hash.update(bytes);
            }
        }
        let digest = format!("{:x}", hash.finalize());
        self.0.push(Arc::new(Pack {
            name: name.into(),
            paths: files.keys().cloned().collect(),
            files,
            digest,
        }));
        Ok(())
    }

    pub fn manifest(&self) -> impl Iterator<Item = (&str, &str)> {
        self.0.iter().map(|p| (p.name.as_str(), p.digest.as_str()))
    }

    pub(crate) fn enter(&self) -> Scope {
        Scope(ACTIVE.with(|cell| cell.replace(Some(self.clone()))))
    }
}

thread_local! { static ACTIVE: RefCell<Option<Packs>> = const { RefCell::new(None) }; }
pub(crate) struct Scope(Option<Packs>);
impl Drop for Scope {
    fn drop(&mut self) {
        ACTIVE.with(|cell| cell.replace(self.0.take()));
    }
}

fn read(name: &str, args: &[Raw]) -> Option<Raw> {
    use Raw::{Array, Text, Word};
    ACTIVE.with(|cell| {
        let active = cell.borrow();
        let packs = active.as_ref().map_or(&[][..], |p| &p.0[..]);
        let pack = match args.first() {
            Some(Word(id)) => packs.get(*id as i32 as usize),
            _ => None,
        };
        let text = |v: Option<&String>| Text(v.cloned().unwrap_or_default());
        Some(match (name, args) {
            ("pack_count", []) => Word(packs.len() as u64),
            ("pack_name", [_]) => text(pack.map(|p| &p.name)),
            ("pack_digest", [_]) => text(pack.map(|p| &p.digest)),
            ("path_count", [_]) => Word(pack.map_or(0, |p| p.paths.len()) as u64),
            ("pack_path", [_, Word(i)]) => text(pack.and_then(|p| p.paths.get(*i as i32 as usize))),
            (_, [_, Text(path), ..]) => {
                let data = pack.and_then(|p| p.files.get(path));
                let utf8 = data.and_then(|d| std::str::from_utf8(d).ok());
                match (name, args) {
                    ("asset_status", [_, _, Word(check)]) => Word(if active.is_none() {
                        4
                    } else if !relative(path) {
                        2
                    } else if data.is_none() {
                        1
                    } else if *check != 0 && utf8.is_none() {
                        3
                    } else {
                        0
                    }),
                    ("asset_text", [_, _]) => Text(utf8.unwrap_or("").into()),
                    ("asset_bytes", [_, _]) => Array(
                        data.into_iter()
                            .flatten()
                            .map(|&b| Word(b.into()))
                            .collect(),
                    ),
                    _ => return None,
                }
            }
            _ => return None,
        })
    })
}

pub(crate) fn tier2(name: &str, args: &[Raw]) -> Option<Result<Raw, String>> {
    let name = name.strip_prefix("std.assets::")?;
    Some(read(name, args).ok_or_else(|| format!("资源接口参数非法 {name}")))
}

pub(crate) fn interp(name: &str, args: &[Value]) -> Option<Value> {
    let args = args
        .iter()
        .map(|v| {
            Some(match v {
                Value::Int(n) => Raw::Word(*n as u64),
                Value::Bool(b) => Raw::Word(u64::from(*b)),
                Value::Text(t) => Raw::Text(t.clone()),
                _ => return None,
            })
        })
        .collect::<Option<Vec<_>>>()?;
    Some(match read(name, &args)? {
        Raw::Word(n) => Value::Int(n.into()),
        Raw::Text(t) => Value::Text(t),
        Raw::Array(bytes) => Value::Array(
            Tag::default(),
            bytes
                .into_iter()
                .map(|b| {
                    let Raw::Word(n) = b else { unreachable!() };
                    (Tag::default(), Value::Int(n.into()))
                })
                .collect(),
        ),
        _ => return None,
    })
}
