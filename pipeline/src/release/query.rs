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

    fn dependencies(&self) -> (BTreeMap<String, BTreeSet<String>>, Vec<Value>) {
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
                json!({"version":self.version(),"definitions":definitions.keys().collect::<Vec<_>>() }),
            );
        }
        let &(id, ref definition) = definitions
            .get(name)
            .ok_or_else(|| format!("声明不存在：{name}"))?;
        let mut uses = Vec::new();
        let mut sites = Vec::new();
        for (owner, (target, _)) in &definitions {
            for node in self.nodes(target) {
                let (deps, _) = references(node);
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
        let change = digest(&serde_json::to_vec(&self.syntax()[at]).map_err(|e| e.to_string())?);
        let ordinal = self.modules()[at]
            .decls
            .iter()
            .map(|d| &d.id)
            .chain(self.modules()[at].patches.iter().map(|p| &p.id))
            .position(|d| d == id)
            .unwrap();
        let revision = digest(&serde_json::to_vec(definition).map_err(|e| e.to_string())?);
        Ok(
            json!({"id":name,"version":self.version(),"definition":definition,"revision":revision,
            "origin":{"change":change,"ordinal":ordinal,"module":id.pkg,"path":self.syntax()[at].0},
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
        let (users, _) = self.dependencies();
        let (new_users, unknown) = next.dependencies();
        let mut affected = BTreeSet::new();
        let mut pending = added
            .iter()
            .chain(&removed)
            .chain(&changed)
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
            "changed":changed,"affected":affected,"unknown":unknown})
    }
}
