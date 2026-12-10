//! 从真实执行路径截取区域入口状态，并用同一份状态重放各遍产物。

use super::{Activation, Failure, Machine, Pairing, State, Stepper, same};
use crate::{ir::Module, verify};
use faux_exec::{
    abi::{Id, Names},
    ir::{Program, Site},
    model::World,
    reference::{
        Event, ExternFn, ExternHandler, FrameEffects, FrameMeter, Launch, Operand, Status,
    },
    snapshot::{Snapshots, TimerDump, WorldDump, WorldSnapshot},
};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    sync::{Arc, Mutex},
};

/// 入口种类：根入口、普通调用、进入下层和跨帧恢复。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum EntryKind {
    Root,
    Call,
    Layer,
    Resume,
}

impl fmt::Display for EntryKind {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            out,
            "{}",
            match self {
                Self::Root => "根入口",
                Self::Call => "调用",
                Self::Layer => "下层",
                Self::Resume => "恢复",
            }
        )
    }
}

/// 一次入口截取。调用者的后续计算不属于本段，故只保留最上方激活；
/// 世界仍保留调用者的局部，位置和见证可以按原样解析。
#[derive(Clone)]
pub struct Entry {
    kind: EntryKind,
    point: Site,
    activation: Activation,
    world: World,
    frame: u64,
    serial: u64,
    texts: Vec<String>,
    budget: u64,
    fuel: u64,
    segment: u64,
    visible: Vec<Event>,
    inputs: Vec<Event>,
    timers: Vec<(u64, Launch)>,
    snapshots: Snapshots,
    externs: Arc<BTreeMap<String, ExternFn>>,
    extern_handler: Option<ExternHandler>,
}

impl Entry {
    pub fn region(&self) -> &str {
        &self.activation.function
    }

    pub fn point(&self) -> &Site {
        &self.point
    }

    pub fn kind(&self) -> EntryKind {
        self.kind
    }
}

/// 一次真实运行看到的入口计数与截取。
#[derive(Clone, Default)]
pub struct Recording {
    entries: Vec<Entry>,
    counts: BTreeMap<String, usize>,
    seen: BTreeMap<(String, Site, EntryKind), usize>,
}

impl Recording {
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub fn count(&self, region: &str) -> usize {
        self.counts.get(region).copied().unwrap_or(0)
    }

    /// 按实际进入次数取热区域；次数相同时按名字排序，结果确定。
    pub fn hot_regions(&self, limit: usize) -> Vec<String> {
        let mut regions = self.counts.iter().collect::<Vec<_>>();
        regions.sort_by(|(a, left), (b, right)| right.cmp(left).then_with(|| a.cmp(b)));
        regions
            .into_iter()
            .take(limit)
            .map(|(region, _)| region.clone())
            .collect()
    }

    /// 只保留指定区域的截取，顺序与真实执行一致。
    pub fn select(&self, regions: &[String]) -> Vec<Entry> {
        let selected = regions.iter().cloned().collect::<BTreeSet<_>>();
        self.entries
            .iter()
            .filter(|entry| selected.contains(&entry.activation.function))
            .cloned()
            .collect()
    }
}

#[derive(Clone, Default)]
struct Context {
    visible: Vec<Event>,
    inputs: Vec<Event>,
    timers: Vec<(u64, Launch)>,
    // 原样步进器的出箱不公开，用影子状态补足嵌套入口的快照上下文。
    pending_timers: Vec<(u64, Launch)>,
    snapshots: Snapshots,
    externs: Arc<BTreeMap<String, ExternFn>>,
    extern_handler: Option<ExternHandler>,
}

/// 挂在求值器会话上的记录器；每个入口键最多截取三次。
#[derive(Clone)]
pub struct Recorder {
    inner: Arc<Mutex<Recording>>,
    context: Context,
    callbacks: Arc<Mutex<Vec<Callback>>>,
    capture_entries: bool,
    observe_callbacks: bool,
}

impl Default for Recorder {
    fn default() -> Self {
        Self {
            inner: Arc::new(Mutex::new(Recording::default())),
            context: Context::default(),
            callbacks: Arc::new(Mutex::new(vec![])),
            capture_entries: true,
            observe_callbacks: false,
        }
    }
}

impl Recorder {
    fn observer() -> Self {
        Self {
            capture_entries: false,
            observe_callbacks: true,
            ..Self::default()
        }
    }

    pub(crate) fn callback(&self, name: &str, args: Vec<Value>) {
        if self.observe_callbacks {
            self.callbacks.lock().unwrap().push(Callback {
                name: name.into(),
                args,
            });
        }
    }

    fn take_callbacks(&self) -> Vec<Callback> {
        self.callbacks.lock().unwrap().clone()
    }
}

impl Recorder {
    pub(crate) fn begin(
        &mut self,
        visible: Vec<Event>,
        inputs: Vec<Event>,
        timers: Vec<(u64, Launch)>,
        snapshots: Snapshots,
        externs: Arc<BTreeMap<String, ExternFn>>,
        extern_handler: Option<ExternHandler>,
    ) {
        self.context = Context {
            visible,
            inputs,
            timers,
            pending_timers: vec![],
            snapshots,
            externs,
            extern_handler,
        };
    }

    pub(crate) fn capture(
        &mut self,
        state: &State,
        machine: &Machine,
        stepper: &Stepper,
        kind: EntryKind,
    ) {
        if !self.capture_entries {
            return;
        }
        let activation = state.task.last().expect("没有入口激活");
        let point = match activation
            .resume
            .as_ref()
            .and_then(|resume| resume.saved.as_ref())
        {
            Some(saved) => saved.point.clone(),
            None => machine.program.regions[&activation.function].steps[0]
                .site
                .clone(),
        };
        let mut recording = self.inner.lock().unwrap();
        *recording
            .counts
            .entry(activation.function.clone())
            .or_default() += 1;
        let seen = recording
            .seen
            .entry((activation.function.clone(), point.clone(), kind))
            .or_default();
        if *seen >= 3 {
            return;
        }
        *seen += 1;
        recording.entries.push(Entry {
            kind,
            point,
            activation: activation.clone(),
            world: state.world.clone(),
            frame: state.frame,
            serial: state.serial,
            texts: state.texts.clone(),
            budget: stepper.budget,
            fuel: stepper.fuel,
            segment: stepper.segment,
            visible: self.context.visible.clone(),
            inputs: self.context.inputs.clone(),
            timers: self.context.timers.clone(),
            snapshots: self.context.snapshots.clone(),
            externs: Arc::clone(&self.context.externs),
            extern_handler: self.context.extern_handler.clone(),
        });
    }

    pub(crate) fn schedule(
        &mut self,
        frame: u64,
        delay: i32,
        target: Id,
        args: Names<Operand>,
        owner: Option<Id>,
    ) {
        let due = frame
            .checked_add(delay.max(1) as u64)
            .expect("定时到期帧溢出");
        self.context.pending_timers.push((
            due,
            Launch {
                target,
                args,
                owner,
            },
        ));
    }

    pub(crate) fn snapshot(&mut self, world: &World, frame: u64, handle: u64) {
        let mut timers =
            Vec::with_capacity(self.context.timers.len() + self.context.pending_timers.len());
        for (due, launch) in self
            .context
            .timers
            .iter()
            .chain(&self.context.pending_timers)
        {
            let mut args = Names::new();
            for (param, operand) in &launch.args {
                let Operand::Data(value) = operand else {
                    unreachable!("定时实参不是值")
                };
                args.insert(param.clone(), value.clone());
            }
            timers.push(TimerDump {
                due: *due,
                target: launch.target.clone(),
                args,
                metered: launch.owner.is_some(),
            });
        }
        assert_eq!(handle as usize, self.context.snapshots.len());
        self.context.snapshots.capture(WorldSnapshot {
            world: WorldDump {
                frame,
                born: world.born(),
                resources: world.resource_snapshot(),
                entities: world.entity_snapshot(),
            },
            timers,
        });
    }

    pub fn finish(self) -> Recording {
        self.inner.lock().unwrap().clone()
    }
}

/// 一个优化遍：输入当前模块，输出下一份模块。
pub type Pass = fn(&Module) -> Module;

/// 逐遍校验并从每个截取入口重放；每遍产物同时与原始构形比较。
pub fn check_passes(
    program: &Program,
    baseline: &Module,
    passes: &[(&str, Pass)],
    entries: &[Entry],
) -> Result<(), String> {
    if entries.is_empty() {
        return Err("没有可重放的入口".into());
    }
    verify::verify(baseline).map_err(|errors| format!("基准构形未通过校验：{errors:#?}"))?;
    let expected = entries
        .iter()
        .map(|entry| {
            observe(program, baseline, entry).map_err(|err| {
                format!(
                    "基准 {} {} @{}：{err}",
                    entry.kind,
                    entry.region(),
                    entry.point()
                )
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    let mut current = baseline.clone();
    for (name, pass) in passes {
        current = pass(&current);
        verify::verify(&current)
            .map_err(|errors| format!("遍 {name} 的产物未通过校验：{errors:#?}"))?;
        for (entry, expected) in entries.iter().zip(&expected) {
            let actual = observe(program, &current, entry).map_err(|err| {
                format!(
                    "遍 {name}，{} {} @{}：{err}",
                    entry.kind,
                    entry.region(),
                    entry.point()
                )
            })?;
            compare(expected, &actual).map_err(|err| {
                format!(
                    "遍 {name}，{} {} @{}：{err}",
                    entry.kind,
                    entry.region(),
                    entry.point()
                )
            })?;
        }
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq)]
struct Callback {
    name: String,
    args: Vec<Value>,
}

struct Observation {
    outcome: Result<Status, Failure>,
    world: World,
    segments: Vec<faux_exec::reference::Segment>,
    effects: FrameEffects,
    meter: FrameMeter,
    callbacks: Vec<Callback>,
}

fn observe(program: &Program, module: &Module, entry: &Entry) -> Result<Observation, String> {
    let machine = Machine::new(module, program);
    let mut activation = entry.activation.clone();
    activation.values.fill(None);
    let function = machine.function(&activation.function);
    // 恢复位点按语义位置重新绑定，基本块重编号后仍能重放。
    let block = match activation
        .resume
        .as_ref()
        .and_then(|resume| resume.saved.as_ref())
    {
        Some(saved) => function
            .blocks
            .iter()
            .find(|block| {
                block
                    .body
                    .iter()
                    .map(|inst| &inst.at)
                    .chain(std::iter::once(&block.end.at))
                    .flatten()
                    .any(|at| at.site == saved.point)
            })
            .map(|block| block.id)
            .ok_or_else(|| {
                format!(
                    "{} 的恢复位点 {} 不在任何基本块",
                    activation.function, saved.point
                )
            })?,
        None => function.blocks[0].id,
    };
    activation.resume.as_mut().unwrap().block = block;
    let mut state = State {
        world: entry.world.clone(),
        task: vec![activation],
        frame: entry.frame,
        serial: entry.serial,
        check_counts: Default::default(),
        load_counts: Default::default(),
        texts: entry.texts.clone(),
    };
    let mut recorder = Recorder::observer();
    recorder.begin(
        entry.visible.clone(),
        entry.inputs.clone(),
        entry.timers.clone(),
        entry.snapshots.clone(),
        entry.externs.clone(),
        entry.extern_handler.clone(),
    );
    let mut recorder = Some(recorder);
    let mut stepper =
        faux_exec::reference::Stepper::new(program, entry.budget, entry.fuel, entry.segment)
            .with_context(
                Arc::new(faux_exec::reference::addresses(program)),
                entry.visible.clone(),
                entry.inputs.clone(),
                entry.timers.clone(),
                entry.snapshots.clone(),
                entry.externs.clone(),
                entry.extern_handler.clone(),
            );
    let outcome = state.execute_recorded(&machine, &mut stepper, &mut recorder);
    let segments = match &outcome {
        Ok(Status::Suspended) => state
            .segments(&machine)
            .map_err(|failure| format!("挂起状态换不回执行形：{failure:?}"))?,
        _ => vec![],
    };
    let meter = FrameMeter {
        budget: stepper.budget,
        fuel: stepper.fuel,
    };
    let effects = stepper.into_effects();
    let callbacks = recorder.unwrap().take_callbacks();
    Ok(Observation {
        outcome,
        world: state.world,
        segments,
        effects,
        meter,
        callbacks,
    })
}

fn compare(expected: &Observation, actual: &Observation) -> Result<(), String> {
    match (&expected.outcome, &actual.outcome) {
        (Err(left), Err(right)) => same(left, right, "故障")?,
        (Ok(left), Ok(right)) => same(left, right, "段结果")?,
        (left, right) => {
            return Err(format!("结果不同：参考 {left:?}，被测 {right:?}"));
        }
    }
    same(&expected.callbacks, &actual.callbacks, "外部调用序列")?;
    same(
        &(expected.meter.budget, expected.meter.fuel),
        &(actual.meter.budget, actual.meter.fuel),
        "余额",
    )?;
    if expected.outcome.is_err() {
        return Ok(());
    }
    same(&expected.effects, &actual.effects, "出箱与快照")?;
    let mut pairing = Pairing::default();
    pairing
        .world(&expected.world, &actual.world)
        .map_err(|err| format!("世界：{err}"))?;
    if matches!(expected.outcome, Ok(Status::Suspended)) {
        pairing
            .task(&expected.segments, &actual.segments)
            .map_err(|err| format!("任务：{err}"))?;
    }
    Ok(())
}
