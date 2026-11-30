use super::*;
use faux_exec::reference::{Event, FrameMeter};
use std::collections::VecDeque;

pub struct Simulation<'a> {
    driver: Driver<'a>,
    frame: u64,
    sleeping: Vec<Saved>,
    next_sleeping: Vec<Saved>,
    timers: Vec<(u64, Launch)>,
    scheduled: Vec<(u64, Launch)>,
    roots: VecDeque<Launch>,
    root_events: Option<Vec<Event>>,
    pub output: Vec<String>,
    pub log: Vec<String>,
    pub overlay: Vec<Value>,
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
            output: vec![],
            log: vec![],
            overlay: vec![],
            host_requests: vec![],
        }
    }
}

impl Simulation<'_> {
    pub fn set_extern_handler(&mut self, handler: Option<ExternHandler>) {
        self.driver.extern_handler = handler;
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
    }

    fn commit_effects(&mut self, view: bool) {
        for effect in self.driver.effects.drain(..) {
            match effect {
                Effect::Print(text) => self.output.push(text),
                Effect::Save(issued, slot) => self.log.push(if issued == slot {
                    format!("第 {} 帧：已存档到「{slot}」", self.frame)
                } else {
                    format!(
                        "第 {} 帧：拒绝存档。票是发给「{issued}」的，请求写的是「{slot}」",
                        self.frame
                    )
                }),
                Effect::Overlay(value) if view => self.overlay.push(value),
                Effect::Overlay(_) => (),
                Effect::HostRequest(request) => self.host_requests.push(request),
            }
        }
    }

    fn segment<const FAST: bool>(&mut self, mut stack: Stack) -> Result<Option<Saved>, Failure> {
        let status = self.driver.execute::<false, FAST>(&mut stack)?;
        if matches!(status, SegmentExit::Suspended) {
            Ok(Some(self.driver.code.suspend(stack, &self.driver.schema)))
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
                if std::mem::take(&mut self.driver.event_pending) {
                    events.extend(self.driver.world.pending_events(&self.driver.code.cfg));
                }
                self.root_events = Some(events);
                self.driver.world.commit();
                let mut launches = std::mem::take(&mut self.driver.launches);
                for (due, launch) in launches.drain(..) {
                    if let Some(due) = due {
                        self.timers.push((due, launch));
                    } else {
                        let stack = self.driver.launch(launch);
                        self.sleeping
                            .push(self.driver.code.suspend(stack, &self.driver.schema));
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
        let layouts = &self.driver.code.cfg.layouts;
        if !inputs
            .iter()
            .all(|input| crate::verify::fits(&input.value, &input.layout, layouts))
        {
            roots.clear();
            self.roots = roots;
            return Err("外壳输入不合布局".into());
        }
        let serial = self.driver.serial;
        self.begin(&meter);
        self.driver.world.expire_events();
        self.driver.inputs = inputs;
        let mut queue = std::mem::take(&mut self.driver.ready);
        queue.extend(self.sleeping.iter().cloned().map(|saved| {
            self.driver.code.resume(saved, &self.driver.schema).unwrap()
        }));
        let mut timers = std::mem::take(&mut self.timers);
        let frame = self.frame;
        let mut due = timers.iter().filter(|(due, _)| *due <= frame);
        while let Some(stack) = due.next().map(|(_, launch)| self.driver.launch_borrowed(launch))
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
                    self.scheduled.push((due, launch));
                } else {
                    queue.push_back(self.driver.launch(launch));
                }
            }
            self.driver.launches = launches;
            self.driver.segment += 1;
        }
        self.driver.inputs.clear();
        self.driver.world.commit();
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
}
