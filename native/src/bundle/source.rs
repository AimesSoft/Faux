//! 已装载的基础镜像可以从不同的派生版再次导出。编译缓存和原目录的
//! 生命周期独立于该镜像。同一份文件只在持有 Rc 的线程上读取。
use super::stage_file;
use faux_pipeline::resume::digest;
use std::{
    fs,
    io::{ErrorKind, Read, Seek, Write},
    path::Path,
};

pub(crate) struct SourceImage {
    file: fs::File,
    pub(crate) hash: String,
}

impl SourceImage {
    pub(crate) fn open(path: &Path) -> Result<Self, String> {
        let mut file = fs::File::open(path).map_err(|e| e.to_string())?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes).map_err(|e| e.to_string())?;
        Ok(Self {
            file,
            hash: digest(&bytes),
        })
    }

    fn present(&self, path: &Path) -> Result<bool, String> {
        let info = match fs::symlink_metadata(path) {
            Ok(info) => info,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(e.to_string()),
        };
        if !info.is_file() || digest(&fs::read(path).map_err(|e| e.to_string())?) != self.hash {
            return Err("已有基础镜像与实际内容不一致".into());
        }
        Ok(true)
    }

    pub(crate) fn export(&self, path: &Path) -> Result<(), String> {
        if self.present(path)? {
            return Ok(());
        }
        let mut file = &self.file;
        let mut bytes = Vec::new();
        file.rewind()
            .and_then(|_| file.read_to_end(&mut bytes))
            .map_err(|e| e.to_string())?;
        if digest(&bytes) != self.hash {
            return Err("导出的基础镜像与装载时不同".into());
        }

        // 在目标目录内建立完整副本后再公布；并发导出不能替换别人的镜像。
        // 此处链接的是新副本，与原目录和构建缓存没有文件共享。
        let staged = stage_file(path, &bytes)?;
        let result = fs::hard_link(&staged, path);
        let _ = fs::remove_file(staged);
        if let Err(e) = result {
            if self.present(path)? {
                return Ok(());
            }
            if !matches!(
                e.kind(),
                ErrorKind::Unsupported | ErrorKind::PermissionDenied
            ) {
                return Err(e.to_string());
            }
            // 不支持硬链接的卷也可导出。仅在写完后才由调用者公布清单。
            let mut dst = fs::File::create_new(path).map_err(|e| e.to_string())?;
            if let Err(e) = dst.write_all(&bytes).and_then(|_| dst.sync_all()) {
                drop(dst);
                let _ = fs::remove_file(path);
                return Err(e.to_string());
            }
        }
        Ok(())
    }
}
