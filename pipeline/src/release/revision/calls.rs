//! 间接调用的来源取决于读取之前的写入。读写的范围取自链接器闭合后的效果。补丁和省略的实参
//! 写在别处，却在宿主里执行，与常量和字段默认值一样进入它们所在的声明继续比较。
use super::{comparable_clause, unnumbered};
use crate::{
    link::{default_key, guard_key, guard_nodes, key},
    release::{Release, query::references},
};
use faux::{
    core::{Advice, Artifact, Id, Kind, Node, Op, Origin, Patch, Plan, PlanTarget},
    lineage::{
        CallBindings, Context, Installed, Outside, Reach, Scope, enclosing, repeats, scopes,
    },
};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

impl Release {
    /// 选中的调用所在的声明。没有链接的代码里有重复的键时无法追踪。
    pub(in crate::release) fn call_bindings(&self, owner: &Id) -> Option<CallBindings<'_>> {
        let module = self.definitions_by_module().find(|m| m.pkg == owner.pkg)?;
        let linked = self.linked(owner);
        let calls = CallBindings::new(self.traced(owner, linked));
        let calls = calls.with_captures(module, owner, |id| self.traced(id, linked))?;
        let context = |id: &Id| self.call_context(id, true, linked);
        (!calls.ambiguous()).then(|| calls.with_context(owner, context).directly())
    }

    // 声明和它的各级外层。
    fn levels(&self, owner: &Id) -> Vec<Id> {
        let mut result = vec![owner.clone()];
        let module = self.definitions_by_module().find(|m| m.pkg == owner.pkg);
        while let Some(id) = module.and_then(|module| enclosing(module, result.last()?)) {
            result.push(id.clone());
        }
        result
    }

    /// 写出这段代码的通知的原文，以及其中的名字指向的声明。类型图会随其他补丁选中的位置变化，
    /// 不能用来判断有没有改动。
    pub(super) fn written(&self, owner: &Id) -> Option<(Value, BTreeSet<String>)> {
        let levels = self.levels(owner);
        let root = levels.last()?;
        let mut files = self.syntax().iter();
        let (_, file) = files.find(|(_, file)| file.module.join(".") == root.pkg)?;
        let text = comparable_clause(file, &root.name)?;
        let nodes = levels.iter().flat_map(|id| self.nodes(id));
        Some((text, nodes.flat_map(|node| references(node).0).collect()))
    }

    /// 能不能按键分辨声明里的节点。链接器保证参与链接的键各不相同，没有链接的代码里则可能有标签
    /// 与自动编的键相同。
    pub(super) fn clear(&self, owner: &Id) -> bool {
        let distinct = |id: &Id| {
            let nodes = self.traced(id, false);
            let keys = nodes.iter().map(|node| node.key.as_str());
            keys.collect::<BTreeSet<_>>().len() == nodes.len()
        };
        self.linked(owner) || self.levels(owner).iter().all(distinct)
    }

    /// 声明是否参与链接。静态关闭的补丁和编译时已确定的条件里的匿名函数只留在完整的定义里。
    pub(super) fn linked(&self, id: &Id) -> bool {
        let written = |module: &Artifact| scopes(module).any(|scope| scope.id == id);
        let mut modules = self.modules().iter();
        let module = modules.find(|module| module.pkg == id.pkg);
        module.is_none_or(|module| written(module) || !written(self.complete(module)))
    }

    /// 声明里要追踪的节点。编译时已确定的条件不参与链接，排在补丁的正文之后。linked 说明追踪的
    /// 是不是参与链接的代码，不是时只能来自那段条件。
    pub(super) fn traced(&self, owner: &Id, linked: bool) -> Vec<&Node> {
        let mut nodes = self.nodes(owner);
        if let Some(patch) = self.linked_patch(owner) {
            let length = patch.body.as_ref().map_or(0, |body| body.nodes.len());
            let condition = nodes.split_off(length);
            return if linked { nodes } else { condition };
        }
        nodes
    }

    fn linked_patch(&self, id: &Id) -> Option<&Patch> {
        let modules = self.modules().iter();
        let mut patches = modules.flat_map(|module| &module.patches);
        patches.find(|patch| patch.id == *id)
    }

    /// 没有捕获的声明，例如常量、状态初值、字段默认值和补丁。
    pub(super) fn calls<'a>(
        &'a self,
        owner: &Id,
        nodes: Vec<&'a Node>,
        linked: bool,
    ) -> Option<CallBindings<'a>> {
        let calls = CallBindings::new(nodes);
        let context = |id: &Id| self.call_context(id, false, linked);
        (!calls.ambiguous()).then(|| calls.with_context(owner, context))
    }

    // 声明的形参、各个节点的效果，以及写在别处却在这些节点执行的代码。选中的调用直接写在函数里
    // 时，进入函数之前的事不追踪，因此 direct 不含装在函数入口上的补丁。没有链接的代码不执行，
    // 只看写出的来源，没有效果，也不装补丁。
    fn call_context(&self, owner: &Id, direct: bool, linked: bool) -> Context<'_> {
        let written = || self.patches().find(|patch| patch.id == *owner);
        let patch = || self.linked_patch(owner).filter(|_| linked).or_else(written);
        let scope = self.declaration(owner).map(Scope::from);
        let scope = scope.or_else(|| patch().map(Scope::from));
        let defaults = scope.map_or(vec![], |scope| scope.defaults().collect());
        let nodes = self.traced(owner, linked);
        // 默认值和补丁条件在链接器里各自单列。
        let owner_key = key(owner);
        let roots = defaults.iter();
        let parts = roots.map(|(_, root)| default_key(&owner_key, root));
        let parts = parts.chain([guard_key(owner), owner_key.clone()]);
        let effects = parts.filter(|_| linked);
        let effects = effects.filter_map(|part| self.reach.nodes.get(&part));
        let effects = effects.collect::<Vec<_>>();
        let mut result = BTreeMap::<&str, Reach>::new();
        for node in &nodes {
            let own = effects
                .iter()
                .find_map(|nodes| nodes.get(&node.key))
                .copied();
            let defaults = match &node.op {
                Op::Arguments { plan } => self.omitted(owner, node, &nodes, plan),
                _ => vec![],
            };
            if own.is_some() || !defaults.is_empty() {
                let reach = result.entry(&node.key).or_default();
                (reach.own, reach.defaults) = (own.unwrap_or_default(), defaults);
            }
        }
        let function = self
            .declaration(owner)
            .is_some_and(|decl| !matches!(decl.kind, Kind::Constant | Kind::Resource));
        let entered = direct && function;
        // 同组通知共用条件，条件上的补丁只装在首条通知上。
        let guard = self.reach.guards.get(owner);
        let condition = patch().and_then(|patch| guard_nodes(patch).ok());
        let condition = condition.unwrap_or_default();
        let modules = self.modules().iter();
        let patches = modules.flat_map(|module| &module.patches);
        let mut patches = patches
            .filter(|_| linked)
            .filter(|patch| {
                let target = &patch.target;
                target.decl == *owner && !(entered && target.key == "$entry")
                    || guard.is_some_and(|guard| *guard == target.decl)
                        && condition.contains(target.key.as_str())
            })
            .collect::<Vec<_>>();
        patches.sort_by_key(|patch| self.order.iter().position(|id| *id == patch.id));
        for patch in patches {
            let reach = result.entry(&patch.target.key).or_default();
            reach.patches.push(self.installed(patch));
        }
        Context {
            params: scope.map_or(&[], |scope| &scope.api.params),
            defaults,
            guard: patch().and_then(|patch| patch.when.as_deref()),
            reach: result,
        }
    }

    fn installed<'a>(&'a self, patch: &'a Patch) -> Installed<'a> {
        let advice = match &patch.advice {
            Advice::ExtraCase { pattern } => unnumbered(&Op::MatchOn {
                patterns: vec![pattern.clone()],
            }),
            advice => json!(advice),
        };
        // 链接器把条件单列，补丁的效果已经包括它的条件。
        let part = |id: &str| self.reach.parts.get(id).copied().unwrap_or_default();
        Installed {
            patch,
            advice: json!([key(&patch.id), advice, patch.when.is_some()]),
            effect: part(&key(&patch.id)),
            asks: part(&guard_key(&patch.id)).external,
            repeats: self.repeats(patch),
            executes: self.executes(patch),
        }
    }

    // 装在补丁体上的补丁。
    fn inner<'a>(&'a self, patch: &'a Patch) -> impl Iterator<Item = &'a Patch> {
        let modules = self.modules().iter();
        let inner = modules.flat_map(|module| &module.patches);
        inner.filter(|inner| inner.target.decl == patch.id)
    }

    fn executes(&self, patch: &Patch) -> bool {
        let mut nodes = patch.body.iter().flat_map(|body| &body.nodes);
        nodes.any(|node| matches!(node.op, Op::CallFn | Op::Arguments { .. }))
            || self.inner(patch).any(|inner| self.executes(inner))
    }

    // 只有 around 会再次进入下游。补丁体上还装有 around 时，不看它包住哪一段。
    fn repeats(&self, patch: &Patch) -> bool {
        let mut inner = self.inner(patch).peekable();
        matches!(patch.advice, Advice::Around)
            && (repeats(patch, inner.peek().is_some())
                || inner.any(|inner| matches!(inner.advice, Advice::Around)))
    }

    // 省略的实参在求实参时算出，表达式写在被调函数的声明里。
    fn omitted<'a>(
        &'a self,
        owner: &Id,
        node: &Node,
        nodes: &[&Node],
        plan: &'a Plan,
    ) -> Vec<Outside<'a>> {
        let omitted = |origin: &Origin| *origin == Origin::DefaultValue;
        if !plan.slots.iter().any(|(_, origin)| omitted(origin)) {
            return vec![];
        }
        let targets = match &plan.target {
            PlanTarget::Decl(id) => vec![id],
            PlanTarget::Method { .. } => {
                let mut nodes = nodes.iter();
                let call = nodes.find(|call| call.edges.iter().any(|edge| edge.child == node.key));
                let sites = [Some(&node.key), call.map(|call| &call.key)];
                let choices = self.dispatch.iter();
                let choices = choices.filter(|choice| {
                    choice.site.decl == *owner && sites.contains(&Some(&choice.site.key))
                });
                choices.map(|choice| &choice.method).collect()
            }
        };
        let targets = targets.into_iter().filter_map(|id| self.declaration(id));
        let params = targets.flat_map(|decl| {
            let slots = decl.api.params.iter().zip(&plan.slots);
            let slots = slots.filter(|(_, (_, origin))| omitted(origin));
            slots.map(move |(param, _)| (&decl.id, param))
        });
        params
            .filter_map(|(id, param)| {
                Some(Outside::Argument(
                    id,
                    &param.key,
                    param.default_root.as_deref()?,
                ))
            })
            .collect()
    }
}
