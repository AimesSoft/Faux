#![forbid(unsafe_code)]
pub mod link;
mod lower;
pub mod resume;
mod stage;
use faux::core::{Artifact, Domain, Kind};
use faux_exec::{
    abi::{Change, Fact},
    ir::Program,
    model::{Place, Root, World},
    reference::Status,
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
    pub inputs: Vec<Vec<Value>>,
    #[serde(default = "budget")]
    pub budget: u64,
    #[serde(default = "fuel")]
    pub fuel: u64,
    #[serde(default = "depth")]
    pub depth: u64,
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
    linked: Linked,
    tables: stage::Tables,
}
pub fn load(artifacts: Vec<Artifact>, script: &Script) -> Check<Loaded> {
    let mut linked = link(artifacts.clone(), None)?;
    let tables = stage::freeze(&mut linked)?;
    linked.verify_effects(&artifacts)?;
    let pool = lower::config(&linked, script.budget, script.fuel)?;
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
    if systems
        .iter()
        .any(|id| linked.domains[&linked.decls[id].id.pkg] != Domain::Sim)
    {
        return Err("未支持提交后表现系统".into());
    }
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
        linked,
        tables,
    })
}
impl Loaded {
    pub fn run(&mut self, script: &Script, mut output: impl FnMut(Value)) -> Check<()> {
        let mut world = World::new(&self.program.config);
        let mut frame = 0;
        let mut fault = Value::Null;
        let registries = self
            .tables
            .iter()
            .map(|(id, rows)| (self.linked.decls[id].id.name.clone(), json!(rows)))
            .collect::<serde_json::Map<_, _>>();
        loop {
            if frame < script.frames {
                let mut pending = world.clone();
                for (segment, id) in self.systems.iter().enumerate() {
                    self.program.config.entry = id.clone();
                    let mut state = self.program.start()?;
                    state.world = pending;
                    state.frame = frame;
                    let mut trace = vec![];
                    match state.advance(&self.program, &mut trace)? {
                        Status::Done(_) => (),
                        Status::Suspended => return Err("未支持挂起的系统任务".into()),
                        Status::Failed(kind) => {
                            let event = trace
                                .iter()
                                .rev()
                                .find(|line| line.contains(" ! "))
                                .ok_or("执行器未返回故障位点")?;
                            let (_, tail) = event.split_once(' ').ok_or("故障轨迹缺段")?;
                            let (site, _) = tail.split_once(' ').ok_or("故障轨迹缺位点")?;
                            let site: faux_exec::ir::Site = site.parse()?;
                            let (owner, key, path): (String, String, Vec<Value>) =
                                serde_json::from_str(&site.node)
                                    .map_err(|_| "源节点身份格式错误")?;
                            let (pkg, name) = owner.split_once("::").ok_or("源节点缺声明身份")?;
                            let label = if kind == faux_exec::model::Fault::OverlappingInout {
                                "Overlap".into()
                            } else {
                                format!("{kind:?}")
                            };
                            fault = json!({"kind":label,"frame":frame,"segment":segment,"semanticSite":{"decl":{"pkg":pkg,"name":name},"key":key,"path":path,"operation":site.ordinal},"module":pkg,"function":name,"isMod":self.linked.mods.iter().any(|m|m==pkg)});
                        }
                    }
                    pending = state.world;
                    if !fault.is_null() {
                        break;
                    }
                }
                if fault.is_null() {
                    world = pending;
                    frame += 1
                }
            }
            let mut resources = serde_json::Map::new();
            for (id, d) in &self.linked.decls {
                if d.kind == Kind::Resource {
                    resources.insert(
                        d.id.name.clone(),
                        lower::transform(
                            &self.linked,
                            &d.api.result,
                            &world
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
            output(
                json!({"frame":frame,"fault":fault,"resources":resources,"registries":registries,"entities":[],"events":[],"overlay":[],"viewErrors":[],"output":[],"log":[],"tasks":0,"mods":self.linked.mods}),
            );
            if frame == script.frames || !fault.is_null() {
                break;
            }
        }
        Ok(())
    }
}
