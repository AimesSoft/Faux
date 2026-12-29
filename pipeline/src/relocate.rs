use crate::link::Check;
use faux::{core::*, lineage::FieldId};
use std::collections::BTreeMap;

#[derive(Default)]
pub(crate) struct Relocation {
    pub declarations: BTreeMap<Id, Id>,
    pub fields: BTreeMap<(Id, String), FieldId>,
}

impl Relocation {
    pub fn id(&self, id: &mut Id) {
        if let Some(new) = self.declarations.get(id) { *id = new.clone(); }
    }

    fn field(&self, owner: &Id, name: &mut String) {
        if let Some(new) = self.fields.get(&(owner.clone(), name.clone())) { name.clone_from(&new.name); }
    }

    fn ty(&self, ty: &mut Ty) {
        match ty {
            Ty::Named { id } => self.id(id),
            Ty::App { head, arg } => { self.ty(head); self.ty(arg); }
            Ty::Assoc { of, iface, .. } => { self.ty(of); self.id(iface); }
            Ty::Const { ty, .. } => self.ty(ty),
            Ty::Args { slots } => slots.iter_mut().for_each(|slot| self.ty(&mut slot.ty)),
            Ty::Fn(function) => {
                for param in &mut function.params { self.ty(&mut param.ty); }
                self.ty(&mut function.result);
            }
            _ => (),
        }
    }

    fn api(&self, api: &mut Interface) {
        self.ty(&mut api.result);
        for slot in api.params.iter_mut().chain(&mut api.captures) { self.ty(&mut slot.ty); }
    }

    fn plan(&self, plan: &mut Plan) {
        match &mut plan.target {
            PlanTarget::Decl(id) => self.id(id),
            PlanTarget::Method { method } => { self.id(&mut method.iface); self.ty(&mut method.self_type); }
        }
        plan.types.iter_mut().for_each(|ty| self.ty(ty));
    }

    fn nodes(&self, nodes: &mut [Node]) -> Check<()> {
        let owners = nodes.iter().filter_map(|node| match &node.ty {
            Ty::Named { id } => Some((node.key.clone(), id.clone())), _ => None,
        }).collect::<BTreeMap<_, _>>();
        for node in nodes {
            match &mut node.op {
                Op::Field { name } => {
                    let base = node.edges.first().ok_or("字段节点缺宿主")?;
                    if let Some(owner) = owners.get(&base.child) { self.field(owner, name); }
                }
                Op::Construct { form, names } if form == "record" => if let Ty::Named { id } = &node.ty {
                    for name in names { self.field(id, name); }
                },
                Op::Component { id } | Op::Resource { id, .. } | Op::Constant { id } | Op::RegistryGet { id }
                | Op::Events { event_type: id } | Op::Install { id } | Op::Remove { id } | Op::MakeFn { target: id }
                | Op::EntryId { registry: id, .. } | Op::RegisterValue { registry: id } | Op::Register { registry: id, .. }
                | Op::OpenCursor { source: CursorSource::Registry { id } | CursorSource::Inputs { id } } => self.id(id),
                Op::OpenCursor { source: CursorSource::Rows { terms, .. } } => terms.iter_mut().for_each(|(id, _)| self.id(id)),
                Op::Query { required } => required.iter_mut().for_each(|id| self.id(id)),
                Op::Apply { plan } | Op::Arguments { plan } | Op::Start { plan } | Op::Schedule { plan } => self.plan(plan),
                Op::Bind { slot } | Op::Alias { slot } => self.ty(&mut slot.ty),
                Op::AdvanceRow { slots, .. } => slots.iter_mut().for_each(|slot| self.ty(&mut slot.ty)),
                Op::Conditions { checks } => for check in checks {
                    if let Condition::Probe { slot } = check { self.ty(&mut slot.ty); }
                },
                _ => (),
            }
            self.ty(&mut node.ty);
        }
        Ok(())
    }

    fn member(&self, member: &mut Member) -> Check<()> {
        self.ty(&mut member.ty);
        if let Some(api) = &mut member.api { self.api(api); }
        if let Some(from) = member.initial.as_mut().and_then(|initial| initial.from.as_mut()) { self.id(from); }
        if let Some(tree) = &mut member.fallback_tree {
            for slot in tree.payload.iter_mut().flatten() { self.ty(&mut slot.ty); }
            self.nodes(&mut tree.body.nodes)?;
        }
        Ok(())
    }

    pub fn artifact(&self, artifact: &mut Artifact) -> Check<()> {
        for import in &mut artifact.imports {
            self.api(&mut import.api);
            for member in &mut import.members {
                self.field(&import.target, &mut member.name);
                self.member(member)?;
            }
            self.id(&mut import.target);
        }
        for group in &mut artifact.patch_groups {
            for edge in &mut group.order { self.id(&mut edge.target); }
        }
        for patch in &mut artifact.patches {
            self.api(&mut patch.api);
            patch.after.iter_mut().for_each(|id| self.id(id));
            if let Some(body) = &mut patch.body { self.nodes(&mut body.nodes)?; }
        }
        for extension in &mut artifact.extensions {
            self.id(&mut extension.target);
            for member in &mut extension.members { self.member(member)?; }
        }
        for decl in &mut artifact.decls {
            self.api(&mut decl.api);
            for id in decl.after.iter_mut().chain(&mut decl.stage) { self.id(id); }
            for member in &mut decl.members { self.member(member)?; }
            if let Some(implementation) = &mut decl.implementation {
                self.id(&mut implementation.iface);
                self.ty(&mut implementation.for_type);
                implementation.assoc.values_mut().for_each(|ty| self.ty(ty));
                implementation.methods.values_mut().for_each(|id| self.id(id));
            }
            for generic in &mut decl.generics {
                if let Generic::Declared { kind, .. } = generic {
                    match kind {
                        GenericKind::Type { bounds } => bounds.iter_mut().for_each(|id| self.id(id)),
                        GenericKind::Const { ty } => self.ty(ty),
                    }
                }
            }
            self.nodes(&mut decl.default_nodes)?;
            if let Some(body) = &mut decl.body { self.nodes(&mut body.nodes)?; }
        }
        Ok(())
    }
}
