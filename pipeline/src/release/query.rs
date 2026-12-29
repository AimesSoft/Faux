use super::*;
use faux::core::{Kind, PlanTarget, Ty};

fn references(node: &Node) -> (Vec<String>, Option<&'static str>) {
    let mut output = BTreeSet::new();
    let mut unknown = None;
    fn named(ty: &Ty, output: &mut BTreeSet<String>) {
        match ty {
            Ty::Named { id } => {
                output.insert(key(id));
            }
            Ty::App { head, arg } => {
                named(head, output);
                named(arg, output);
            }
            Ty::Args { slots } => {
                for slot in slots {
                    named(&slot.ty, output)
                }
            }
            Ty::Fn(f) => {
                for p in &f.params {
                    named(&p.ty, output)
                }
                named(&f.result, output);
            }
            Ty::Assoc { of, iface, .. } => {
                output.insert(key(iface));
                named(of, output);
            }
            _ => (),
        }
    }
    named(&node.ty, &mut output);
    match &node.op {
        Op::Apply { plan } | Op::Start { plan } | Op::Schedule { plan } => match &plan.target {
            PlanTarget::Decl(id) => {
                output.insert(key(id));
            }
            PlanTarget::Method { method } => {
                output.insert(key(&method.iface));
                unknown = Some("interface");
            }
        },
        Op::MakeFn { target }
        | Op::Constant { id: target }
        | Op::Resource { id: target, .. }
        | Op::Component { id: target }
        | Op::RegistryGet { id: target }
        | Op::EntryId {
            registry: target, ..
        }
        | Op::Install { id: target }
        | Op::Remove { id: target }
        | Op::Events { event_type: target } => {
            output.insert(key(target));
        }
        Op::CallFn => unknown = Some("indirect"),
        Op::Alias { .. } => unknown = Some("alias"),
        _ => (),
    }
    (output.into_iter().collect(), unknown)
}

impl Release {
    // 包的引入来源包括绑定到的外部定义。按版本中的包序取传递闭包，
    // 循环依赖各记一次，追加不相关的包不改变既有定义的来源。
    pub(crate) fn source_identity(&self, at: usize) -> Check<String> {
        let package = &self.modules().get(at).ok_or("来源模块序号越界")?.pkg;
        let indices = self
            .modules()
            .iter()
            .enumerate()
            .map(|(i, m)| (m.pkg.as_str(), i))
            .collect::<BTreeMap<_, _>>();
        let mut seen = BTreeSet::new();
        let mut pending = vec![at];
        while let Some(index) = pending.pop() {
            if !seen.insert(index) {
                continue;
            }
            let module = &self.modules()[index];
            let dependencies = self.archive.introductions.get(&module.pkg).map_or_else(
                || revision::dependencies(module),
                |initial| initial.dependencies.clone(),
            );
            pending.extend(
                dependencies
                    .iter()
                    .filter_map(|pkg| indices.get(pkg.as_str()).copied()),
            );
        }
        let sources = seen
            .into_iter()
            .map(|i| {
                let (path, source) = &self.syntax()[i];
                let initial = self.archive.introductions.get(&self.modules()[i].pkg);
                (path, initial.map_or(source, |intro| &intro.file))
            })
            .collect::<Vec<_>>();
        Ok(digest(
            &serde_json::to_vec(&(package, sources)).map_err(|e| e.to_string())?,
        ))
    }

    // 编译器在处理函数体时遇到匿名函数才会发射派生声明。发射序会因
    // 另一个体内新增匿名函数而变化，不能拿来标识某个匿名函数。
    pub(super) fn definition_origins(&self) -> Check<BTreeMap<String, Value>> {
        let mut origins = BTreeMap::new();
        let mut changes = vec![];
        for (at, module) in self.modules().iter().enumerate() {
            let change = self.source_identity(at)?;
            let (path, file) = &self.syntax()[at];
            for (ordinal, id) in revision::definition_order(module).enumerate() {
                let mut origin = json!({"change":change,"application":"default","ordinal":ordinal,"module":module.pkg,"path":path});
                if let Some(derived) = id.derivation() {
                    let mut owner = &*derived.owner;
                    while let Some(parent) = owner.derivation() {
                        owner = &parent.owner;
                    }
                    // 替换整个具名体会重新引入其中的匿名函数。不同分支即便
                    // 分到相同的语法节点号，也必须核对这一次引入它们的体。
                    let body = syntax::editable_body(file, owner);
                    let bytes =
                        serde_json::to_vec(&(&change, owner, body)).map_err(|e| e.to_string())?;
                    origin["change"] = json!(digest(&bytes));
                    origin["ordinal"] = json!(derived.node);
                    origin["owner"] = json!(key(&derived.owner));
                }
                origins.insert(key(id), origin);
            }
            changes.push(change);
        }
        for (name, field) in self.fields() {
            let at = field.package;
            origins.insert(name,json!({"change":changes[at],"application":"default","ordinal":field.ordinal,
                "extension":field.extension,"module":self.modules()[at].pkg,"path":self.syntax()[at].0}));
        }
        Ok(origins)
    }

    fn definitions(&self) -> BTreeMap<String, (&Id, Value)> {
        let mut definitions = BTreeMap::new();
        for module in self.modules() {
            for decl in &module.decls {
                definitions.insert(key(&decl.id), (&decl.id, json!(decl)));
            }
            for patch in &module.patches {
                definitions.insert(key(&patch.id), (&patch.id, json!(patch)));
            }
        }
        definitions
    }

    pub(super) fn dependencies(&self) -> (BTreeMap<String, BTreeSet<String>>, Vec<Value>) {
        let mut users = BTreeMap::<String, BTreeSet<String>>::new();
        let mut unknown = Vec::new();
        for (name, (id, _)) in self.definitions() {
            for node in self.nodes(id) {
                let (deps, open) = references(node);
                if let Some(kind) = open {
                    unknown.push(json!({"owner":name,"key":node.key,"kind":kind}));
                }
                for dep in deps {
                    users.entry(dep).or_default().insert(name.clone());
                }
            }
        }
        for choice in &self.dispatch {
            for source in [&choice.method, &choice.implementation] {
                users
                    .entry(key(source))
                    .or_default()
                    .insert(key(&choice.site.decl));
            }
        }
        for (name, field) in self.fields() {
            users.entry(name).or_default().insert(key(field.owner));
        }
        for patch in self.patches() {
            users
                .entry(key(&patch.id))
                .or_default()
                .insert(key(&patch.target.decl));
        }
        for d in self.modules().iter().flat_map(|m| &m.decls) {
            if d.kind == Kind::Function && d.body.is_none() {
                unknown.push(json!({"owner":key(&d.id),"kind":"external"}));
            }
        }
        (users, unknown)
    }

    pub fn inspect(&self, name: &str) -> Check<Value> {
        let definitions = self.definitions();
        if name.is_empty() {
            return Ok(
                json!({"version":self.version(),"definitions":definitions.keys().collect::<Vec<_>>(),
                    "members":self.fields().keys().collect::<Vec<_>>() }),
            );
        }
        let Some(&(id, ref definition)) = definitions.get(name) else {
            return self.inspect_field(name);
        };
        let fields = self.fields();
        let mut members = fields
            .iter()
            .filter(|(_, f)| f.owner == id)
            .collect::<Vec<_>>();
        members.sort_by_key(|(_, field)| (field.extension, field.package, field.ordinal));
        let members = members
            .into_iter()
            .map(|(name, _)| name)
            .collect::<Vec<_>>();
        let mut uses = Vec::new();
        let mut sites = Vec::new();
        for (owner, (target, _)) in &definitions {
            let nodes = self.nodes(target);
            for node in &nodes {
                let (mut deps, _) = references(node);
                deps.extend(fields::mentioned(node, &nodes));
                if deps.iter().any(|dep| dep == name) {
                    uses.push(json!({"owner":owner,"key":node.key,"site":node.site}));
                }
                if owner == name {
                    let mut item = json!(node);
                    item["references"] = json!(deps);
                    sites.push(item);
                }
            }
        }
        let dispatch = self
            .dispatch
            .iter()
            .filter(|choice| {
                &choice.site.decl == id
                    || &choice.iface == id
                    || &choice.implementation == id
                    || &choice.method == id
            })
            .collect::<Vec<_>>();
        let mut layers = Vec::new();
        for patch_id in &self.order {
            let patch = self.patches().find(|p| &p.id == patch_id).unwrap();
            if &patch.target.decl == id {
                layers.push(
                    json!({"id":key(&patch.id),"key":patch.target.key,"advice":patch.advice}),
                );
            }
        }
        let (_, unknown) = self.dependencies();
        let unknown = unknown
            .into_iter()
            .filter(|info| info["owner"] == name)
            .collect::<Vec<_>>();
        let (at, _) = self
            .modules()
            .iter()
            .enumerate()
            .find(|(_, m)| m.pkg == id.pkg)
            .unwrap();
        let file = &self.syntax()[at].1;
        let introduced = self
            .archive
            .introductions
            .get(&id.pkg)
            .map_or(file, |initial| &initial.file);
        let revision = digest(&serde_json::to_vec(definition).map_err(|e| e.to_string())?);
        Ok(
            json!({"id":name,"version":self.version(),"definition":definition,"revision":revision,
            "origin":self.origins[name],"members":members,"editableBody":syntax::editable_body(file,id),
            "introducedBody":syntax::editable_body(introduced,id),
            "sites":sites,"uses":uses,"layers":layers,"dispatch":dispatch,"unknown":unknown}),
        )
    }

    pub fn impact(&self, next: &Release) -> Value {
        let before = self.definitions();
        let after = next.definitions();
        let added = after
            .keys()
            .filter(|id| !before.contains_key(*id))
            .collect::<Vec<_>>();
        let removed = before
            .keys()
            .filter(|id| !after.contains_key(*id))
            .collect::<Vec<_>>();
        let changed = after
            .keys()
            .filter(|id| before.contains_key(*id) && before[*id] != after[*id])
            .collect::<Vec<_>>();
        let reintroduced = next
            .origins
            .iter()
            .filter_map(|(id, origin)| {
                self.origins
                    .get(id)
                    .is_some_and(|old| old != origin)
                    .then_some(id)
            })
            .collect::<Vec<_>>();
        let (users, _) = self.dependencies();
        let (new_users, unknown) = next.dependencies();
        let mut affected = BTreeSet::new();
        let mut pending = added
            .iter()
            .chain(&removed)
            .chain(&changed)
            .chain(&reintroduced)
            .copied()
            .cloned()
            .collect::<Vec<_>>();
        for module in self.modules().iter().chain(next.modules()) {
            if self.modules().iter().find(|m| m.pkg == module.pkg)
                != next.modules().iter().find(|m| m.pkg == module.pkg)
            {
                pending.extend(module.extensions.iter().map(|e| key(&e.target)));
            }
        }
        while let Some(id) = pending.pop() {
            if affected.insert(id.clone()) {
                for graph in [&users, &new_users] {
                    if let Some(items) = graph.get(&id) {
                        pending.extend(items.iter().cloned());
                    }
                }
            }
        }
        json!({"base":self.version(),"target":next.version(),"added":added,"removed":removed,
            "changed":changed,"reintroduced":reintroduced,"affected":affected,"unknown":unknown})
    }
}
