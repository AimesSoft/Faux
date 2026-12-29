//! 运行器：装载内容，一帧一帧推进，出故障时回到帧首。
//!
//! 一帧里先执行到期的动作，再按排好的顺序执行各个系统，然后是就绪的任务。
//! 每一段执行发出的事件和启动的任务在这一段正常结束后才公开。任何一段出故障，
//! 整帧不算数：状态回到帧首，会话停在故障上，由外壳决定重试还是换一组模组。

use crate::code::{Float, Program, Tag, Value};
use crate::code::Num;
use crate::number::{fixed, integer, num};
use crate::resolve::SymId;
use crate::save::{LoadReport, SaveData};
use crate::types::Ty;
use crate::vm::{Fault, Machine, Native, Outcome, Request, State, Task, Trouble, fix_to_f64};
use std::cell::OnceCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write;
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// 模组的代码每帧最多做这么多次调用和循环。
const FUEL_PER_FRAME: u64 = 5_000_000;
/// 不管是谁的代码，一帧里总共最多做这么多次；超过了外壳就放弃这一帧。
const BUDGET_PER_FRAME: u64 = 200_000_000;

/// 源码使用点分全名，制品也接受链接名。短名必须唯一，不能因扩展的装载顺序改变目标。
pub fn resolve_input<'a, T>(
    ty: &str,
    candidates: impl Iterator<Item = (&'a str, &'a str, T)>,
) -> Result<Option<T>, String> {
    let path = ty.rsplit_once("::").or_else(|| ty.rsplit_once('.'));
    let mut matches = candidates.filter_map(|(module, name, value)| {
        path.map_or(ty == name, |pair| pair == (module, name)).then_some(value)
    });
    let first = matches.next();
    if matches.next().is_some() {
        return Err(format!("输入类型 `{ty}` 不唯一，请指定模块名"));
    }
    Ok(first)
}

/// JSON 快照沿用唯一短名。冲突按整组声明判定，不能随当帧实体或事件的有无改变。
pub fn snapshot_conflicts<'a, K: Copy + Eq + std::hash::Hash>(
    names: impl IntoIterator<Item = (K, &'a str)>,
) -> HashSet<K> {
    let mut seen = HashMap::new();
    let mut conflicts = HashSet::new();
    for (id, name) in names {
        if let Some(previous) = seen.insert(name, id) {
            conflicts.extend([previous, id]);
        }
    }
    conflicts
}

/// 一次故障的记录。
#[derive(Clone, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Record {
    pub kind: &'static str,
    pub segment: usize,
    pub semantic_site: serde_json::Value,
    pub message: String,
    /// 出故障的那条指令属于哪个模块，在哪个文件的哪里。
    pub module: String,
    pub file: String,
    pub line: u32,
    pub col: u32,
    pub function: String,
    pub frame: u64,
    pub is_mod: bool,
}

impl Record {
    pub fn json(&self) -> String {
        serde_json::to_string(self).expect("故障记录只包含 JSON 数据")
    }
}

enum Status {
    Ready,
    Faulted { inputs: Vec<Value>, record: Record },
}

pub struct Session {
    limits: (u64, u64),
    segment_index: usize,
    machine: Machine,
    snapshot_keys: OnceCell<HashMap<SymId, String>>,
    transient_defaults: BTreeMap<SymId, Value>,
    initial_tags: u64,
    status: Status,
    save_dir: Option<PathBuf>,
    /// 上一个提交的帧里发出的事件。
    pub events: Vec<Value>,
    published: Vec<(usize, Value)>,
    /// 外壳处理请求的记录。
    pub log: Vec<String>,
    pub output: Vec<String>,
    /// 表现域这一帧画的东西，以及表现域出的错。
    pub overlay: Vec<Request>,
    /// 最近一次成功提交的模拟请求，供宿主处理。重试失败时不对外投递。
    pub host_requests: Vec<Request>,
    pub view_errors: Vec<Record>,
}

impl Session {
    /// 装载：登记外壳实现的外部函数和内容，算出常量，建立资源。
    pub fn new(code: Program, natives: &[(&str, Native)]) -> Result<Session, Box<Record>> {
        Self::with_limits(code, natives, BUDGET_PER_FRAME, FUEL_PER_FRAME)
    }

    /// 外部作品在独立会话中执行，装载、帧和单次调用使用调用方的配额上限。
    pub fn with_limits(code: Program, natives: &[(&str, Native)], budget: u64, fuel: u64) -> Result<Session, Box<Record>> {
        Self::with_shared_limits(Rc::new(code), natives, budget, fuel)
    }

    /// 复用只读的程序指令，每次仍重新装载常量、资源、实体和配额。
    pub fn with_shared_limits(code: Rc<Program>, natives: &[(&str, Native)], budget: u64, fuel: u64) -> Result<Session, Box<Record>> {
        let mut machine = Machine::new(code.clone(), natives);
        for (id, _, zero) in &code.resources {
            machine.state.world.resources.insert(*id, zero.clone());
        }
        let mut session = Session {
            limits: (budget, fuel),
            machine,
            snapshot_keys: OnceCell::new(),
            transient_defaults: BTreeMap::new(),
            initial_tags: 0,
            segment_index: 0,
            status: Status::Ready,
            save_dir: None,
            events: vec![],
            published: vec![],
            log: vec![],
            output: vec![],
            overlay: vec![],
            host_requests: vec![],
            view_errors: vec![],
        };
        session.machine.budget = budget;
        session.machine.fuel = fuel;
        let load = |session: &mut Session, task: Task, func: usize| -> Result<Value, Box<Record>> {
            match session.machine.run(task) {
                Ok(Outcome::Done(value)) => Ok(value),
                Ok(Outcome::Suspended(_)) => Err(Box::new(session.record(&Fault { trouble: Trouble::Internal("装载时不能让出".into()), func, pc: 0, types: vec![] }))),
                Err(fault) => Err(Box::new(session.record(&fault))),
            }
        };
        // 数据可以按需求常量；装载结束前也求出还未被使用的常量。
        for (index, (func, after)) in code.stages.iter().enumerate() {
            session.machine.generator = (index != 0).then(|| (*func, after.clone()));
            let task = session.machine.task(*func, vec![]);
            load(&mut session, task, *func)?;
        }
        session.machine.generator = None;
        for (id, func) in &code.consts {
            if let Some(task) = session.machine.constant_task(*id, *func) {
                load(&mut session, task, *func)?;
            }
        }
        for (id, func) in &code.resource_initializers {
            let task = session.machine.task(*func, vec![]);
            let value = load(&mut session, task, *func)?;
            session.machine.state.world.resources.insert(*id, value);
        }
        // 保存已求值的初值，重复读档不再执行初始化器或 setup。
        for id in &code.transient {
            session.transient_defaults.insert(*id, session.machine.state.world.resources[id].clone());
        }
        session.initial_tags = session.machine.state.world.tags;
        session.machine.events.clear();
        session.commit();
        Ok(session)
    }

    pub fn code(&self) -> &Program {
        &self.machine.code
    }

    pub fn frame(&self) -> u64 {
        self.machine.state.frame
    }

    /// 普通函数可以直接返回。只有注册的系统、待执行动作和任务需要调度。
    pub fn has_scheduled_work(&self) -> bool {
        !self.code().systems.is_empty()
            || !self.machine.state.tasks.is_empty()
            || !self.machine.state.timers.is_empty()
    }

    pub fn set_save_dir(&mut self, dir: Option<PathBuf>) {
        self.save_dir = dir;
    }

    pub fn save_dir(&self) -> Option<&Path> {
        self.save_dir.as_deref()
    }

    pub fn export_save(&self) -> Result<SaveData, String> {
        crate::save::require_drained(self.machine.state.tasks.len())?;
        crate::save::capture_snapshot(&self.machine.code, &self.machine.registries, &self.machine.state)
    }

    /// 原子读档（R-6）：全部解码与校验通过后才替换会话状态并刷新表现层，任何失败都不改变当前会话。
    pub fn import_save(&mut self, save: &SaveData) -> Result<LoadReport, String> {
        let (mut new_state, report) = crate::save::restore_with_defaults(
            &self.machine.code, &self.machine.registries, save, &self.transient_defaults,
        )?;
        if !self.transient_defaults.is_empty() {
            new_state.world.tags = new_state.world.tags.max(self.initial_tags);
        }
        self.machine.state = new_state;
        self.machine.events.clear();
        self.machine.started.clear();
        self.machine.requests.clear();
        self.host_requests.clear();
        self.machine.inputs.clear();
        self.machine.visible_events.clear();
        self.status = Status::Ready;
        self.events.clear();
        self.published.clear();
        self.view_errors.clear();
        self.segment_index = 0;
        self.view();
        Ok(report)
    }

    pub fn save_slot_to_disk(&self, slot: &str) -> Result<PathBuf, String> {
        let dir = self
            .save_dir
            .as_deref()
            .ok_or_else(|| "未配置磁盘存档目录".to_string())?;
        let save = self.export_save()?;
        crate::save::write_slot_to_dir(dir, slot, &save)
    }

    pub fn load_slot_from_disk(&mut self, slot: &str) -> Result<LoadReport, String> {
        let dir = self
            .save_dir
            .as_deref()
            .ok_or_else(|| "未配置磁盘存档目录".to_string())?;
        if !dir.exists() {
            // 即使目录不存在，仍校验槽名并返回明确错误。
            let _ = crate::save::resolve_save_path(dir, slot)?;
            return Err(format!("存档不存在：{}", dir.display()));
        }
        let path = crate::save::resolve_save_path(dir, slot)?;
        self.load_save_file(&path)
    }

    pub fn load_save_file(&mut self, path: &Path) -> Result<LoadReport, String> {
        let save = crate::save::read_save_file(path)?;
        self.import_save(&save)
    }

    fn record(&self, fault: &Fault) -> Record {
        let code = &self.machine.code;
        let func = &code.funcs[fault.func];
        let (file, pos) = func.origin.get(fault.pc).copied().unwrap_or((0, crate::lexer::Pos { line: 0, col: 0 }));
        let (path, module) = code.files.get(file).cloned().unwrap_or_default();
        let message = match &fault.trouble {
            Trouble::DivideByZero => "整数除以零".into(),
            Trouble::Overflow => "整数越界".into(),
            Trouble::Missing => "读写的位置不存在".into(),
            Trouble::OutOfBounds => "数组下标越界".into(),
            Trouble::MissingKey => "映射的键不存在".into(),
            Trouble::Nothing => "对 `none` 用了 `!`".into(),
            Trouble::Fuel => "模组的代码用完了这一帧的燃料".into(),
            Trouble::Overlap => "同一次调用的两个可写实参指向了同一个位置".into(),
            Trouble::Abandoned => "这一帧迟迟不结束，外壳放弃了它".into(),
            Trouble::ConstantCycle => "常量初值循环依赖".into(),
            Trouble::Todo => "走到了还没写的地方".into(),
            Trouble::Internal(message) => format!("内部错误：{message}"),
        };
        let kind = match fault.trouble {
            Trouble::DivideByZero => "DivideZero", Trouble::Overflow => "Overflow",
            Trouble::Missing | Trouble::Nothing => "InvalidLocation", Trouble::Overlap => "Overlap",
            Trouble::OutOfBounds => "OutOfBounds", Trouble::MissingKey => "MissingKey",
            Trouble::Fuel => "FuelExhausted", Trouble::Abandoned => "Abandoned",
            Trouble::ConstantCycle => "ConstantCycle", Trouble::Todo => "Todo", Trouble::Internal(_) => "Internal",
        };
        let site = &func.sites[fault.pc];
        let derivation = &site.path;
        let name = func.name.strip_prefix(&format!("{}.", func.module)).unwrap_or(&func.name);
        let operation = match func.code[fault.pc] {
            crate::code::Instr::Call { .. } | crate::code::Instr::CallFn { .. } | crate::code::Instr::CallMethod { .. } | crate::code::Instr::Extern { .. } | crate::code::Instr::Sub(_) =>
                if matches!(fault.trouble, Trouble::Fuel | Trouble::Abandoned) { 1 } else { 2 },
            _ => 0,
        };
        let decl = derivation.last().map_or_else(|| {
            if let Some(default) = &site.default { return serde_json::json!(default.owner); }
            code.closures.iter().find(|(_, index)| **index == fault.func)
                .map_or_else(|| serde_json::json!({"pkg":func.module,"name":name}), |(id, _)| serde_json::json!(id))
        }, |layer| layer["patch"].clone());
        let mut path_steps = Vec::new();
        let types: Vec<_> = match &site.default {
            Some(default) => default.types.iter().map(|ty| code.project(ty.instance(&fault.types))).collect(),
            None => fault.types.iter().map(|(_, ty)| ty.clone()).collect(),
        };
        if !types.is_empty() { path_steps.push(serde_json::json!({"types":types})); }
        path_steps.extend_from_slice(derivation);
        Record {
            kind, segment: self.segment_index,
            semantic_site: serde_json::json!({"decl":decl,"key":site.key,"path":path_steps,"operation":operation}),
            message,
            is_mod: code.mods.contains(&module),
            module,
            file: path,
            line: pos.line,
            col: pos.col,
            function: func.name.clone(),
            frame: self.machine.state.frame,
        }
    }

    /// 执行一段。它发出的事件收进 `events`，启动的任务和它自己没走完的部分排进 `queue`。
    fn segment(&mut self, task: Task, events: &mut Vec<Value>, queue: &mut Vec<Task>, later: &mut Vec<Task>) -> Result<Value, Fault> {
        let outcome = self.machine.run(task)?;
        events.append(&mut self.machine.events);
        queue.append(&mut self.machine.started);
        Ok(match outcome {
            Outcome::Done(value) => value,
            Outcome::Suspended(task) => {
                later.push(task);
                Value::Unit
            }
        })
    }

    fn entry_error(&self, name: &str, kind: &'static str, message: String) -> Box<Record> {
        Box::new(Record {
            kind, segment: 0, semantic_site: serde_json::Value::Null, message,
            module: String::new(), file: String::new(), line: 0, col: 0,
            function: name.into(), frame: self.frame(), is_mod: false,
        })
    }

    fn entry(&self, name: &str, argc: usize) -> Result<&crate::code::Entry, Box<Record>> {
        let entries = &self.code().entries;
        let lookup = |module: &str, function: &str| entries.get(module)?.get(function);
        let entry = if let Some((module, function)) = name.split_once("::") {
            lookup(module, function)
        } else {
            let mut candidates = name.match_indices('.').filter_map(|(at, _)| lookup(&name[..at], &name[at + 1..]));
            let first = candidates.next();
            if candidates.next().is_some() {
                return Err(self.entry_error(name, "InvalidEntry", format!("入口 `{name}` 不唯一，请使用 模块::函数")));
            }
            first
        }.ok_or_else(|| self.entry_error(name, "UnknownFunction", format!("没有按值调用的入口 `{name}`")))?;
        if entry.params.len() != argc {
            return Err(self.entry_error(name, "InvalidArguments",
                format!("`{name}` 需要 {} 个参数，实际 {argc} 个", entry.params.len())));
        }
        Ok(entry)
    }

    /// 解码完成后才进入普通函数。可能让出的函数须由支持挂起和恢复的宿主启动。
    pub fn call_json(&mut self, name: &str, args: &[Json]) -> Result<Value, Box<Record>> {
        let entry = self.entry(name, args.len())?;
        if !entry.synchronous_function {
            return Err(self.entry_error(name, "InvalidEntry", format!("`{name}` 不是同步函数")));
        }
        let values = entry.params.iter().zip(args).enumerate().map(|(index, (ty, value))| {
            self.decode(ty, value).map_err(|error| {
                self.entry_error(name, "InvalidArguments", format!("第 {} 个参数：{error}", index + 1))
            })
        }).collect::<Result<_, _>>()?;
        self.invoke(entry.func, values)
    }

    /// 直接调用具名例程。兼容运行器还可以启动任务，把未完成的部分排进队列。
    pub fn call(&mut self, name: &str, args: Vec<Value>) -> Result<Value, Box<Record>> {
        let entry = self.entry(name, args.len())?;
        for (value, ty) in args.iter().zip(&entry.params) {
            crate::save::validate_value_type(self.code(), value, ty, name)
                .map_err(|error| self.entry_error(name, "InvalidArguments", error))?;
        }
        self.invoke(entry.func, args)
    }

    fn invoke(&mut self, func: usize, args: Vec<Value>) -> Result<Value, Box<Record>> {
        self.segment_index = 0;
        let checkpoint = self.machine.state.clone();
        self.machine.fuel = self.limits.1;
        self.machine.budget = self.limits.0;
        let (mut events, mut queue, mut later) = (vec![], vec![], vec![]);
        let task = self.machine.task(func, args);
        self.machine.inputs.clear();
        self.machine.visible_events.clear();
        match self.segment(task, &mut events, &mut queue, &mut later) {
            Ok(value) => {
                self.events.append(&mut events);
                self.machine.state.tasks.extend(queue.into_iter().chain(later));
                self.commit();
                Ok(value)
            }
            Err(fault) => {
                let record = self.record(&fault);
                self.rollback(checkpoint);
                Err(Box::new(record))
            }
        }
    }

    /// 推进一帧。出故障时返回假，状态留在帧首。
    pub fn step(&mut self, inputs: Vec<Value>) -> bool {
        if self.fault().is_some() {
            return false;
        }
        let checkpoint = self.machine.state.clone();
        self.machine.inputs = inputs;
        self.machine.fuel = self.limits.1;
        self.machine.budget = self.limits.0;
        match self.simulate() {
            Ok(events) => {
                self.events = events.iter().map(|(_, value)| value.clone()).collect();
                self.published = events;
                self.commit();
                self.machine.visible_events.clone_from(&self.events);
                self.view();
                self.machine.state.frame += 1;
                true
            }
            Err(fault) => {
                let record = self.record(&fault);
                self.rollback(checkpoint);
                self.status = Status::Faulted { inputs: std::mem::take(&mut self.machine.inputs), record };
                false
            }
        }
    }

    fn rollback(&mut self, checkpoint: State) {
        self.machine.state = checkpoint;
        self.machine.events.clear();
        self.machine.started.clear();
        self.machine.requests.clear();
    }

    /// 原样重试出故障的那一帧。
    pub fn retry(&mut self) -> bool {
        let Status::Faulted { inputs, .. } = std::mem::replace(&mut self.status, Status::Ready) else { return false };
        self.step(inputs)
    }

    pub fn fault(&self) -> Option<&Record> {
        match &self.status { Status::Ready => None, Status::Faulted { record, .. } => Some(record) }
    }

    fn simulate(&mut self) -> Result<Vec<(usize, Value)>, Fault> {
        let code = self.machine.code.clone();
        let (mut events, mut later) = (vec![], vec![]);
        let mut queue = std::mem::take(&mut self.machine.state.tasks);
        let mut position = 0;
        let segment = |session: &mut Self, task, events: &mut Vec<(usize, Value)>, queue: &mut Vec<Task>, later: &mut Vec<Task>, position: &mut usize| {
            session.segment_index = *position;
            session.machine.visible_events = session.published.iter().filter(|(publisher, _)| publisher >= position)
                .chain(events.iter()).map(|(_, value)| value.clone()).collect();
            let mut emitted = vec![];
            session.segment(task, &mut emitted, queue, later)?;
            events.extend(emitted.into_iter().map(|value| (*position, value)));
            *position += 1;
            session.segment_index = *position;
            Ok::<_, Fault>(())
        };

        let now = self.machine.state.frame;
        let timers = std::mem::take(&mut self.machine.state.timers);
        let (due, waiting): (Vec<_>, Vec<_>) = timers.into_iter().partition(|(at, ..)| *at <= now);
        self.machine.state.timers = waiting;
        for (_, func, args, metered) in due {
            let task = self.machine.task_for(func, args, metered);
            segment(self, task, &mut events, &mut queue, &mut later, &mut position)?;
        }
        for system in code.systems.iter().filter(|system| !system.view) {
            let task = self.machine.task(system.func, vec![]);
            segment(self, task, &mut events, &mut queue, &mut later, &mut position)?;
        }
        // 这一帧里新启动的任务排在已有的后面，也在这一帧走它的第一段。
        let mut at = 0;
        while at < queue.len() {
            let task = queue[at].clone();
            at += 1;
            segment(self, task, &mut events, &mut queue, &mut later, &mut position)?;
        }
        self.machine.state.tasks = later;
        Ok(events)
    }

    /// 帧提交之后，外壳处理这一帧提出的请求。
    fn commit(&mut self) {
        self.host_requests.clear();
        for request in std::mem::take(&mut self.machine.requests) {
            if let ("std.core.print", [Value::Text(line)]) = (request.name.as_str(), request.args.as_slice()) {
                self.output.push(line.clone());
            }
            if let ("std.shell.write_save", [Value::Tuple(ticket), Value::Text(slot), snapshot]) = (request.name.as_str(), request.args.as_slice())
                && self.machine.code.save_actions.contains_key(&request.name)
            {
                let frame = self.machine.state.frame;
                self.log.push(match ticket.first() {
                    Some(Value::Text(issued)) if issued == slot => {
                        if let Some(dir) = &self.save_dir {
                            match snapshot {
                                Value::Snapshot(data) => match crate::save::write_slot_to_dir(dir, slot, data) {
                                    Ok(_) => format!("第 {frame} 帧：已存档到「{slot}」"),
                                    Err(err) => format!("第 {frame} 帧：拒绝存档。无法写入「{slot}」：{err}"),
                                },
                                _ => format!("第 {frame} 帧：拒绝存档。无法写入「{slot}」：存档载荷不是有效的世界快照"),
                            }
                        } else {
                            format!("第 {frame} 帧：已存档到「{slot}」")
                        }
                    }
                    Some(Value::Text(issued)) => format!("第 {frame} 帧：拒绝存档。票是发给「{issued}」的，请求写的是「{slot}」"),
                    _ => format!("第 {frame} 帧：拒绝存档。没有有效的票"),
                });
            } else if request.name != "std.core.print" {
                self.host_requests.push(request);
            }
        }
    }

    /// 表现域的系统。它们读已经提交的状态；出错只丢掉它们自己画的东西。
    fn view(&mut self) {
        let code = self.machine.code.clone();
        self.overlay.clear();
        self.view_errors.clear();
        for system in code.systems.iter().filter(|system| system.view) {
            self.machine.fuel = self.limits.1;
            let task = self.machine.task(system.func, vec![]);
            match self.machine.run(task) {
                Ok(_) => {
                    for request in std::mem::take(&mut self.machine.requests) {
                        if let ("std.core.print", [Value::Text(line)]) = (request.name.as_str(), request.args.as_slice()) {
                            self.output.push(line.clone());
                        } else {
                            self.overlay.push(request);
                        }
                    }
                }
                Err(fault) => {
                    self.view_errors.push(self.record(&fault));
                    self.machine.requests.clear();
                }
            }
            self.machine.events.clear();
            self.machine.started.clear();
            self.segment_index += 1;
        }
    }

    // ---- 外壳与值之间的转换 ----

    /// 当前状态写成 JSON，给表现层。
    pub fn snapshot(&self) -> String {
        let code = &self.machine.code;
        let keys = self.snapshot_keys.get_or_init(|| {
            let resources = code.resources.iter().map(|(id, name, _)| (*id, name.as_str()));
            let registries = code.registries.iter().map(|(id, name)| (*id, name.as_str()));
            let records = code.records.iter().map(|(id, record)| (*id, record.name.as_str()));
            let mut ids = snapshot_conflicts(resources.clone());
            ids.extend(snapshot_conflicts(registries.clone()));
            ids.extend(snapshot_conflicts(
                records.clone().chain(code.enums.iter().map(|(id, (name, _))| (*id, name.as_str()))),
            ));
            // 实体中 id 已用于出生编号。
            ids.extend(code.records.iter().filter(|(_, record)| record.component && record.name == "id").map(|(id, _)| *id));
            resources.chain(registries).chain(records).map(|(id, short)| {
                let name = if ids.contains(&id) { &code.qualified_names[&id] } else { short };
                (id, quote(name))
            }).collect()
        });
        let state: &State = &self.machine.state;
        let mut out = String::new();
        let _ = write!(out, "{{\"frame\":{}", state.frame);
        out.push_str(",\"fault\":");
        match self.fault() {
            Some(record) => out.push_str(&record.json()),
            None => out.push_str("null"),
        }
        out.push_str(",\"resources\":{");
        for (index, (id, ..)) in code.resources.iter().enumerate() {
            let _ = write!(out, "{}{}:", if index > 0 { "," } else { "" }, keys[id]);
            self.write(&mut out, &state.world.resources[id]);
        }
        out.push_str("},\"entities\":[");
        for (index, (id, components)) in state.world.entities.iter().enumerate() {
            let _ = write!(out, "{}{{\"id\":{id}", if index > 0 { "," } else { "" });
            for (component, (_, value)) in components {
                let _ = write!(out, ",{}:", keys[component]);
                self.write(&mut out, value);
            }
            out.push('}');
        }
        out.push_str("],\"registries\":{");
        for (index, (id, _)) in code.registries.iter().enumerate() {
            let _ = write!(out, "{}{}:{{", if index > 0 { "," } else { "" }, keys[id]);
            for (at, (entry, value)) in self.machine.registries.get(id).into_iter().flatten().enumerate() {
                let _ = write!(out, "{}{}:", if at > 0 { "," } else { "" }, quote(entry));
                self.write(&mut out, value);
            }
            out.push('}');
        }
        out.push_str("},\"events\":[");
        for (index, event) in self.events.iter().enumerate() {
            if index > 0 {
                out.push(',');
            }
            if let Value::Record(id, _) = event {
                let _ = write!(out, "{{\"type\":{},\"data\":", keys[id]);
                self.write(&mut out, event);
                out.push('}');
            }
        }
        out.push_str("],\"overlay\":[");
        for (index, request) in self.overlay.iter().enumerate() {
            let _ = write!(out, "{}{{\"call\":{},\"args\":[", if index > 0 { "," } else { "" }, quote(&request.name));
            for (at, arg) in request.args.iter().enumerate() {
                if at > 0 {
                    out.push(',');
                }
                self.write(&mut out, arg);
            }
            out.push_str("]}");
        }
        out.push_str("],\"viewErrors\":[");
        for (index, record) in self.view_errors.iter().enumerate() {
            if index > 0 {
                out.push(',');
            }
            out.push_str(&record.json());
        }
        out.push_str("],\"output\":[");
        for (index, line) in self.output.iter().enumerate() {
            let _ = write!(out, "{}{}", if index > 0 { "," } else { "" }, quote(line));
        }
        out.push_str("],\"log\":[");
        for (index, line) in self.log.iter().enumerate() {
            let _ = write!(out, "{}{}", if index > 0 { "," } else { "" }, quote(line));
        }
        let _ = write!(out, "],\"tasks\":{},\"mods\":[", state.tasks.len());
        for (index, name) in code.mods.iter().enumerate() {
            let _ = write!(out, "{}{}", if index > 0 { "," } else { "" }, quote(name));
        }
        out.push_str("]}");
        out
    }

    pub fn value_json(&self, value: &Value) -> String {
        let mut out = String::new();
        self.write(&mut out, value);
        out
    }

    fn write(&self, out: &mut String, value: &Value) {
        let code = &self.machine.code;
        let list = |out: &mut String, items: &mut dyn Iterator<Item = &Value>| {
            out.push('[');
            for (index, item) in items.enumerate() {
                if index > 0 {
                    out.push(',');
                }
                self.write(out, item);
            }
            out.push(']');
        };
        match value {
            Value::Unit | Value::Optional(_, None) | Value::Place(_) | Value::Iter(_) => out.push_str("null"),
            Value::Wide(_) | Value::Exact(_) => unreachable!(),
            Value::Bool(value) => {
                let _ = write!(out, "{value}");
            }
            Value::Int(value) => {
                let _ = write!(out, "{value}");
            }
            Value::Fix(value) => {
                let _ = write!(out, "{}", fix_to_f64(*value));
            }
            Value::Float(Float(value)) => {
                let _ = write!(out, "{}", if value.is_finite() { *value } else { 0.0 });
            }
            Value::Text(text) => out.push_str(&quote(text)),
            Value::Entity(id) => {
                let _ = write!(out, "{id}");
            }
            Value::Id(registry, index) => {
                let name = self.machine.registries.get(registry).and_then(|entries| entries.get(*index as usize));
                out.push_str(&quote(name.map_or("", |(name, _)| name)));
            }
            Value::Record(id, fields) => {
                out.push('{');
                for (index, (name, field)) in code.records[id].fields.iter().zip(fields).enumerate() {
                    let _ = write!(out, "{}\"{name}\":", if index > 0 { "," } else { "" });
                    self.write(out, field);
                }
                out.push('}');
            }
            // 变体写成 {"变体名": [数据…]}。
            Value::Variant(id, index, payload) => {
                let _ = write!(out, "{{\"{}\":", code.enums[id].1[*index as usize]);
                list(out, &mut payload.iter());
                out.push('}');
            }
            Value::Tuple(items) => list(out, &mut items.iter()),
            Value::Array(_, items) => list(out, &mut items.iter().map(|(_, item)| item)),
            Value::Optional(_, Some(inner)) => self.write(out, inner),
            Value::Set(items) => list(out, &mut items.iter()),
            Value::Map(_, map) => {
                out.push('[');
                for (index, (key, (_, value))) in map.iter().enumerate() {
                    out.push_str(if index > 0 { ",[" } else { "[" });
                    self.write(out, key);
                    out.push(',');
                    self.write(out, value);
                    out.push(']');
                }
                out.push(']');
            }
            Value::Range(low, high) => {
                let _ = write!(out, "[{low},{high}]");
            }
            Value::Function { target, types, captures } => {
                let types = types.0.iter().map(|(_, ty)| ty.clone()).collect::<Vec<_>>();
                let _ = write!(out, "{{\"target\":{},\"captures\":{{", target.function_target(&types));
                for (index, value) in captures.iter().enumerate() {
                    if index != 0 { out.push(','); }
                    let _ = write!(out, "\"capture{index}\":");
                    self.write(out, value);
                }
                out.push_str("}}");
            }
            Value::Snapshot(data) => match serde_json::to_string(data) {
                Ok(json) => out.push_str(&json),
                Err(_) => out.push_str("null"),
            },
        }
    }

    /// 把外壳给的输入（JSON）按类型变成值。`ty` 是 `模块.类型名` 或唯一的短名。
    pub fn input(&self, ty: &str, json: &str) -> Result<Value, String> {
        self.input_json(ty, &Json::parse(json)?)
    }

    /// 同上，输入已经读成了 JSON。
    pub fn input_json(&self, ty: &str, json: &Json) -> Result<Value, String> {
        let code = &self.machine.code;
        let candidates = code.records.keys().map(|id| (id, Ty::Record(*id)))
            .chain(code.enums.keys().map(|id| (id, Ty::Enum(*id))))
            .filter_map(|(id, ty)| {
                let (module, name) = code.qualified_names.get(id)?.rsplit_once('.')?;
                Some((module, name, ty))
            });
        let selected = resolve_input(ty, candidates)?.ok_or_else(|| format!("没有类型 `{ty}`"))?;
        self.decode(&selected, json)
    }

    fn decode(&self, ty: &Ty, json: &Json) -> Result<Value, String> {
        let code = &self.machine.code;
        let wrong = || format!("输入对不上类型 `{ty}`：{json:?}");
        Ok(match (ty, json) {
            (Ty::Int { .. } | Ty::Wrap(_) | Ty::Sat(_), Json::Number(text)) => {
                let Some(Num::Int { bits, signed, .. }) = num(ty) else { unreachable!() };
                Value::Int(integer(text, bits, signed).ok_or_else(|| format!("`{text}` 不是 `{ty}` 范围内的整数"))?)
            }
            (Ty::Fix, Json::Number(text)) => Value::Fix(fixed(text).ok_or_else(|| format!("`{text}` 超出 `fix` 的范围"))?),
            (Ty::F32, Json::Number(text)) => Value::Float(Float(text.parse::<f32>().map_err(|_| wrong())? as f64)),
            (Ty::F64, Json::Number(text)) => Value::Float(Float(text.parse().map_err(|_| wrong())?)),
            (Ty::Bool, Json::Bool(value)) => Value::Bool(*value),
            (Ty::Text, Json::Text(text)) => Value::Text(text.clone()),
            (Ty::Unit, Json::Null) => Value::Unit,
            (Ty::Entity, Json::Number(text)) => Value::Entity(integer(text, 64, false).ok_or_else(wrong)? as u64),
            (Ty::Id(registry), Json::Text(name)) => {
                let entries = self.machine.registries.get(registry);
                let index = entries.and_then(|entries| entries.iter().position(|(entry, _)| entry == name));
                Value::Id(*registry, index.ok_or(format!("注册表里没有 `{name}`"))? as u32)
            }
            (Ty::Optional(_), Json::Null) => Value::Optional(Tag::default(), None),
            (Ty::Optional(inner), _) => Value::Optional(Tag::default(), Some(Box::new(self.decode(inner, json)?))),
            (Ty::Array(inner) | Ty::FixedArray(inner, _), Json::List(items)) => {
                if let Ty::FixedArray(_, length) = ty && let Ty::Length(length) = &**length && items.len() as u64 != *length {
                    return Err(format!("定长数组应有 {length} 项，实际有 {} 项", items.len()));
                }
                Value::Array(Tag::default(), items.iter().map(|item| Ok((Tag::default(), self.decode(inner, item)?))).collect::<Result<_, String>>()?)
            }
            (Ty::Tuple(types), Json::List(items)) if types.len() == items.len() => {
                Value::Tuple(types.iter().zip(items).map(|(ty, item)| self.decode(ty, item)).collect::<Result<_, _>>()?)
            }
            (Ty::Map(key, item) | Ty::OrderedMap(key, item), Json::List(rows)) => {
                let mut values = BTreeMap::new();
                for row in rows {
                    let Json::List(fields) = row else { return Err(wrong()) };
                    let [k, v] = fields.as_slice() else { return Err(wrong()) };
                    let v = (Tag::default(), self.decode(item, v)?);
                    if values.insert(self.decode(key, k)?, v).is_some() {
                        return Err("映射输入中有重复键".into());
                    }
                }
                Value::Map(Tag::default(), values)
            }
            (Ty::Set(item), Json::List(items)) => {
                let mut set = std::collections::BTreeSet::new();
                for value in items {
                    if !set.insert(self.decode(item, value)?) {
                        return Err("集合输入中有重复项".into());
                    }
                }
                Value::Set(set)
            }
            // 外壳自己定义的不透明类型（没有字段的外部结构）：原样收下文本。
            (Ty::Record(id), Json::Text(text)) if code.records[id].opaque => Value::Text(text.clone()),
            (Ty::Record(id), Json::Object(fields)) => {
                let info = &code.records[id];
                if fields.len() > info.fields.len() || info.opaque {
                    return Err(wrong());
                }
                let mut values = vec![];
                for (name, ty) in info.fields.iter().zip(&code.field_types[id]) {
                    let field = fields.get(name).ok_or(format!("缺少字段 `{name}`"))?;
                    values.push(self.decode(ty, field)?);
                }
                Value::Record(*id, values)
            }
            (Ty::Enum(id), Json::Text(name)) => {
                let index = code.enums[id].1.iter().position(|variant| variant == name).ok_or_else(wrong)?;
                if !code.payload_types[id][index].is_empty() {
                    return Err(wrong());
                }
                Value::Variant(*id, index as u32, vec![])
            }
            (Ty::Enum(id), Json::Object(fields)) if fields.len() == 1 => {
                let (name, payload) = fields.iter().next().unwrap();
                let index = code.enums[id].1.iter().position(|variant| variant == name).ok_or_else(wrong)?;
                let types = &code.payload_types[id][index];
                let Json::List(items) = payload else { return Err(wrong()) };
                if items.len() != types.len() {
                    return Err(wrong());
                }
                let payload = types.iter().zip(items).map(|(ty, item)| self.decode(ty, item)).collect::<Result<_, _>>()?;
                Value::Variant(*id, index as u32, payload)
            }
            _ => return Err(wrong()),
        })
    }

    /// 全名或唯一短名，重名时不能按声明次序选中其一。
    pub fn resource(&self, name: &str) -> Option<&Value> {
        let id = crate::save::find_resource(self.code(), &name.replacen("::", ".", 1)).ok()??;
        self.machine.state.world.resources.get(&id)
    }

    pub fn entity_count(&self, component: &str) -> usize {
        let id = crate::save::find_record(self.code(), &component.replacen("::", ".", 1)).ok().flatten();
        self.machine.state.world.entities.values().filter(|e| id.is_some_and(|id| e.contains_key(&id))).count()
    }
}

pub fn quote(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// 够读输入用的 JSON。
#[derive(Debug)]
pub enum Json {
    Null,
    Bool(bool),
    Number(String),
    Text(String),
    List(Vec<Json>),
    Object(BTreeMap<String, Json>),
}

impl Json {
    pub fn parse(text: &str) -> Result<Json, String> {
        let chars: Vec<char> = text.chars().collect();
        let mut at = 0;
        let value = Json::value(&chars, &mut at)?;
        Json::space(&chars, &mut at);
        if at == chars.len() { Ok(value) } else { Err("JSON 后面有多余的内容".into()) }
    }

    fn space(chars: &[char], at: &mut usize) {
        while chars.get(*at).is_some_and(|c| c.is_whitespace()) {
            *at += 1;
        }
    }

    fn separated(chars: &[char], at: &mut usize, end: char, mut item: impl FnMut(&mut usize) -> Result<(), String>) -> Result<(), String> {
        Self::space(chars, at);
        if chars.get(*at) != Some(&end) {
            loop {
                item(at)?;
                Self::space(chars, at);
                match chars.get(*at) {
                    Some(c) if *c == end => break,
                    Some(',') => *at += 1,
                    _ => return Err(format!("JSON 里应当是逗号或 `{end}`")),
                }
            }
        }
        *at += 1;
        Ok(())
    }

    fn value(chars: &[char], at: &mut usize) -> Result<Json, String> {
        Json::space(chars, at);
        let word = |at: &mut usize, word: &str, value: Json| {
            let end = *at + word.len();
            if chars.get(*at..end).is_some_and(|slice| slice.iter().collect::<String>() == word) {
                *at = end;
                Ok(value)
            } else {
                Err("JSON 里有不认识的词".to_string())
            }
        };
        match chars.get(*at) {
            Some('n') => word(at, "null", Json::Null),
            Some('t') => word(at, "true", Json::Bool(true)),
            Some('f') => word(at, "false", Json::Bool(false)),
            Some('"') => {
                let start = *at;
                *at += 1;
                loop {
                    match chars.get(*at) {
                        Some('"') => break,
                        Some('\\') => *at += 1,
                        Some(_) => {}
                        None => return Err("JSON 的文本没有结束".into()),
                    }
                    *at += 1;
                }
                *at += 1;
                let literal = chars[start..*at].iter().collect::<String>();
                serde_json::from_str(&literal).map(Json::Text)
                    .map_err(|e| format!("JSON 文本格式错误：{e}"))
            }
            Some('[') => {
                *at += 1;
                let mut items = vec![];
                Self::separated(chars, at, ']', |at| {
                    items.push(Json::value(chars, at)?);
                    Ok(())
                })?;
                Ok(Json::List(items))
            }
            Some('{') => {
                *at += 1;
                let mut fields = BTreeMap::new();
                Self::separated(chars, at, '}', |at| {
                    let Json::Text(key) = Json::value(chars, at)? else { return Err("JSON 的键应当是文本".into()) };
                    Json::space(chars, at);
                    if chars.get(*at) != Some(&':') {
                        return Err("JSON 的键后面应当是冒号".into());
                    }
                    *at += 1;
                    if fields.insert(key, Json::value(chars, at)?).is_some() {
                        return Err("JSON 里有重复的键".into());
                    }
                    Ok(())
                })?;
                Ok(Json::Object(fields))
            }
            Some('-' | '0'..='9') => {
                let start = *at;
                let digits = |at: &mut usize| {
                    let start = *at;
                    while chars.get(*at).is_some_and(char::is_ascii_digit) {
                        *at += 1;
                    }
                    *at != start
                };
                let bad = || "JSON 里有读不懂的数".to_string();
                if chars.get(*at) == Some(&'-') {
                    *at += 1;
                }
                if chars.get(*at) == Some(&'0') {
                    *at += 1;
                    if chars.get(*at).is_some_and(char::is_ascii_digit) {
                        return Err(bad());
                    }
                } else if !digits(at) {
                    return Err(bad());
                }
                if chars.get(*at) == Some(&'.') {
                    *at += 1;
                    if !digits(at) { return Err(bad()); }
                }
                if matches!(chars.get(*at), Some('e' | 'E')) {
                    *at += 1;
                    if matches!(chars.get(*at), Some('+' | '-')) { *at += 1; }
                    if !digits(at) { return Err(bad()); }
                }
                Ok(Json::Number(chars[start..*at].iter().collect()))
            }
            Some(_) => Err("JSON 里有读不懂的值".into()),
            None => Err("JSON 提前结束了".into()),
        }
    }
}
