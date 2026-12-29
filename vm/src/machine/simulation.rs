use super::*;
use crate::save::{LoadReport, SaveData, SaveMeta};
use faux_exec::reference::{Event, FrameMeter};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};

pub struct Simulation<'a> {
    driver: Driver<'a>,
    frame: u64,
    sleeping: Vec<Saved>,
    next_sleeping: Vec<Saved>,
    timers: Vec<(u64, Launch)>,
    scheduled: Vec<(u64, Launch)>,
    roots: VecDeque<Launch>,
    root_events: Option<Vec<Event>>,
    // 只在表现时交给执行器，独立调用不能观察上一帧输入。
    view_inputs: Vec<(String, Rc<[Value]>)>,
    save_dir: Option<PathBuf>,
    pub output: Vec<String>,
    pub log: Vec<String>,
    pub overlay: Vec<Overlay>,
    pub host_requests: Vec<HostRequest>,
}

impl Code {
    pub fn simulation(&self) -> Simulation<'_> {
        let mut driver = self.driver();
        driver.publish_events = true;
        Simulation {
            driver,
            frame: 0,
            sleeping: vec![],
            next_sleeping: vec![],
            timers: vec![],
            scheduled: vec![],
            roots: VecDeque::new(),
            root_events: None,
            view_inputs: vec![],
            save_dir: None,
            output: vec![],
            log: vec![],
            overlay: vec![],
            host_requests: vec![],
        }
    }
}

impl<'a> Simulation<'a> {
    /// 在帧边界把会话换到同一会话的另一份字节码上，例如装载时优化完成后换上优化版，或换回
    /// 执行形降级。世界、帧号、定时器和挂起任务（规范续体）原样带过去，挂起任务在下一帧由
    /// 新字节码按规范帧恢复。
    pub fn switch_code<'b>(self, code: &'b Code) -> Result<Simulation<'b>, String> {
        let old = self.driver.code;
        let same = old.cfg == code.cfg
            && old.funcs.len() == code.funcs.len()
            && old.funcs.iter().zip(&code.funcs).all(|(left, right)| {
                left.name == right.name
                    && left.params == right.params
                    && left.types[..left.params] == right.types[..right.params]
                    && left.result == right.result
            });
        if !same {
            return Err("字节码不属于同一会话".into());
        }
        if !self.driver.ready.is_empty()
            || !self.driver.started.is_empty()
            || !self.driver.suspended.is_empty()
            || !self.roots.is_empty()
            || !self.next_sleeping.is_empty()
        {
            return Err("只能在帧边界换字节码".into());
        }
        let Simulation {
            driver, frame, sleeping, timers, scheduled, root_events, view_inputs, save_dir, output, log, overlay, host_requests, ..
        } = self;
        let mut next = code.driver_with(driver.world);
        next.frame = driver.frame;
        next.segment = driver.segment;
        next.serial = driver.serial;
        next.budget = driver.budget;
        next.fuel = driver.fuel;
        next.publish_events = driver.publish_events;
        next.launch_windows = driver.launch_windows;
        next.save_meta = driver.save_meta;
        next.active_timers = driver.active_timers;
        next.dropped_tasks = driver.dropped_tasks;
        next.extern_handler = driver.extern_handler;
        Ok(Simulation {
            driver: next,
            frame,
            sleeping,
            next_sleeping: vec![],
            timers,
            scheduled,
            roots: VecDeque::new(),
            root_events,
            view_inputs,
            save_dir,
            output,
            log,
            overlay,
            host_requests,
        })
    }

    pub fn set_extern_handler(&mut self, handler: Option<ExternHandler>) {
        self.driver.extern_handler = handler.map(by_name);
    }

    pub fn set_save_dir(&mut self, dir: Option<PathBuf>) {
        self.save_dir = dir;
    }

    pub fn save_dir(&self) -> Option<&Path> {
        self.save_dir.as_deref()
    }

    pub fn set_save_meta(&mut self, meta: SaveMeta) {
        self.driver.save_meta = meta;
    }

    pub fn export_save(&self) -> Result<SaveData, String> {
        crate::save::require_drained(self.task_count())?;
        let mut timers = Vec::with_capacity(self.timers.len());
        for (due_frame, launch) in &self.timers {
            timers.push(self.driver.encode_launch_timer(*due_frame, launch)?);
        }
        crate::save::capture_world(
            self.driver.code,
            &self.driver.world,
            self.frame,
            &timers,
            &self.driver.save_meta,
        )
    }

    /// 原子读档（R-6）：全部解码与校验通过后才替换世界状态，任何失败都不改变当前会话。
    pub fn import_save(&mut self, save: &SaveData) -> Result<LoadReport, String> {
        let decoded = crate::save::decode_world_for_restore(
            self.driver.code,
            self.driver.world.runtime_ids(),
            save,
            &self.driver.save_meta,
        )?;
        let mut restored_timers = Vec::with_capacity(decoded.timers.len());
        for timer in &decoded.timers {
            let func = &self.driver.code.funcs[timer.target];
            // 到期提交会归还参数窗口。读档也从同一池借用，避免每次重放都多留一份。
            let mut args = if timer.args.is_empty() {
                vec![]
            } else {
                self.driver.launch_windows.pop().unwrap_or_default()
            };
            args.reserve_exact(timer.args.len());
            for (idx, (rt_val, layout_name)) in
                timer.args.iter().zip(&timer.arg_layouts).enumerate()
            {
                let json_val =
                    self.driver
                        .world
                        .unpack_value(rt_val, &self.driver.code.cfg, layout_name);
                args.push(Slot::data(json_val, &func.types[idx]));
            }
            let owner = timer.metered.then_some(timer.target);
            restored_timers.push((
                timer.due_frame,
                Launch {
                    target: timer.target,
                    owner,
                    args,
                },
            ));
        }

        self.driver.world.restore_from_decoded(
            decoded.frame,
            decoded.born,
            decoded.installs,
            decoded.tags,
            decoded.resources,
            decoded.entities,
        )?;
        self.driver
            .hot
            .refresh_after_restore(self.driver.code, &self.driver.world);

        self.frame = decoded.frame;
        self.driver.frame = decoded.frame;
        self.driver.segment = 0;
        self.driver.serial = faux_exec::reference::activation_seed(decoded.born);
        self.sleeping.clear();
        self.next_sleeping.clear();
        self.timers = restored_timers;
        self.scheduled.clear();
        self.roots.clear();
        self.root_events = None;
        self.view_inputs.clear();
        self.driver.ready.clear();
        self.driver.started.clear();
        self.driver.suspended.clear();
        self.driver.inputs.clear();
        self.driver.visible_events = None;
        self.driver.event_pending = false;
        self.driver.recycle_launches();
        self.driver.effects.clear();
        self.driver.snapshots.clear();
        self.driver.active_timers.clear();
        self.driver.dropped_tasks = 0;
        self.overlay.clear();
        self.host_requests.clear();
        Ok(decoded.report)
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

    pub fn take_host_requests(&mut self) -> Vec<HostRequest> {
        std::mem::take(&mut self.host_requests)
    }

    pub fn runtime_ids(&self) -> &faux_runtime::RuntimeIds {
        self.driver.world.runtime_ids()
    }
    /// 返回整函数生成式核心的累计进入次数（不含镜像内的调用）。
    pub fn whole_entries(&self) -> u64 { self.driver.whole_entries }
    /// 开启或重置宿主出口计量。默认关闭；开启后不宜用于端到端计时。
    #[cfg(feature = "portable")]
    pub fn profile_whole_exits(&mut self) { self.driver.whole.exit_stats = Some(Default::default()); }

    /// 返回计量之初以来各出口的次数与宿主服务纳秒数（不含生成代码）。
    #[cfg(feature = "portable")]
    pub fn whole_exit_stats(&self) -> impl Iterator<Item = (&'static str, u64, u128)> + '_ {
        self.driver.whole.exit_stats.iter().flatten().map(|(&kind, &(count, ns))| (kind, count, ns))
    }
    /// 返回生成式核心的累计进入次数和所执行的操作数。
    pub fn portable_stats(&self) -> (u64, u64) {
        (self.driver.portable_entries, self.driver.portable_steps)
    }
    /// 返回探测数、实际复用数和已分配的桶数组字节数。
    pub fn leaf_cache_stats(&self) -> (u64, u64, usize) {
        let hot = &self.driver.hot;
        (hot.probes, hot.hits, hot.memo.iter().flatten().map(|table| std::mem::size_of_val(table.as_slice())).sum())
    }
    fn entry(&self, entry: &str) -> Result<Launch, String> {
        let target = self
            .driver
            .code
            .funcs
            .iter()
            .position(|func| func.name == entry && func.params == 0)
            .ok_or("根入口不存在或需要参数")?;
        Ok(Launch {
            target,
            owner: None,
            args: vec![],
        })
    }

    fn begin(&mut self, meter: &FrameMeter) {
        self.driver.frame = self.frame + 1;
        self.driver.segment = 0;
        self.driver.budget = meter.budget;
        self.driver.fuel = meter.fuel;
        self.driver.world.begin();
    }

    fn rollback(&mut self, serial: u64) {
        self.driver.world.rollback();
        self.driver.serial = serial;
        self.driver.event_pending = false;
        self.driver.recycle_launches();
        self.driver.started.clear();
        self.driver.effects.clear();
        self.driver.snapshots.clear();
        self.driver.active_timers.clear();
        self.driver.dropped_tasks = 0;
    }

    fn commit_effects(&mut self, view: bool) {
        let effects = std::mem::take(&mut self.driver.effects);
        self.driver.snapshots.clear();
        self.driver.active_timers.clear();
        self.driver.dropped_tasks = 0;
        for effect in effects {
            match effect {
                Effect::Print(text) => self.output.push(text),
                Effect::Save(issued, slot, snap) => {
                    let frame = self.frame;
                    let message = if issued == slot {
                        if let Some(dir) = &self.save_dir {
                            let data = match snap {
                                Some(data) => Ok(*data),
                                None => self.export_save(),
                            };
                            match data
                                .and_then(|save| crate::save::write_slot_to_dir(dir, &slot, &save))
                            {
                                Ok(_) => format!("第 {frame} 帧：已存档到「{slot}」"),
                                Err(err) => {
                                    format!("第 {frame} 帧：拒绝存档。无法写入「{slot}」：{err}")
                                }
                            }
                        } else {
                            format!("第 {frame} 帧：已存档到「{slot}」")
                        }
                    } else {
                        format!(
                            "第 {frame} 帧：拒绝存档。票是发给「{issued}」的，请求写的是「{slot}」"
                        )
                    };
                    self.log.push(message);
                }
                Effect::Overlay(value) if view => self.overlay.push(value),
                Effect::Overlay(_) => (),
                Effect::HostRequest(request) => self.host_requests.push(request),
            }
        }
    }

    fn segment<const FAST: bool>(&mut self, mut stack: Stack) -> Result<Option<Saved>, Failure> {
        let status = self.driver.execute::<false, FAST>(&mut stack)?;
        if matches!(status, SegmentExit::Suspended) {
            self.driver.code.park(&stack, &mut self.driver.world);
            Ok(Some(self.driver.code.suspend(stack, &self.driver.world)))
        } else {
            if FAST && stack.frames.capacity() != 0 { self.driver.task_stacks.push(stack.frames); }
            Ok(None)
        }
    }

    pub fn root<const FAST: bool>(
        &mut self,
        entry: &str,
        meter: FrameMeter,
    ) -> Result<Result<(), Failure>, String> {
        let launch = self.entry(entry)?;
        let mut events = self.events();
        let serial = self.driver.serial;
        self.begin(&meter);
        self.driver.visible_events = Some(vec![]);
        let stack = self.driver.launch(launch);
        let result = self.segment::<FAST>(stack);
        self.driver.visible_events = None;
        match result {
            Ok(sleeping) => {
                self.driver.event_pending = false;
                events.extend(self.driver.world.commit_root(
                    sleeping.is_some() || !self.sleeping.is_empty(), &self.driver.code.cfg
                ));
                self.root_events = Some(events);
                let mut launches = std::mem::take(&mut self.driver.launches);
                for (due, launch) in launches.drain(..) {
                    if let Some(due) = due {
                        self.timers.push((due, launch));
                    } else {
                        let stack = self.driver.launch(launch);
                        self.sleeping.push(self.driver.code.suspend(stack, &self.driver.world));
                    }
                }
                self.driver.launches = launches;
                self.sleeping.extend(sleeping);
                self.commit_effects(false);
                Ok(Ok(()))
            }
            Err(failure) => {
                self.rollback(serial);
                Ok(Err(failure))
            }
        }
    }

    pub fn present<const FAST: bool>(
        &mut self,
        systems: &[String],
        segments: u64,
        meter: FrameMeter,
    ) -> Result<Vec<Failure>, String> {
        let entries = systems.iter().map(|entry| self.entry(entry)).collect::<Result<Vec<_>, _>>()?;
        if self.frame == 0 {
            return Err("表现阶段需要已提交的帧".into());
        }
        let mut failures = vec![];
        if entries.is_empty() {
            return Ok(failures);
        }
        let mut visible = self.events();
        std::mem::swap(&mut self.driver.inputs, &mut self.view_inputs);
        self.frame -= 1;
        let initial_serial = self.driver.serial;
        for (index, launch) in entries.into_iter().enumerate() {
            let serial = self.driver.serial;
            self.begin(&meter);
            self.driver.segment = segments + index as u64;
            self.driver.visible_events = Some(visible);
            let stack = self.driver.launch(launch);
            let result = self.segment::<FAST>(stack);
            visible = self.driver.visible_events.take().unwrap();
            match result {
                Ok(_) => {
                    if self.driver.event_pending {
                        visible.extend(self.driver.world.pending_events(&self.driver.code.cfg));
                    }
                    self.commit_effects(true);
                    self.rollback(self.driver.serial);
                }
                Err(failure) => {
                    failures.push(failure);
                    self.rollback(serial);
                }
            }
        }
        self.driver.serial = initial_serial;
        std::mem::swap(&mut self.driver.inputs, &mut self.view_inputs);
        self.frame += 1;
        Ok(failures)
    }

    pub fn step<const FAST: bool>(
        &mut self,
        systems: &[String],
        inputs: Vec<Event>,
        meter: FrameMeter,
    ) -> Result<Result<u64, Failure>, String> {
        let mut roots = std::mem::take(&mut self.roots);
        for entry in systems {
            match self.entry(entry) {
                Ok(launch) => roots.push_back(launch),
                Err(error) => {
                    roots.clear();
                    self.roots = roots;
                    return Err(error);
                }
            }
        }
        if !self.driver.fits.events(&inputs) {
            roots.clear();
            self.roots = roots;
            return Err("外壳输入不合布局".into());
        }
        let serial = self.driver.serial;
        self.begin(&meter);
        self.driver.world.expire_events();
        self.driver.inputs = group_inputs(inputs);
        let mut queue = std::mem::take(&mut self.driver.ready);
        let driver = &mut self.driver;
        let restored = self
            .sleeping
            .iter()
            .cloned()
            .map(|saved| driver.code.resume_into(saved, &mut driver.world, driver.task_stacks.pop().unwrap_or_default()).unwrap())
            .collect::<Vec<_>>();
        if let Some(activation) = restored.iter().map(Stack::max_activation).max() {
            self.driver.serial = self.driver.serial.max(activation);
        }
        queue.extend(restored);
        let mut timers = std::mem::take(&mut self.timers);
        let frame = self.frame;
        self.driver.active_timers.clear();
        for (due, launch) in timers.iter().filter(|(due, _)| *due > frame) {
            let encoded = self.driver.encode_launch_timer(*due, launch);
            self.driver.active_timers.push(encoded);
        }
        self.driver.dropped_tasks = self.sleeping.len();
        let mut due = timers.iter().filter(|(due, _)| *due <= frame);
        while let Some(stack) = due.next().map(|(_, launch)| self.driver.launch_borrowed(launch.target, launch))
            .or_else(|| roots
            .pop_front()
            .map(|launch| self.driver.launch(launch)))
            .or_else(|| queue.pop_front())
        {
            match self.segment::<FAST>(stack) {
                Ok(task) => self.next_sleeping.extend(task),
                Err(failure) => {
                    queue.clear();
                    self.driver.ready = queue;
                    self.next_sleeping.clear();
                    for (_, launch) in self.scheduled.drain(..) {
                        Driver::recycle_launch_window(&mut self.driver.launch_windows, launch.args);
                    }
                    roots.clear();
                    self.roots = roots;
                    self.timers = timers;
                    self.driver.inputs.clear();
                    self.rollback(serial);
                    return Ok(Err(failure));
                }
            }
            if std::mem::take(&mut self.driver.event_pending) {
                self.driver.world.publish(self.driver.segment);
            }
            queue.extend(self.driver.started.drain(..));
            let mut launches = std::mem::take(&mut self.driver.launches);
            for (due, launch) in launches.drain(..) {
                if let Some(due) = due {
                    let encoded = self.driver.encode_launch_timer(due, &launch);
                    self.driver.active_timers.push(encoded);
                    self.scheduled.push((due, launch));
                } else {
                    queue.push_back(self.driver.launch(launch));
                }
            }
            self.driver.launches = launches;
            self.driver.dropped_tasks = self.next_sleeping.len() + queue.len();
            self.driver.segment += 1;
        }
        self.view_inputs = std::mem::take(&mut self.driver.inputs);
        self.driver.world.commit(!self.next_sleeping.is_empty());
        self.root_events = None;
        timers.retain_mut(|(due, launch)| {
            if *due > self.frame { return true; }
            Driver::recycle_launch_window(&mut self.driver.launch_windows, std::mem::take(&mut launch.args));
            false
        });
        timers.append(&mut self.scheduled);
        self.timers = timers;
        self.roots = roots;
        self.driver.ready = queue;
        std::mem::swap(&mut self.sleeping, &mut self.next_sleeping);
        self.next_sleeping.clear();
        self.overlay.clear();
        self.host_requests.clear();
        self.commit_effects(false);
        self.frame += 1;
        Ok(Ok(self.driver.segment))
    }

    pub fn frame(&self) -> u64 {
        self.frame
    }

    pub fn entities(&self) -> std::collections::BTreeMap<u64, faux_exec::abi::Names<Value>> {
        self.driver.world.entity_snapshot(&self.driver.code.cfg)
    }

    pub fn resources(&self) -> faux_exec::abi::Names<Value> {
        self.driver.world.resource_snapshot(&self.driver.code.cfg)
    }

    pub fn events(&self) -> Vec<Event> {
        self.root_events.clone().unwrap_or_else(|| self.driver.world.frame_events(&self.driver.code.cfg))
    }

    pub fn task_count(&self) -> usize {
        self.sleeping.len()
    }

    /// 取出全部挂起任务的规范续体；任务队列随之清空。
    pub fn save_suspended(&mut self) -> Result<Vec<Vec<u8>>, String> {
        let saved = self
            .sleeping
            .iter()
            .map(Saved::encode)
            .collect::<Result<_, _>>()?;
        self.sleeping.clear();
        Ok(saved)
    }

    /// 恢复规范续体；全部解码与区域摘要核对成功后才替换任务队列。
    pub fn restore_suspended(&mut self, saved: Vec<Vec<u8>>) -> Result<(), String> {
        if !self.sleeping.is_empty() || !self.next_sleeping.is_empty() {
            return Err("恢复续体前任务队列必须为空".into());
        }
        let decoded = saved
            .into_iter()
            .map(|bytes| Saved::decode(&bytes))
            .collect::<Result<Vec<_>, _>>()?;
        for task in &decoded {
            self.driver.code.resume(task.clone(), &mut self.driver.world)?;
        }
        if let Some(activation) = decoded.iter().map(Saved::max_activation).max() {
            self.driver.serial = self.driver.serial.max(activation);
        }
        self.sleeping = decoded;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use faux_exec::reference::Session;

    #[test]
    fn repeatedly_loading_and_running_a_timer_reuses_its_argument_window() {
        use crate::save::{EncodedValue, SavedTimer};
        let code = crate::compile_text(r#"
{"session":"timers","entry":"root","layouts":{"i32":"I32","bool":"Bool"},"resources":{"last":["i32",0]},"components":{},"installed":[],"budget":8,"fuel":4}
region root {"signature":{"params":[],"result":"i32"},"slots":{"n":{"Value":"i32"}}}
root:0 - Int ["n",0]
root:1 - Return "n"
region tick {"signature":{"params":[["n",{"Value":"i32"}]],"result":"i32"},"slots":{"out":{"Inout":"i32"}}}
tick:0 - Resource ["out","last"]
tick:1 ! Write ["out","n"]
tick:2 - Return "n"
"#).unwrap();
        let mut simulation = code.simulation();
        let mut save = simulation.export_save().unwrap();
        save.timers.push(SavedTimer { due_frame: 0, func: "tick".into(), args: vec![], metered: false });
        for n in 1..=100 {
            save.timers[0].args = vec![EncodedValue::Int(n.to_string())];
            simulation.import_save(&save).unwrap();
            simulation.step::<true>(&[], vec![], FrameMeter { budget: 8, fuel: 4 }).unwrap().unwrap();
            assert_eq!(simulation.resources()["last"], n);
        }
        assert_eq!(simulation.driver.launch_windows.len(), 1);
        assert!(simulation.driver.launch_windows[0].is_empty());
    }

    #[test]
    fn restored_tasks_allocate_fresh_activations() {
        let source = include_str!("../../../exec/samples/default.exec");
        let program: faux_exec::ir::Program = source.parse().unwrap();
        let code = crate::compile_text(source).unwrap();
        let mut reference = Session::new(&program).unwrap();
        let meter = FrameMeter { budget: 8, fuel: 4 };
        reference.root("main", 0, false, meter).unwrap().unwrap();
        let saved = reference
            .save_suspended(|task| Saved::capture(task, &program)?.encode())
            .unwrap();
        let restored_activation = saved
            .iter()
            .map(|bytes| Saved::decode(bytes).unwrap().max_activation())
            .max()
            .unwrap();

        let mut simulation = code.simulation();
        simulation.restore_suspended(saved).unwrap();
        assert_eq!(simulation.driver.serial, restored_activation);
        simulation.root::<true>("main", FrameMeter { budget: 8, fuel: 4 })
            .unwrap()
            .unwrap();
        let newest_activation = simulation
            .sleeping
            .iter()
            .map(Saved::max_activation)
            .max()
            .unwrap();
        assert!(newest_activation > restored_activation);
    }

    #[test]
    fn a_looping_task_keeps_only_the_locals_it_can_still_reach() {
        // 每轮新建两个局部，只有 `kept` 越过让出还在用。
        let source = r#"{"session":"loop","entry":"main","layouts":{"i32":"I32","bool":"Bool"},"resources":{"total":["i32",0]},"components":{},"installed":[],"before_resume":null,"budget":64,"fuel":64}
region main {"signature":{"params":[],"result":"i32"},"slots":{"out":{"Inout":"i32"},"one":{"Value":"i32"},"kept":{"Inout":"i32"},"spent":{"Inout":"i32"},"a":{"Value":"i32"},"b":{"Value":"i32"}},"owner":null,"lower":null}
main:0 - Resource ["out","total"]
main:1 - Int ["one",1]
main:2 - Local ["kept","one"]
main:3 - Local ["spent","one"]
main:4 ! Read ["a","spent"]
main:5 ! Write ["kept","a"]
main:6 - Yield
main:7 ! Read ["a","kept"]
main:8 ! Read ["b","out"]
main:9 ! Add ["a","a","b"]
main:10 ! Write ["out","a"]
main:11 ! Back "main:2"
"#;
        let program: faux_exec::ir::Program = source.parse().unwrap();
        let code = crate::compile_text(source).unwrap();
        let meter = || FrameMeter { budget: 64, fuel: 64 };
        let mut reference = Session::new(&program).unwrap();
        reference.root("main", 0, false, meter()).unwrap().unwrap();
        let mut simulation = code.simulation();
        simulation.root::<true>("main", meter()).unwrap().unwrap();
        for _ in 0..20 {
            assert_eq!(simulation.driver.world.local_count(), 1);
            reference.step(&[], vec![], meter()).unwrap().unwrap();
            simulation.step::<true>(&[], vec![], meter()).unwrap().unwrap();
            assert_eq!(simulation.resources(), reference.world.resource_snapshot());
        }
        assert_eq!(simulation.resources()["total"], 20);
    }
}
