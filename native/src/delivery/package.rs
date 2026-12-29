//! 同一份原生基础镜像可以有多个持久化的派生版本。清单最后发布，已经分发的
//! 镜像只读，重新启动时重新校验候选、生成必要的增量实现。
use super::*;
use crate::bundle::{accepts_abi, atomic_write};
use faux_pipeline::resume::{LOWERING_VERSION, digest};
use serde::Deserialize;
use std::{fs, path::PathBuf};

const FORMAT: u32 = 2;

/// 语言版本已在 Release 身份里。预算属于执行配置。源码修订另行核对，
/// 仅修改注释的工程可以继续使用同一个签名镜像和执行计划。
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
        catalog.abi(),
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

/// 工程随当前定义一起保存。清单单独固定 P 和 S，防止把另一份语义等价的
/// 工程误作本次发布的源码。旧的纯结构化发布物没有此项。
#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Project {
    version: String,
    project_revision: String,
}

impl Project {
    fn of(release: &Release) -> Option<Self> {
        let revision = release.project_revision()?;
        Some(Self {
            version: release.version().into(),
            project_revision: revision.into(),
        })
    }
}

fn published(current: &str, project: Option<Project>) -> Result<Release, String> {
    let release = Release::decode(current)?;
    if project != Project::of(&release) {
        return Err("发布清单与当前定义的程序版本或工程修订不一致".into());
    }
    Ok(release)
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    project: Option<Project>,
    budget: u64,
    fuel: u64,
    depth: u64,
}

fn library_path(dir: &Path, hash: &str) -> PathBuf {
    dir.join(format!("base-{hash}.{}", std::env::consts::DLL_EXTENSION))
}

/// 从发布目录读取的可编辑版本与执行配置。机器码目录和镜像只供原生装载器使用。
pub struct Publication {
    pub release: Release,
    pub limits: ExecutionLimits,
    pub depth: u64,
}

impl Publication {
    /// 可跨目标平台检查和构建。按发布格式读取定义，重新验证类型、绑定与来源。
    /// 不读取旧镜像，不验证它能否执行。检查执行计划请用 Executable::load。
    pub fn read(dir: &Path) -> Result<Self, String> {
        #[derive(Deserialize)]
        struct Definitions {
            format: u32,
            current: String,
            project: Option<Project>,
            budget: u64,
            fuel: u64,
            depth: u64,
        }
        let bytes = fs::read(dir.join("release.json")).map_err(|e| e.to_string())?;
        let data: Definitions = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
        if data.format != FORMAT {
            return Err("发布格式不匹配".into());
        }
        Ok(Self {
            release: published(&data.current, data.project)?,
            limits: ExecutionLimits {
                budget: data.budget,
                fuel: data.fuel,
            },
            depth: data.depth,
        })
    }

    /// 供版本编辑工具读取，不含任何机器码和运行状态。
    pub fn archive(&self, path: &Path) -> Result<(), String> {
        atomic_write(path, self.release.encode()?.as_bytes())
    }

    pub fn republish(self, dir: &Path, cache: &Path, profile: Profile) -> Result<(), String> {
        Executable::build_with(self.release, self.limits, self.depth, cache, profile)?.export(dir)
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
        src.export(&library_path(dir, &src.hash))?;
        // 先保证镜像目录项可恢复，再切换引用它的清单。
        #[cfg(unix)]
        let directory = fs::File::open(dir).map_err(|e| e.to_string())?;
        #[cfg(unix)]
        directory.sync_all().map_err(|e| e.to_string())?;
        let package = Package {
            format: FORMAT,
            abi: self.base.catalog.abi().into(),
            lowering: LOWERING_VERSION.into(),
            os: std::env::consts::OS.into(),
            arch: std::env::consts::ARCH.into(),
            library: src.hash.clone(),
            catalog: self.base.catalog.clone(),
            // 基础图只用于校验编译前提，旧快照不能跟着派生或脱离工程的版本分发。
            base: self.base.release.encode()?,
            current: self.release.encode()?,
            project: Project::of(&self.release),
            budget: self.base.limits.budget,
            fuel: self.base.limits.fuel,
            depth: self.base.depth,
        };
        atomic_write(
            &dir.join("release.json"),
            &serde_json::to_vec(&package).map_err(|e| e.to_string())?,
        )?;
        #[cfg(unix)]
        directory
            .sync_all()
            .map_err(|e| format!("发布清单已切换，目录同步失败：{e}"))?;
        Ok(())
    }

    /// 构建机再发布。当前定义成为新基础，启动时所有路径都已提前编译。
    pub fn republish(&self, dir: &Path, cache: &Path) -> Result<(), String> {
        Publication {
            release: self.release.clone(),
            limits: self.base.limits,
            depth: self.base.depth,
        }
        .republish(dir, cache, self.report.profile)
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
            || !accepts_abi(&pkg.abi)
            || pkg.abi != pkg.catalog.abi()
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
            None => published(&pkg.current, pkg.project)?,
        };
        let loaded = release.load_program(limits)?;
        let original = Release::decode(&pkg.base)?.without_project();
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
