//! 静态制品保存本体的候选和前提，不冻结模组组合。清单和入口表随宿主一起链接。

use super::{BUNDLE_ABI_VERSION, BUNDLE_FORMAT_VERSION};
use crate::program::{
    Image, lower_shared_hosted,
    publication::{call_entry, collect_candidates, lower_session_tables, publish_candidates},
};
use faux_exec::abi::{Domain, EntryKey, Fact, Names, Version};
use faux_pipeline::Loaded;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// 与程序镜像一起生成的静态声明必须区分三种入口签名。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StaticEntry {
    /// 通过 Bridge 调用的普通函数。
    Bridge,
    /// 以 RegionContextV2 进入的托管区域。
    Hosted,
    /// 以 RegionContext 进入的单字字段操作。
    Field,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct StaticBundle {
    format_version: u32,
    abi_version: String,
    image: Image,
    table: Names<usize>,
    entries: Vec<(EntryKey, Vec<String>)>,
    versions: Names<Version>,
    facts: Vec<(Fact, String)>,
}

impl StaticBundle {
    pub(crate) fn abi(&self) -> &str {
        &self.abi_version
    }

    /// 早期目录按系统推断域，把没有系统的表现模块和无世界模块登记成模拟域。
    /// 只用原始发布物的声明修正选版副本。原目录仍用于镜像校验和原样导出。
    pub(crate) fn declared_domains(mut self, modules: &[faux::core::Artifact]) -> Self {
        let domains = modules.iter().filter_map(|module| {
            let domain = match module.domain {
                faux::core::Domain::View => Domain::View,
                faux::core::Domain::Gpu => Domain::Gpu,
                _ => return None,
            };
            Some((module.pkg.as_str(), domain))
        }).collect::<BTreeMap<_, _>>();
        if domains.is_empty() { return self; }
        let correct = |entry: &mut EntryKey| {
            if entry.domain == Domain::Sim
                && let Some((module, _)) = entry.region.split_once("::")
                && let Some(domain) = domains.get(module)
            {
                entry.domain = domain.clone();
            }
        };
        for (entry, _) in &mut self.entries { correct(entry); }
        for version in self.versions.values_mut() {
            correct(&mut version.entry);
            for (edge, _) in &mut version.direct_edges { correct(edge); }
            for premise in &mut version.requires {
                if let Fact::Direct(entry) = &mut premise.key { correct(entry); }
            }
        }
        self
    }

    /// 只在构建机执行。第二个返回值用于编译目标文件，不放进清单。
    pub fn build(
        base: &Loaded,
        kickoff: Option<&str>,
        domains: &Names<Domain>,
    ) -> Result<(Self, Image), String> {
        let roots = base
            .systems()
            .iter()
            .chain(base.views())
            .cloned()
            .chain(kickoff.map(str::to_owned))
            .collect::<Vec<_>>();
        let mut image = lower_shared_hosted(&base.program, &roots, true)?;
        crate::program::publication::verify_full_aot(&base.program, &roots, &image)?;
        let table = lower_session_tables(base, &roots, &image)?.image;
        let candidates = collect_candidates(base, base, &image, Some(&table), domains, true)?;
        let symbols = table.symbols.clone();
        image.append_table(table);
        let bundle = Self {
            format_version: BUNDLE_FORMAT_VERSION,
            abi_version: BUNDLE_ABI_VERSION.into(),
            image: image.stripped_for_bundle(),
            table: symbols,
            entries: candidates.entries.into_iter().collect(),
            versions: candidates.versions,
            facts: candidates.facts.into_iter().collect(),
        };
        Ok((bundle, image))
    }

    /// 供静态链接器逐一引用。运行时不接受来自模组的符号名或地址。
    pub(crate) fn indices(&self) -> Vec<usize> {
        self.image.symbols.values().chain(self.table.values()).copied().collect()
    }

    pub fn symbols(&self) -> BTreeSet<String> {
        self.static_entries().into_keys().collect()
    }

    pub fn static_entries(&self) -> BTreeMap<String, StaticEntry> {
        self.image
            .symbols
            .values()
            .chain(self.table.values())
            .map(|index| (format!("region{index}"), StaticEntry::Bridge))
            .chain(self.image.hosted_symbols().map(|(symbol, _)| (symbol.to_owned(), StaticEntry::Hosted)))
            .chain(
                [
                    "n6_region_load",
                    "n6_region_store",
                    "n6_region_read4",
                    "n6_region_distance",
                ]
                .into_iter()
                .filter(|_| self.image.has_region_fields())
                .map(|symbol| (symbol.to_owned(), StaticEntry::Field)),
            )
            .collect()
    }

    /// 复用动态库的选版与冻结检查。新函数没有候选；旧函数所有前提都在当前会话重验。
    pub fn publish(
        self,
        current: &mut Loaded,
        domains: &Names<Domain>,
    ) -> Result<Image, String> {
        self.publish_with(current, domains, &Names::new()).map(|(image, _)| image)
    }

    pub(crate) fn publish_with(
        mut self,
        current: &mut Loaded,
        domains: &Names<Domain>,
        generated: &Names<crate::jit::Generated>,
    ) -> Result<(Image, Vec<crate::selection::Rejection>), String> {
        if self.format_version != BUNDLE_FORMAT_VERSION || !super::accepts_abi(&self.abi_version) {
            return Err("静态制品格式或 ABI 版本不匹配".into());
        }
        // 旧目录没有描述同步调用帧。只在已验明来源的选版副本上补足前提，
        // 让新出现的环走正常失效流程。新生成的入口携带自己的调用约定。
        if self.abi_version != BUNDLE_ABI_VERSION {
            for version in self.versions.values_mut() {
                version.requires.push(faux_exec::abi::Premise::new(
                    Fact::Recursive(version.entry.region.clone()), "false".into(),
                ));
            }
        }
        let mut catalog: BTreeMap<_, _> = self.entries.into_iter().collect();
        let entries = current
            .program
            .regions
            .keys()
            .map(|name| {
                let entry = call_entry(name, domains);
                let mut candidates = catalog.remove(&entry).unwrap_or_default();
                if let Some(generated) = generated.get(name) {
                    let version = &generated.version;
                    candidates.push(version.symbol.clone());
                    self.versions.insert(version.symbol.clone(), version.clone());
                }
                (entry, candidates)
            })
            .collect();
        let (rejections, _) = publish_candidates(
            current,
            &self.image,
            &entries,
            &self.versions,
            &self.facts.into_iter().collect(),
        )?;
        let plan = current.backend_plan().ok_or("未发布入口表")?;
        let mut delta = BTreeMap::new();
        for (name, entry) in generated {
            delta.insert(name.clone(), entry.index);
            if entry.heap_calls {
                self.image.heap_calls.insert(name.clone());
            } else {
                self.image.heap_calls.remove(name);
            }
        }
        self.image.bind_with_delta(&current.program, plan, &self.table, &delta)?;
        Ok((self.image, rejections))
    }
}
