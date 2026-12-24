//! 静态制品保存本体的候选和前提，不冻结模组组合。清单和入口表随宿主一起链接。

use super::{BUNDLE_ABI_VERSION, BUNDLE_FORMAT_VERSION};
use crate::program::{
    Image, lower_shared_hosted,
    publication::{call_entry, collect_candidates, lower_session_tables},
};
use faux_exec::abi::{Binding, Domain, EntryKey, Fact, Names, Version};
use faux_pipeline::Loaded;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Serialize, Deserialize)]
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
    pub fn symbols(&self) -> BTreeSet<String> {
        self.image
            .symbols
            .values()
            .chain(self.table.values())
            .map(|index| format!("region{index}"))
            .chain(self.image.hosted_symbols().map(|(symbol, _)| symbol.to_owned()))
            .chain(
                [
                    "n6_region_load",
                    "n6_region_store",
                    "n6_region_read4",
                    "n6_region_distance",
                ]
                .into_iter()
                .filter(|_| self.image.hosted_symbols().next().is_some())
                .map(str::to_owned),
            )
            .collect()
    }

    /// 复用动态库的选版与冻结检查。新函数没有候选；旧函数所有前提都在当前会话重验。
    pub fn publish(
        mut self,
        current: &mut Loaded,
        domains: &Names<Domain>,
    ) -> Result<Image, String> {
        if self.format_version != BUNDLE_FORMAT_VERSION || self.abi_version != BUNDLE_ABI_VERSION {
            return Err("静态制品格式或 ABI 版本不匹配".into());
        }
        let mut catalog: BTreeMap<_, _> = self.entries.into_iter().collect();
        let entries = current
            .program
            .regions
            .keys()
            .map(|name| {
                let entry = call_entry(name, domains);
                let candidates = catalog.remove(&entry).unwrap_or_default();
                (entry, candidates)
            })
            .collect();
        crate::selection::publish(
            current,
            &entries,
            &self.versions,
            &Names::new(),
            &Names::new(),
            &self.facts.into_iter().collect(),
        )?;
        let plan = current.backend_plan().ok_or("未发布入口表")?;
        let sealed = std::mem::take(&mut self.image.symbols);
        for (key, binding) in &plan.entries {
            if let Binding::Signed(symbol) = binding {
                let index = symbol
                    .strip_prefix("region")
                    .and_then(|n| n.parse().ok())
                    .ok_or_else(|| format!("无效的静态入口 {symbol}"))?;
                self.image.symbols.insert(key.region.clone(), index);
            }
        }
        self.image
            .select_shared_hosted(&current.program, plan, &sealed, &self.table);
        Ok(self.image)
    }
}
