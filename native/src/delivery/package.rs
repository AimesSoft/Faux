//! 同一份原生基础镜像可以有多个持久化的派生版本。清单最后发布，已经分发的
//! 镜像只读，重新启动时重新校验候选、生成必要的增量实现。
use super::*;
use crate::bundle::{BUNDLE_ABI_VERSION, atomic_write};
use faux_pipeline::resume::{LOWERING_VERSION, digest};
use serde::Deserialize;
use std::{
    fs,
    io::{Read, Seek},
    path::PathBuf,
};

const FORMAT: u32 = 2;

/// 语言版本已在 Release 身份里。运行预算独立于逻辑编辑，仍须绑定到交付实例。
pub(super) fn execution_id(release: &Release, limits: ExecutionLimits, depth: u64) -> String {
    digest(&serde_json::to_vec(&(release.version(), limits.budget, limits.fuel, depth)).unwrap())
}

/// 查找标识只验证来源一致性。动态库和发布目录仍由宿主提供并信任。
pub(super) fn binding(
    release: &Release,
    limits: ExecutionLimits,
    depth: u64,
    catalog: &StaticBundle,
) -> Result<String, String> {
    let record = (
        FORMAT,
        BUNDLE_ABI_VERSION,
        LOWERING_VERSION,
        std::env::consts::OS,
        std::env::consts::ARCH,
        execution_id(release, limits, depth),
        catalog,
    );
    let fingerprint = digest(&serde_json::to_vec(&record).map_err(|e| e.to_string())?);
    Ok(format!("faux_publication_{fingerprint}"))
}

pub(super) fn verify(library: &Library, symbol: &str) -> Result<(), String> {
    library
        .symbol(symbol)
        .map(|_| ())
        .map_err(|_| "AOT 镜像与基础版本、配置或入口目录不同源".into())
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Package {
    format: u32,
    abi: String,
    lowering: String,
    os: String,
    arch: String,
    library: String,
    catalog: StaticBundle,
    base: String,
    current: String,
    budget: u64,
    fuel: u64,
    depth: u64,
}

fn library_path(dir: &Path, hash: &str) -> PathBuf {
    dir.join(format!("base-{hash}.{}", std::env::consts::DLL_EXTENSION))
}

/// 同一基础镜像的所有派生版本共用一个只读文件。缓存可以被逐出，原目录也可能已换版。
/// 基础镜像由 Rc 持有，导出都在持有者线程上进行，不需要在内存长期保留另一份机器码。
pub(super) struct SourceImage {
    file: fs::File,
    hash: String,
}

impl SourceImage {
    pub(super) fn open(path: &Path) -> Result<Self, String> {
        let mut file = fs::File::open(path).map_err(|e| e.to_string())?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes).map_err(|e| e.to_string())?;
        Ok(Self {
            file,
            hash: digest(&bytes),
        })
    }

    fn export(&self, dir: &Path) -> Result<(), String> {
        let path = library_path(dir, &self.hash);
        match fs::symlink_metadata(&path) {
            Ok(info) => {
                if !info.is_file()
                    || digest(&fs::read(&path).map_err(|e| e.to_string())?) != self.hash
                {
                    return Err("已有基础镜像与实际内容不一致".into());
                }
                return Ok(());
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.to_string()),
        }
        let mut file = &self.file;
        let mut bytes = Vec::new();
        file.rewind()
            .and_then(|_| file.read_to_end(&mut bytes))
            .map_err(|e| e.to_string())?;
        if digest(&bytes) != self.hash {
            return Err("导出的基础镜像与装载时不同".into());
        }
        atomic_write(&path, &bytes)
    }
}

impl Executable {
    /// 把当前定义和可复用的基础镜像一起保存。只携带定义与前提，不保存 JIT 地址或堆。
    pub fn export(&self, dir: &Path) -> Result<(), String> {
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let src = self
            .base
            .source
            .as_ref()
            .ok_or("静态应用单独保存 Release，重启时使用已链接目录")?;
        src.export(dir)?;
        let package = Package {
            format: FORMAT,
            abi: BUNDLE_ABI_VERSION.into(),
            lowering: LOWERING_VERSION.into(),
            os: std::env::consts::OS.into(),
            arch: std::env::consts::ARCH.into(),
            library: src.hash.clone(),
            catalog: self.base.catalog.clone(),
            base: self.base.release.encode()?,
            current: self.release.encode()?,
            budget: self.base.limits.budget,
            fuel: self.base.limits.fuel,
            depth: self.base.depth,
        };
        atomic_write(
            &dir.join("release.json"),
            &serde_json::to_vec(&package).map_err(|e| e.to_string())?,
        )
    }

    /// 构建机再发布。当前定义成为新基础，启动时所有路径都已提前编译。
    pub fn republish(&self, dir: &Path, cache: &Path) -> Result<(), String> {
        Self::build_with(
            self.release.clone(),
            self.base.limits,
            self.base.depth,
            cache,
            self.report.profile,
        )?
        .export(dir)
    }

    /// 从可信应用目录装载签名镜像。清单内的当前版本可以脱离原工程继续编辑。
    pub fn load(dir: &Path, profile: Profile) -> Result<Self, String> {
        Self::load_revision(dir, profile, None)
    }

    /// 用独立保存的定义重开时，只为要运行的版本选版，跳过目录里旧版本的增量编译。
    pub fn load_revision(
        dir: &Path,
        profile: Profile,
        current: Option<Release>,
    ) -> Result<Self, String> {
        let bytes = fs::read(dir.join("release.json")).map_err(|e| e.to_string())?;
        let pkg: Package = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
        if pkg.format != FORMAT
            || pkg.abi != BUNDLE_ABI_VERSION
            || pkg.lowering != LOWERING_VERSION
            || pkg.os != std::env::consts::OS
            || pkg.arch != std::env::consts::ARCH
        {
            return Err("发布格式、ABI 或目标平台不匹配".into());
        }
        if pkg.library.len() != 64 || !pkg.library.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("原生镜像标识无效".into());
        }
        let path = library_path(dir, &pkg.library);
        if !fs::symlink_metadata(&path)
            .map_err(|e| e.to_string())?
            .is_file()
        {
            return Err("基础镜像内容不符".into());
        }
        let source = SourceImage::open(&path)?;
        if source.hash != pkg.library {
            return Err("基础镜像内容不符".into());
        }
        let limits = ExecutionLimits {
            budget: pkg.budget,
            fuel: pkg.fuel,
        };
        let release = match current {
            Some(current) => current,
            None => Release::decode(&pkg.current)?,
        };
        let loaded = release.load_program(limits)?;
        let original = Release::decode(&pkg.base)?;
        let library = unsafe { Library::open(&path) }?;
        let symbol = binding(&original, limits, pkg.depth, &pkg.catalog)?;
        verify(&library, &symbol)?;
        let base = Rc::new(Baseline {
            pool: JitPool::for_image(symbol, profile),
            catalog: pkg.catalog,
            library: Rc::new(library),
            source: Some(source),
            release: original,
            limits,
            depth: pkg.depth,
        });
        Self::select(base, release, loaded, profile)
    }
}
