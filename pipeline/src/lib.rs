#![forbid(unsafe_code)]
pub mod link;
mod lower;
pub mod resume;
mod stage;
use faux::core::{Artifact, Domain, Kind};
use faux_exec::{
    abi::{Change, Fact},
    ir::Program,
    model::{Place, Root},
    reference::{Event, ExecutionFault, FrameMeter, Session},
};
use link::*;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeSet;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Script {
    pub frames: u64,
    #[serde(default)]
    pub call: Option<String>,
    #[serde(default)]
    pub inputs: Vec<Vec<Value>>,
    #[serde(default = "budget")]
    pub budget: u64,
    #[serde(default = "fuel")]
    pub fuel: u64,
    #[serde(default = "depth")]
    pub depth: u64,
}
#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Control {
    Retry,
    Snapshot,
    BadLoad,
}
fn budget() -> u64 {
    10000000
}
fn fuel() -> u64 {
    5000000
}
fn depth() -> u64 {
    1024
}
pub struct Loaded {
    pub program: Program,
    pub changes: Vec<Change>,
    systems: Vec<String>,
    views: Vec<String>,
    linked: Linked,
    tables: stage::Tables,
}
pub fn load(artifacts: Vec<Artifact>, script: &Script) -> Check<Loaded> {
    load_modules(artifacts, 1, script)
}
pub fn load_modules(artifacts: Vec<Artifact>, hosts: usize, script: &Script) -> Check<Loaded> {
    let mut linked = link_modules(artifacts.clone(), hosts, None)?;
    let tables = stage::freeze(&mut linked)?;
    linked.verify_effects(&artifacts)?;
    let pool = lower::config(&linked, &tables, script.budget, script.fuel)?;
    let program = lower::lower(&linked, &tables, pool)?;
    let stages = topo(&stage::graph(&linked, Kind::Stage), &BTreeSet::new())?;
    let mut systems = vec![];
    let mut done = BTreeSet::new();
    for stage in std::iter::once(None).chain(stages.into_iter().map(Some)) {
        let group = stage::graph(&linked, Kind::System)
            .into_iter()
            .filter(|(id, _)| linked.decls[id].stage.as_ref().map(key) == stage)
            .collect::<Vec<_>>();
        let ordered = topo(&group, &done)?;
        done.extend(ordered.clone());
        systems.extend(ordered);
    }
    if systems.len() != stage::graph(&linked, Kind::System).len() {
        return Err("系统阶段缺失".into());
    }
    let (views, systems) = systems
        .into_iter()
        .partition(|id| linked.domains[&linked.decls[id].id.pkg] == Domain::View);
    let mut changes = linked.changes.clone();
    for id in &linked.order {
        let layers = linked
            .patches
            .iter()
            .filter(|p| key(&p.target.decl) == *id)
            .map(|p| key(&p.id))
            .collect::<Vec<_>>();
        if !layers.is_empty() {
            changes.push(Change {
                key: Fact::Layers(id.clone()),
                before: "[]".into(),
                after: json!(layers).to_string(),
                patch: layers.join(","),
            })
        }
    }
    Ok(Loaded {
        program,
        changes,
        systems,
        views,
        linked,
        tables,
    })
}
impl Loaded {
    fn fault(&self, failure: ExecutionFault) -> Check<Value> {
        let ExecutionFault {
            kind,
            frame,
            segment,
            site,
        } = failure;
        let (owner, key, path): (String, String, Vec<Value>) =
            serde_json::from_str(&site.node).map_err(|_| "源节点身份格式错误")?;
        let (pkg, name) = owner.split_once("::").ok_or("源节点缺声明身份")?;
        let label = if kind == faux_exec::model::Fault::OverlappingInout {
            "Overlap".into()
        } else {
            format!("{kind:?}")
        };
        Ok(
            json!({"kind":label,"frame":frame,"segment":segment,"semanticSite":{"decl":{"pkg":pkg,"name":name},"key":key,"path":path,"operation":site.ordinal},"module":pkg,"function":name,"isMod":self.linked.mods.iter().any(|m|m==pkg)}),
        )
    }
    pub fn run(&mut self, script: &Script, output: impl FnMut(Value)) -> Check<()> {
        self.run_control(script, &[], output)
    }
    pub fn run_control(
        &mut self,
        script: &Script,
        controls: &[Control],
        mut output: impl FnMut(Value),
    ) -> Check<()> {
        let mut session = Session::new(&self.program)?;
        let fresh_meter = || FrameMeter {
            budget: script.budget,
            fuel: script.fuel,
        };
        if let Some(call) = &script.call {
            let (module, name) = call.rsplit_once('.').ok_or("开局函数缺模块名")?;
            if let Err(failure) =
                session.root(&format!("{module}::{name}"), 0, false, fresh_meter())?
            {
                return Err(format!("开局调用失败：{}", self.fault(failure)?));
            }
        }
        let mut view_errors = vec![];
        let mut fault = Value::Null;
        let registries = self
            .tables
            .iter()
            .map(|(id, rows)| {
                let decl = &self.linked.decls[id];
                let object = rows
                    .iter()
                    .map(|(name, value)| {
                        let value = lower::transform(
                            &self.linked,
                            &self.tables,
                            &decl.api.result,
                            value,
                            false,
                        )?;
                        let value = lower::transform(
                            &self.linked,
                            &self.tables,
                            &decl.api.result,
                            &value,
                            true,
                        )?;
                        Ok((name.clone(), value))
                    })
                    .collect::<Check<serde_json::Map<_, _>>>()?;
                Ok((decl.id.name.clone(), Value::Object(object)))
            })
            .collect::<Check<serde_json::Map<_, _>>>()?;
        let mut controls = controls.iter();
        let mut initial = true;
        let mut attempt = session.frame < script.frames;
        loop {
            if attempt {
                fault = Value::Null;
                let inputs = script
                    .inputs
                    .get(session.frame as usize)
                    .into_iter()
                    .flatten()
                    .filter_map(|item| {
                        let name = item.get("type")?.as_str()?;
                        let data = item.get("data")?;
                        let (layout, decl) = self
                            .linked
                            .decls
                            .iter()
                            .find(|(id, decl)| id.as_str() == name || decl.id.name == name)?;
                        let value = lower::transform(
                            &self.linked,
                            &self.tables,
                            &decl.api.result,
                            data,
                            false,
                        )
                        .ok()?;
                        Some(Event {
                            layout: layout.clone(),
                            value,
                        })
                    })
                    .collect();
                match session.step(&self.systems, inputs, fresh_meter())? {
                    Err(failure) => fault = self.fault(failure)?,
                    Ok(segments) => {
                        view_errors.clear();
                        let mut view = session.clone();
                        view.frame -= 1;
                        for (index, id) in self.views.iter().enumerate() {
                            if let Err(error) =
                                view.root(id, segments + index as u64, true, fresh_meter())?
                            {
                                view_errors.push(self.fault(error)?);
                            }
                        }
                        session.output = view.output;
                        session.overlay = view.overlay;
                    }
                }
            }
            let mut resources = serde_json::Map::new();
            for (id, d) in &self.linked.decls {
                if d.kind == Kind::Resource {
                    resources.insert(
                        d.id.name.clone(),
                        lower::transform(
                            &self.linked,
                            &self.tables,
                            &d.api.result,
                            &session
                                .world
                                .read(&Place {
                                    root: Root::Resource(id.clone()),
                                    path: vec![],
                                })
                                .map_err(|_| "资源根失效")?,
                            true,
                        )?,
                    );
                }
            }
            let events = session.events.iter().map(|event| {
                let decl = self.linked.decls.get(&event.layout).ok_or("事件缺声明")?;
                Ok(json!({"type":decl.id.name,"data":lower::transform(&self.linked,&self.tables,&decl.api.result,&event.value,true)?}))
            }).collect::<Check<Vec<_>>>()?;
            let entities = session
                .world
                .entity_snapshot()
                .into_iter()
                .map(|(entity, components)| {
                    let mut fields = serde_json::Map::from_iter([("id".into(), json!(entity))]);
                    for (component, value) in components {
                        let decl = &self.linked.decls[&component];
                        fields.insert(
                            decl.id.name.clone(),
                            lower::transform(
                                &self.linked,
                                &self.tables,
                                &decl.api.result,
                                &value,
                                true,
                            )?,
                        );
                    }
                    Ok(Value::Object(fields))
                })
                .collect::<Check<Vec<_>>>()?;
            output(
                json!({"frame":session.frame,"fault":fault,"resources":resources,"registries":registries,"entities":entities,"events":events,"overlay":session.overlay,"viewErrors":view_errors,"output":session.output,"log":session.log,"tasks":session.task_count(),"mods":self.linked.mods}),
            );
            if initial && session.frame < script.frames && fault.is_null() {
                continue;
            }
            initial = false;
            loop {
                match controls.next() {
                    Some(Control::BadLoad) => {
                        if load_modules(vec![], 1, script).is_ok() {
                            return Err("无效的新程序未遭拒绝".into());
                        }
                    }
                    Some(Control::Retry) => {
                        attempt = !fault.is_null();
                        break;
                    }
                    Some(Control::Snapshot) => {
                        attempt = false;
                        break;
                    }
                    None => return Ok(()),
                }
            }
        }
    }
}
