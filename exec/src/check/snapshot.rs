//! 快照值是本段快照表的下标。复制、同步调用和同步返回共享这张表，
//! 工作队列、外调、持久根和恢复后的计算均不能依赖它。
use super::*;

impl Signature {
    /// 由宿主按值进入时，参数及返回都要能脱离原工作。
    pub fn has_local_handles(&self, layouts: &BTreeSet<Id>) -> bool {
        !layouts.is_empty() && (layouts.contains(&self.result) || self.params.iter().any(|(_,ty)| {
            matches!(ty, Ty::Value(id) | Ty::Inout(id) | Ty::ReadOnly(id) | Ty::Maybe(id) if layouts.contains(id))
        }))
    }
}

impl Config {
    /// 票据已由执行形检查禁止装进复合值，快照则可以在同段内组合和解构。
    pub fn work_local_layouts(&self) -> BTreeSet<Id> {
        let mut local = self.snapshot_layouts();
        local.extend(
            self.layouts
                .iter()
                .filter_map(|(id, layout)| (*layout == Layout::SaveTicket).then(|| id.clone())),
        );
        local
    }

    /// 反向遍历，包含空集合的元素和未选中的分支。递归布局只访问一次。
    pub fn snapshot_layouts(&self) -> BTreeSet<Id> {
        let mut pending: Vec<_> = self
            .layouts
            .iter()
            .filter_map(|(key, layout)| (*layout == Layout::Snapshot).then_some(key))
            .collect();
        let mut found = BTreeSet::new();
        if pending.is_empty() {
            return found;
        }
        let mut parents = BTreeMap::<&Id, Vec<&Id>>::new();
        for (key, layout) in &self.layouts {
            let mut edge = |member| parents.entry(member).or_default().push(key);
            match layout {
                Layout::Array(member) | Layout::FixedArray(member, _) => edge(member),
                Layout::Map(k, v) => {
                    edge(k);
                    edge(v);
                }
                _ => layout.member_types().into_iter().for_each(edge),
            }
        }
        while let Some(id) = pending.pop() {
            if found.insert(id.clone()) {
                pending.extend(parents.remove(id).unwrap_or_default());
            }
        }
        found
    }
}

impl Program {
    pub(super) fn check_snapshots(&self) -> Check<()> {
        let cfg = &self.config;
        let layouts = cfg.snapshot_layouts();
        if layouts.is_empty() {
            return Ok(());
        }
        for (id, (ty, _)) in &cfg.resources {
            if layouts.contains(ty) {
                return Err(format!("资源 {id} 不能保存世界快照（{ty}）"));
            }
        }
        for (id, ty) in &cfg.components {
            if layouts.contains(ty) {
                return Err(format!("组件 {id} 不能保存世界快照（{ty}）"));
            }
        }
        for root in std::iter::once(&cfg.entry).chain(&cfg.before_resume) {
            if layouts.contains(&self.regions[root].header.signature.result) {
                return Err(format!("根入口 {root} 不能返回世界快照"));
            }
        }
        let carries = |ty: &Ty| match ty {
            Ty::Value(id)
            | Ty::Maybe(id)
            | Ty::Inout(id)
            | Ty::ReadOnly(id)
            | Ty::InputCursor(id)
            | Ty::FrozenCursor(id)
            | Ty::ArrayCursor(id, _) => layouts.contains(id),
            Ty::Cursor(_) | Ty::EntityCursor(_) | Ty::QueryCursor(..) => false,
        };
        let suspending = crate::live::suspending(self);
        for (id, region) in &self.regions {
            let types = region.types();
            for step in &region.steps {
                let reason = match &step.op {
                    Op::Start(target, _) | Op::Schedule(target, ..) => {
                        let sig = &self.regions[target].header.signature;
                        sig.params
                            .iter()
                            .find(|(_, ty)| carries(ty))
                            .map(|(param, _)| format!("排队目标 {target} 的参数 {param}"))
                            .or_else(|| {
                                layouts
                                    .contains(&sig.result)
                                    .then(|| format!("排队目标 {target} 的返回值"))
                            })
                    }
                    Op::Emit(ty, _) | Op::Events(_, ty) | Op::OpenInputs(_, ty)
                        if layouts.contains(ty) =>
                    {
                        Some(format!("事件 {ty}"))
                    }
                    Op::ExternCall(dst, name, args, _) => args
                        .iter()
                        .chain(std::iter::once(dst))
                        .find(|slot| carries(&types[*slot]))
                        .map(|slot| format!("外调 {name} 的槽 {slot}")),
                    _ => None,
                };
                if let Some(reason) = reason {
                    return Err(format!(
                        "区域 {id} 的 {}：{reason} 不能传递世界快照",
                        step.site
                    ));
                }
            }
            if !suspending.contains(id) || !types.values().any(carries) {
                continue;
            }
            let live = crate::live::analyze(self, region);
            let mut resume = vec![];
            for (pc, step) in region.steps.iter().enumerate() {
                if !live.suspends(pc) {
                    continue;
                }
                if let Some(slot) = live.saved(pc).iter().find(|slot| carries(&types[*slot])) {
                    return Err(format!(
                        "区域 {id} 的 {}：槽 {slot} 不能跨挂起点保存世界快照",
                        step.site
                    ));
                }
                resume.push(pc + 1);
            }
            // next 没有改写的参数从独立的原始窗口读，重新定义同名槽也不会替换它。
            let header = &region.header;
            if header.lower.is_none() || !header.signature.params.iter().any(|(_, ty)| carries(ty))
            {
                continue;
            }
            let positions: BTreeMap<_, _> = region
                .steps
                .iter()
                .enumerate()
                .map(|(pc, step)| (step.site.to_string(), pc))
                .collect();
            let mut seen = BTreeSet::new();
            while let Some(pc) = resume.pop() {
                if !seen.insert(pc) {
                    continue;
                }
                let step = &region.steps[pc];
                if let Op::Next(_, args) = &step.op
                    && let Some((param, _)) = header
                        .signature
                        .params
                        .iter()
                        .find(|(name, ty)| carries(ty) && !args.contains_key(name))
                {
                    return Err(format!(
                        "区域 {id} 的 {}：挂起后不能从原始参数 {param} 转交世界快照",
                        step.site
                    ));
                }
                resume.extend(
                    step.op
                        .targets()
                        .into_iter()
                        .map(|target| positions[target]),
                );
                if step.op.falls() {
                    resume.push(pc + 1);
                }
            }
        }
        Ok(())
    }
}
