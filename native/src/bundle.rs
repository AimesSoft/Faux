//! AOT 预编译制品包导出与零 `clang` 百毫秒级直载。
//!
//! 将已编译的 [`AotModule`]（包含动态库文件与剥离编译期 IR/C 源码后的紧凑元数据 `bundle.json`）
//! 导出到指定目录；运行时直接校验平台/ABI/SHA-256、`finish_deserialize` 并 `Library::open`，
//! 全过程绝不调用 `find_clang()`、`program.check()`、`lower_shared_hosted()` 或 `faux_vm::compile()`。

use crate::aot::{AotArtifact, AotModule};
mod linked;
pub use linked::{StaticBundle, StaticEntry};
pub use faux_runtime::{RegionContext, RegionContextV2};
use crate::program::Image;
use crate::program::run::Library;
use faux_exec::{abi::SessionPlan, ir::Program};
use faux_pipeline::FaultMap;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::{self, OpenOptions},
    io::Write,
    path::{Component, Path, PathBuf},
    rc::Rc,
    sync::atomic::{AtomicU64, Ordering},
};

/// AOT 预编译制品包格式版本号。
pub const BUNDLE_FORMAT_VERSION: u32 = 1;
/// AOT 预编译制品包清单文件名。
pub const BUNDLE_MANIFEST_FILE: &str = "bundle.json";
/// AOT 预编译制品包 ABI 版本标识。v3 的托管入口按次接收调用数据，宿主操作包带入口编号；
/// v4 的记录按声明顺序平铺；v5 的区域内调用经会话入口槽，调用数据带调用深度；
/// v6 的数组值占一字，调用数据带帧内数组堆。
/// v9 增加宿主表操作与位置计划。新宿主仍能执行 v8 的入口，旧宿主不能识别新增操作号。
pub const BUNDLE_ABI_VERSION: &str = "faux.aot.bundle.abi.v9";

fn accepts_abi(version: &str) -> bool {
    matches!(version, BUNDLE_ABI_VERSION | "faux.aot.bundle.abi.v8")
}

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// AOT 制品包对应的执行模式。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum BundleMode {
    /// 全量 AOT（无模组，纯本体镜像）。
    FullAot,
    /// 本体 AOT + 模组 VM 混合执行模式。
    BaseAotWithModVm,
}

/// 制品包携带的应用层元数据（入口列表、模组名、纯无参枚举顺序表与故障源码映射）。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BundleMeta {
    pub systems: Vec<String>,
    pub views: Vec<String>,
    pub call_entry: Option<String>,
    pub mods: Vec<String>,
    pub unit_enums: BTreeMap<String, Vec<String>>,
    pub fault_map: FaultMap,
}

#[derive(Serialize)]
struct BundleManifestRef<'a> {
    format_version: u32,
    abi_version: &'a str,
    target_os: &'a str,
    target_arch: &'a str,
    library_file: &'a str,
    dylib_sha256: &'a str,
    mode: BundleMode,
    meta: &'a BundleMeta,
    program: &'a Program,
    image: Image,
    code: &'a faux_vm::Code,
    plan: &'a SessionPlan,
    base_ids: Option<&'a faux_runtime::RuntimeIds>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BundleManifest {
    format_version: u32,
    abi_version: String,
    target_os: String,
    target_arch: String,
    library_file: String,
    dylib_sha256: String,
    mode: BundleMode,
    meta: BundleMeta,
    program: Program,
    image: Image,
    code: faux_vm::Code,
    plan: SessionPlan,
    base_ids: Option<faux_runtime::RuntimeIds>,
}

fn validate_library_filename(name: &str) -> Result<(), String> {
    if name.is_empty() {
        return Err("制品包 library_file 不能为空".into());
    }
    if name.contains('/') || name.contains('\\') || name.contains(':') {
        return Err(format!("非法制品包动态库文件名 `{name}`：禁止路径分隔符或盘符"));
    }
    if name.chars().any(|c| c == '\0' || c.is_control()) {
        return Err(format!("非法制品包动态库文件名 `{name}`：包含控制字符"));
    }
    if name == "." || name == ".." || name.starts_with('.') {
        return Err(format!("非法制品包动态库文件名 `{name}`：不允许相对段或隐藏文件名"));
    }
    let mut comps = Path::new(name).components();
    match (comps.next(), comps.next()) {
        (Some(Component::Normal(_)), None) => Ok(()),
        _ => Err(format!("非法制品包动态库文件名 `{name}`：必须为纯单段文件名")),
    }
}

pub(crate) fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let base_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("bundle");
    let pid = std::process::id();
    let (tmp_path, mut tmp_file) = loop {
        let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let candidate = parent.join(format!(".{base_name}.tmp.{pid}.{seq}"));
        match OpenOptions::new().write(true).create_new(true).open(&candidate) {
            Ok(file) => break (candidate, file),
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => {
                return Err(format!("无法创建临时文件 `{}`：{err}", candidate.display()));
            }
        }
    };
    let write_res = (|| -> std::io::Result<()> {
        tmp_file.write_all(bytes)?;
        tmp_file.sync_all()?;
        Ok(())
    })();
    drop(tmp_file);
    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("写入临时文件 `{}` 失败：{err}", tmp_path.display()));
    }
    if let Err(err) = fs::rename(&tmp_path, path) {
        if path.exists() {
            let _ = fs::remove_file(path);
            if let Err(err2) = fs::rename(&tmp_path, path) {
                let _ = fs::remove_file(&tmp_path);
                return Err(format!(
                    "无法替换目标文件 `{}`：{err} / {err2}",
                    path.display()
                ));
            }
        } else {
            let _ = fs::remove_file(&tmp_path);
            return Err(format!("无法移动文件到 `{}`：{err}", path.display()));
        }
    }
    Ok(())
}

impl AotModule {
    /// 将当前已编译的 AOT 模块导出为可零 `clang` 直载的预编译制品包目录。
    ///
    /// 目录产出：
    /// - `program.<DLL_EXTENSION>`：预编译动态库；
    /// - `bundle.json`：紧凑格式清单（已剥离 `Image.ll` 与 `Lowering.source` 编译期文本）。
    pub fn export_bundle(&self, dir: &Path, meta: &BundleMeta) -> Result<PathBuf, String> {
        fs::create_dir_all(dir)
            .map_err(|err| format!("无法创建制品包目录 `{}`：{err}", dir.display()))?;
        let library_file = format!("program.{}", std::env::consts::DLL_EXTENSION);
        let dst_lib = dir.join(&library_file);

        let lib_bytes = fs::read(&self.artifact().path).map_err(|err| {
            format!(
                "无法读取已编译动态库 `{}`：{err}",
                self.artifact().path.display()
            )
        })?;
        let dylib_sha256 = faux_pipeline::resume::digest(&lib_bytes);
        atomic_write(&dst_lib, &lib_bytes)?;

        let stripped_image = self.image().stripped_for_bundle();
        let manifest = BundleManifestRef {
            format_version: BUNDLE_FORMAT_VERSION,
            abi_version: BUNDLE_ABI_VERSION,
            target_os: std::env::consts::OS,
            target_arch: std::env::consts::ARCH,
            library_file: &library_file,
            dylib_sha256: &dylib_sha256,
            mode: self.mode(),
            meta,
            program: self.program(),
            image: stripped_image,
            code: self.code(),
            plan: self.plan(),
            base_ids: self.image().base_ids(),
        };
        let manifest_bytes = serde_json::to_vec(&manifest)
            .map_err(|err| format!("序列化制品包清单失败：{err}"))?;
        let manifest_path = dir.join(BUNDLE_MANIFEST_FILE);
        atomic_write(&manifest_path, &manifest_bytes)?;
        Ok(manifest_path)
    }

    /// 零 `clang` 直载预编译 AOT 制品包。
    ///
    /// 严格校验 `format_version`、`abi_version`、`target_os`、`target_arch`、`library_file` 安全单段名与
    /// `dylib_sha256`，然后调用 `Code::finish_deserialize` 并直接 `Library::open` 装载，
    /// 全过程不调用 `clang`、`program.check()`、`lower_shared_hosted()` 或 `faux_vm::compile()`。
    pub fn load_bundle(dir: &Path) -> Result<(Self, BundleMeta), String> {
        let canonical_dir = fs::canonicalize(dir)
            .map_err(|err| format!("无法定位制品包目录 `{}`：{err}", dir.display()))?;
        if !canonical_dir.is_dir() {
            return Err(format!("制品包路径 `{}` 不是目录", dir.display()));
        }

        let manifest_path = canonical_dir.join(BUNDLE_MANIFEST_FILE);
        let manifest_bytes = fs::read(&manifest_path).map_err(|err| {
            format!(
                "无法读取制品包清单 `{}`：{err}",
                manifest_path.display()
            )
        })?;
        let mut manifest: BundleManifest = serde_json::from_slice(&manifest_bytes)
            .map_err(|err| format!("解析制品包清单失败：{err}"))?;

        if manifest.format_version != BUNDLE_FORMAT_VERSION {
            return Err(format!(
                "不支持的制品包格式版本：{}（期望 {}）",
                manifest.format_version, BUNDLE_FORMAT_VERSION
            ));
        }
        if !accepts_abi(&manifest.abi_version) {
            return Err(format!(
                "制品包 ABI 版本不匹配：`{}`（期望 `{}`）",
                manifest.abi_version, BUNDLE_ABI_VERSION
            ));
        }
        if manifest.target_os != std::env::consts::OS {
            return Err(format!(
                "制品包目标操作系统不匹配：`{}`（当前平台 `{}`）",
                manifest.target_os,
                std::env::consts::OS
            ));
        }
        if manifest.target_arch != std::env::consts::ARCH {
            return Err(format!(
                "制品包目标架构不匹配：`{}`（当前平台 `{}`）",
                manifest.target_arch,
                std::env::consts::ARCH
            ));
        }
        validate_library_filename(&manifest.library_file)?;

        let lib_path = canonical_dir.join(&manifest.library_file);
        let lib_meta = fs::symlink_metadata(&lib_path).map_err(|err| {
            format!("无法访问制品包动态库 `{}`：{err}", lib_path.display())
        })?;
        if lib_meta.file_type().is_symlink() || lib_meta.is_dir() {
            return Err(format!(
                "拒绝加载非法或符号链接动态库 `{}`",
                lib_path.display()
            ));
        }
        let canonical_lib = fs::canonicalize(&lib_path).map_err(|err| {
            format!("无法解析制品包动态库路径 `{}`：{err}", lib_path.display())
        })?;
        if !canonical_lib.starts_with(&canonical_dir) {
            return Err(format!(
                "制品包动态库路径 `{}` 逃逸出制品包目录",
                canonical_lib.display()
            ));
        }

        let lib_bytes = fs::read(&canonical_lib).map_err(|err| {
            format!(
                "无法读取制品包动态库 `{}`：{err}",
                canonical_lib.display()
            )
        })?;
        let actual_sha = faux_pipeline::resume::digest(&lib_bytes);
        if actual_sha != manifest.dylib_sha256 {
            return Err(format!(
                "制品包动态库 SHA-256 校验失败：期望 `{}`，实际 `{actual_sha}`",
                manifest.dylib_sha256
            ));
        }

        manifest.image.recheck_guard_locals(&manifest.program, &mut Vec::new());
        manifest.code.finish_deserialize(manifest.base_ids);
        let library = unsafe { Library::open(&canonical_lib) }?;
        let artifact = AotArtifact {
            library: Rc::new(library),
            path: canonical_lib,
            cache_hit: true,
        };
        let module = AotModule::from_bundle_parts(
            manifest.program,
            manifest.image,
            artifact,
            manifest.code,
            manifest.plan,
            manifest.mode,
        );
        Ok((module, manifest.meta))
    }
}
