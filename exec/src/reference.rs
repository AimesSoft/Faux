use crate::{abi::*, check::data, ir::*, model::*};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Operand {
    Data(Value),
    Place(Place),
    Cursor { candidates: Vec<Root>, index: usize },
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Segment {
    pub activation: u64,
    pub region: Id,
    pub point: Site,
    pub result: Option<Id>,
    pub layer: bool,
    pub window: Names<Operand>,
    pub slots: Names<Operand>,
    pub owner: Option<Id>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Task {
    pub session: Id,
    pub schema: Id,
    pub segments: Vec<Segment>,
}
#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    Done(Value),
    Suspended,
    Failed(Fault),
}
#[derive(Clone, Debug, PartialEq)]
pub struct State {
    pub world: World,
    pub task: Task,
    pub frame: u64,
    serial: u64,
}
struct Driver<'a> {
    program: &'a Program,
    trace: &'a mut Vec<String>,
    budget: u64,
    fuel: u64,
    segment: u64,
}

impl Program {
    fn segment(
        &self,
        id: &str,
        activation: u64,
        window: Names<Operand>,
        owner: Option<Id>,
        result: Option<Id>,
        layer: bool,
    ) -> Segment {
        let region = &self.regions[id];
        Segment {
            activation,
            region: id.into(),
            point: region.steps[0].site.clone(),
            result,
            layer,
            slots: window.clone(),
            window,
            owner: region.header.owner.clone().or(owner),
        }
    }
    pub fn start(&self) -> Result<State, String> {
        self.check()?;
        Ok(State {
            world: World::new(&self.config),
            task: Task {
                session: self.config.session.clone(),
                schema: "exec.1".into(),
                segments: vec![self.segment(
                    &self.config.entry,
                    1,
                    Names::new(),
                    None,
                    None,
                    false,
                )],
            },
            frame: 0,
            serial: 1,
        })
    }
    pub fn run(&self) -> Result<(Vec<String>, Status), String> {
        let mut state = self.start()?;
        let mut trace = vec![];
        loop {
            let status = state.advance(self, &mut trace)?;
            if status != Status::Suspended {
                return Ok((trace, status));
            }
        }
    }
}

impl State {
    pub fn advance(
        &mut self,
        program: &Program,
        trace: &mut Vec<String>,
    ) -> Result<Status, String> {
        if self.task.session != program.config.session || self.task.schema != "exec.1" {
            return Err("续体的会话或格式不符".into());
        }
        if self.task.segments.is_empty() {
            return Err("任务已结束".into());
        }
        let checkpoint = self.clone();
        self.frame += 1;
        let mut driver = Driver {
            program,
            trace,
            budget: program.config.budget,
            fuel: program.config.fuel,
            segment: 0,
        };
        let status = (|| -> Outcome<Status> {
            if self.frame > 1
                && let Some(id) = &program.config.before_resume
            {
                let pending = std::mem::take(&mut self.task.segments);
                self.serial += 1;
                self.task.segments.push(program.segment(
                    id,
                    self.serial,
                    Names::new(),
                    None,
                    None,
                    false,
                ));
                let status = driver.execute(self)?;
                assert!(matches!(status, Status::Done(_)), "帧首系统不得让出");
                self.task.segments = pending;
                driver.segment += 1;
            }
            driver.execute(self)
        })();
        match status {
            Ok(status) => {
                if status == Status::Suspended {
                    let bytes = serde_json::to_vec(&self.task).unwrap();
                    self.task = serde_json::from_slice(&bytes).unwrap();
                }
                driver.trace.push(format!("commit {}", self.frame));
                Ok(status)
            }
            Err(fault) => {
                driver.trace.push(format!("rollback {}", self.frame));
                *self = checkpoint;
                Ok(Status::Failed(fault))
            }
        }
    }
}
impl Driver<'_> {
    fn execute(&mut self, state: &mut State) -> Outcome<Status> {
        use Op::*;
        loop {
            let frame = state.task.segments.last().unwrap().clone();
            let region = &self.program.regions[&frame.region];
            let pc = region.target(&frame.point.to_string()).unwrap();
            let step = &region.steps[pc];
            let types = region.types();
            let cfg = &self.program.config;
            let mut sites = step.micro_ops().map(|micro| micro.unwrap().0.ordinal);
            let mut ordinal = sites.next().unwrap();
            let prefix = |ordinal| {
                format!(
                    "{}.{} {}:{}",
                    state.frame, self.segment, step.site.node, ordinal
                )
            };
            let emit = |trace: &mut Vec<String>, ordinal, event: &str| {
                trace.push(format!("{} {event}", prefix(ordinal)))
            };
            let slots = &frame.slots;
            let val = |id: &Id| match &slots[id] {
                Operand::Data(v) => v.clone(),
                _ => unreachable!(),
            };
            let int = |id: &Id| val(id).as_i64().unwrap() as i32;
            let place = |id: &Id| match &slots[id] {
                Operand::Place(p) => p.clone(),
                _ => unreachable!(),
            };
            let mut next = region.steps.get(pc + 1).map(|s| s.site.clone());
            let mut write = None;
            let mut child = None;
            let mut done = None;
            let mut suspend = false;
            let mut event = serde_json::to_value(&step.op).unwrap();
            let mut label = match &mut event {
                Value::Object(map) => map.keys().next().unwrap().clone(),
                Value::String(s) => s.clone(),
                _ => unreachable!(),
            };
            let result = (|| -> Outcome<()> {
                match &step.op {
                    Int(dst, n) => write = Some((dst, Operand::Data(json!(n)))),
                    Less(dst, a, b) => write = Some((dst, Operand::Data(json!(int(a) < int(b))))),
                    Add(dst, a, b) => {
                        write = Some((
                            dst,
                            Operand::Data(json!(
                                int(a).checked_add(int(b)).ok_or(Fault::Overflow)?
                            )),
                        ))
                    }
                    Copy(dst, src) => write = Some((dst, slots[src].clone())),
                    Local(dst, src) => {
                        write = Some((
                            dst,
                            Operand::Place(state.world.local(
                                frame.activation,
                                data(&types[src]),
                                &val(src),
                                cfg,
                            )),
                        ))
                    }
                    Resource(dst, key) => {
                        write = Some((
                            dst,
                            Operand::Place(Place {
                                root: Root::Resource(key.clone()),
                                path: vec![],
                            }),
                        ))
                    }
                    Component(dst, born, key) => {
                        write = Some((
                            dst,
                            Operand::Place(Place {
                                root: state.world.component(*born, key)?,
                                path: vec![],
                            }),
                        ))
                    }
                    Field(dst, src, arg)
                    | Case(dst, src, arg)
                    | Index(dst, src, arg)
                    | Key(dst, src, arg) => {
                        let projection = match &step.op {
                            Field(..) => Projection::Field(arg.clone()),
                            Case(..) => Projection::Case(arg.clone()),
                            Index(..) => Projection::Index(int(arg)),
                            Key(..) => Projection::Key(int(arg)),
                            _ => unreachable!(),
                        };
                        write = Some((
                            dst,
                            Operand::Place(state.world.project(place(src), projection)?),
                        ))
                    }
                    Read(dst, src) => {
                        write = Some((dst, Operand::Data(state.world.read(&place(src))?)))
                    }
                    TryRead(dst, src) => {
                        write = Some((
                            dst,
                            Operand::Data(match state.world.read(&place(src)) {
                                Ok(value) => json!({"some":value}),
                                Err(Fault::InvalidLocation) => Value::Null,
                                Err(fault) => return Err(fault),
                            }),
                        ))
                    }
                    Write(dst, src) => {
                        state
                            .world
                            .write(&place(dst), data(&types[src]), &val(src), cfg)?;
                        label += &format!(" {}", val(src))
                    }
                    Put(dst, key, src) => {
                        state
                            .world
                            .put(&place(dst), int(key), data(&types[src]), &val(src), cfg)?
                    }
                    Remove(dst, key) => state.world.remove(&place(dst), int(key))?,
                    Insert(dst, key, src) => state.world.resize(
                        &place(dst),
                        int(key),
                        Some((data(&types[src]), &val(src))),
                        cfg,
                    )?,
                    Erase(dst, key) => state.world.resize(&place(dst), int(key), None, cfg)?,
                    Sort(dst) | Clear(dst) => state
                        .world
                        .reorder(&place(dst), matches!(step.op, Clear(..)))?,
                    Install(born, key, src) => state.world.install(*born, key, &val(src), cfg)?,
                    Detach(born, key) => state.world.detach(*born, key)?,
                    Open(dst, key) => {
                        write = Some((
                            dst,
                            Operand::Cursor {
                                candidates: state.world.candidates(key),
                                index: 0,
                            },
                        ))
                    }
                    Row(dst, cursor, end) => {
                        let Operand::Cursor { candidates, index } = &mut state
                            .task
                            .segments
                            .last_mut()
                            .unwrap()
                            .slots
                            .get_mut(cursor)
                            .unwrap()
                        else {
                            unreachable!()
                        };
                        let mut found = None;
                        while let Some(root) = candidates.get(*index) {
                            *index += 1;
                            if state.world.installed(root) {
                                found = Some(root.clone());
                                break;
                            }
                        }
                        if let Some(root) = found {
                            write = Some((dst, Operand::Place(Place { root, path: vec![] })))
                        } else {
                            next = Some(end.parse().unwrap());
                            label += " end"
                        }
                    }
                    Call(_, _, _) | Next(_, _) | Back(_) => {
                        let transition = match &step.op {
                            Call(dst, _, args) | Next(dst, args) => {
                                let target = match &step.op {
                                    Call(_, key, _) => key,
                                    Next(..) => region.header.lower.as_ref().unwrap(),
                                    _ => unreachable!(),
                                };
                                let layer = matches!(step.op, Next(..));
                                let mut window = if layer {
                                    frame.window.clone()
                                } else {
                                    Names::new()
                                };
                                for (key, src) in args {
                                    window.insert(key.clone(), slots[src].clone());
                                }
                                let mut exclusive = vec![];
                                label = "Disjoint".into();
                                for (key, ty) in
                                    &self.program.regions[target].header.signature.params
                                {
                                    if matches!(ty, Ty::Inout(_)) {
                                        let Operand::Place(p) = &window[key] else {
                                            unreachable!()
                                        };
                                        if exclusive.iter().any(|other| p.overlaps(other)) {
                                            return Err(Fault::OverlappingInout);
                                        }
                                        exclusive.push(p.clone());
                                    }
                                }
                                emit(self.trace, ordinal, &label);
                                ordinal = sites.next().unwrap();
                                Some((dst, target, layer, window))
                            }
                            _ => None,
                        };
                        label = format!("Charge {}", frame.owner.as_deref().unwrap_or("base"));
                        if self.budget == 0 {
                            return Err(Fault::Abandoned);
                        }
                        self.budget -= 1;
                        if frame.owner.is_some() {
                            if self.fuel == 0 {
                                return Err(Fault::FuelExhausted);
                            }
                            self.fuel -= 1;
                        }
                        label += &format!(" {}/{}", self.budget, self.fuel);
                        emit(self.trace, ordinal, &label);
                        ordinal = sites.next().unwrap();
                        if let Some((dst, target, layer, window)) = transition {
                            label = format!("{} {target}", if layer { "Next" } else { "Call" });
                            let activation = if layer {
                                frame.activation
                            } else {
                                state.serial += 1;
                                state.serial
                            };
                            child = Some(self.program.segment(
                                target,
                                activation,
                                window,
                                frame.owner.clone(),
                                Some(dst.clone()),
                                layer,
                            ))
                        } else if let Back(key) = &step.op {
                            label = "Back".into();
                            next = Some(key.parse().unwrap());
                        }
                    }
                    Branch(test, yes, no) => {
                        let target = if val(test) == json!(true) { yes } else { no };
                        next = Some(target.parse().unwrap());
                        label += &format!(" {target}")
                    }
                    Jump(key) => next = Some(key.parse().unwrap()),
                    Yield => suspend = true,
                    Return(src) => {
                        let result = val(src);
                        label += &format!(" {result}");
                        done = Some(result)
                    }
                }
                Ok(())
            })();
            if let Err(fault) = result {
                let chain = state
                    .task
                    .segments
                    .iter()
                    .map(|segment| segment.region.as_str())
                    .collect::<Vec<_>>()
                    .join("/");
                let owner = frame.owner.as_deref().unwrap_or("base");
                emit(
                    self.trace,
                    ordinal,
                    &format!("{label} ! {fault:?} owner={owner} chain={chain}"),
                );
                return Err(fault);
            }
            if let Some((id, operand)) = write {
                if let Operand::Data(v) = &operand {
                    label += &format!(" {v}");
                }
                state
                    .task
                    .segments
                    .last_mut()
                    .unwrap()
                    .slots
                    .insert(id.clone(), operand);
            }
            emit(self.trace, ordinal, &label);
            if let Some(result) = done {
                state.task.segments.pop();
                if !frame.layer {
                    state.world.leave(frame.activation)
                }
                if let Some(parent) = state.task.segments.last_mut() {
                    parent
                        .slots
                        .insert(frame.result.unwrap(), Operand::Data(result));
                } else {
                    return Ok(Status::Done(result));
                }
            } else {
                state.task.segments.last_mut().unwrap().point = next.unwrap();
                if let Some(child) = child {
                    state.task.segments.push(child)
                }
                if suspend {
                    return Ok(Status::Suspended);
                }
            }
        }
    }
}
