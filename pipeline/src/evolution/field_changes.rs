//! 两版之间同一类型的字段差异。源码用 `was` 写明的改名可以直接沿用旧值，其余差异只
//! 逐项列出，由采用者决定丢弃、改名还是换算，不按名字或类型猜测对应。
use super::Migration;
use crate::{link::key, lower::layout, release::Release};
use faux::core::{Kind, Member};
use faux_exec::abi::Fields;
use std::collections::{BTreeMap, BTreeSet};

type Records<'a> = BTreeMap<String, Vec<&'a Member>>;

fn records(release: &Release) -> Records<'_> {
    let decls = release.modules().iter().flat_map(|module| &module.decls);
    let mut records = decls
        .filter(|decl| {
            matches!(
                decl.kind,
                Kind::Record | Kind::UniqueRecord | Kind::Component
            )
        })
        .map(|decl| (key(&decl.id), decl.members.iter().collect()))
        .collect::<Records<'_>>();
    for extension in release.modules().iter().flat_map(|m| &m.extensions) {
        if let Some(members) = records.get_mut(&key(&extension.target)) {
            members.extend(&extension.members);
        }
    }
    records
}

fn find<'a>(members: &[&'a Member], name: &str) -> Option<&'a Member> {
    members.iter().copied().find(|member| member.name == name)
}

impl Migration {
    /// 沿用源码中写明的字段改名。以加入新字段时记下的旧字段来源为准，说明后来删去也有效，
    /// 旧名后来属于别的字段则不算。已经另作处置的字段以调用者的说明为准，换了类型的字段仍须
    /// 明确换算。
    pub(super) fn follow_renames(mut self, old: &Release, next: &Release) -> Self {
        let renamed = next.renamed_fields();
        if renamed.is_empty() {
            return self;
        }
        let after = records(next);
        for (layout, prior) in records(old) {
            let Some(members) = after.get(&layout) else {
                continue;
            };
            if self.retained_target(&layout) != Some(&layout) {
                continue;
            }
            for from in &prior {
                let source = old.field_source(&old.member_key(&layout, &from.name));
                let Some(to) = source.ok().flatten().and_then(|source| renamed.get(&source)) else {
                    continue;
                };
                let mut members = members.iter().copied();
                let member = members.find(|member| next.member_key(&layout, &member.name) == *to);
                if let Some(member) = member
                    && next.renames_from(to, &from.name)
                    && from.ty == member.ty
                    && find(&prior, &member.name).is_none()
                    && find(&after[&layout], &from.name).is_none()
                    && !self.decides_field(&layout, &from.name, &member.name)
                {
                    self = self.relocate_field(&layout, &from.name, &member.name);
                }
            }
        }
        self
    }
}

/// 列出给定类型在两版之间的字段差异。没有差异时为空。
pub(super) fn describe(old: &Release, next: &Release, types: &BTreeSet<&str>) -> String {
    let (before, after) = (records(old), records(next));
    let shown = |member: &Member| layout(&member.ty).unwrap_or_else(|_| "另一类型".into());
    let mut result = vec![];
    for (name, old) in &before {
        let Some(new) = after.get(name).filter(|_| types.contains(name.as_str())) else {
            continue;
        };
        let mut changes = vec![];
        for member in old {
            match find(new, &member.name) {
                None => changes.push(format!("撤下 {}", member.name)),
                Some(now) if now.ty != member.ty => {
                    let (from, to) = (shown(member), shown(now));
                    changes.push(format!("{} 由 {from} 改为 {to}", member.name));
                }
                Some(_) => {}
            }
        }
        let added = new.iter().filter(|m| find(old, &m.name).is_none());
        changes.extend(added.map(|member| format!("新增 {}", member.name)));
        let names =
            |members: &[&Member]| members.iter().map(|m| m.name.clone()).collect::<Vec<_>>();
        if changes.is_empty() && names(old) != names(new) {
            changes.push("字段次序改变".into());
        }
        if !changes.is_empty() {
            result.push(format!("{name}：{}", changes.join("，")));
        }
    }
    if result.is_empty() {
        return String::new();
    }
    format!(
        "。字段有变（{}）。沿用旧值时先对这个根写 relocate，再逐项说明，改名用 relocateField，\
         丢弃用 discardField，换类型用 convert",
        result.join("；")
    )
}

/// 旧字段没有去处时可以选择的处置。
pub(super) fn choices(layout: &str, field: &str, old: &Fields, next: &Fields) -> String {
    let added = next
        .keys()
        .filter(|name| !old.contains_key(name))
        .map(String::as_str)
        .collect::<Vec<_>>();
    let discard = format!("确认丢弃写 discardField [\"{layout}\",\"{field}\"]");
    if added.is_empty() {
        return discard;
    }
    let added = added.join("、");
    format!("{discard}，若已改名则用 relocateField 指明新字段（新版另有 {added}）")
}
