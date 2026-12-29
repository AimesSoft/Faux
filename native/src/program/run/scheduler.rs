use faux_exec::reference::{Event, FrameMeter};
use faux_vm::{
    Failure, MixedContinuation, MixedEffect, MixedEntry, MixedFrame, MixedLaunch, MixedOutcome,
    MixedSession,
    save::{LoadReport, SaveData, SavedTimer},
};
use std::collections::{BTreeMap, VecDeque};

// 根调用可能与已挂起工作交错，按接纳顺序保存在同一队列。
enum Queued {
    Resume(MixedContinuation),
    Start(MixedLaunch),
}

enum Ready<'a> {
    Resume(&'a MixedContinuation),
    Kickoff(&'a MixedLaunch),
    Launch(MixedLaunch),
}

/// 混合帧只借用已提交的任务；队列和世界一起提交。
pub struct MixedScheduler<'code> {
    session: MixedSession<'code>,
    frame: u64,
    timers: Vec<(u64, MixedLaunch)>,
    queued: Vec<Queued>,
    children: BTreeMap<i64, MixedContinuation>,
}

type WorkResult = Result<Result<(Option<serde_json::Value>, Vec<MixedEffect>), Failure>, String>;
type FrameResult = Result<Result<(u64, Vec<MixedEffect>), Failure>, String>;

fn publish<'a>(
    frame: &mut MixedFrame<'_, '_>,
    current_frame: u64,
    children: usize,
    outcome: Result<MixedOutcome, Failure>,
    ready: &mut VecDeque<Ready<'a>>,
    sleeping: &mut Vec<Queued>,
    timers: &mut Vec<(u64, MixedLaunch)>,
    active_timers: &mut Vec<SavedTimer>,
) -> Result<(), Failure> {
    if let MixedOutcome::Suspended(continuation) = outcome? {
        sleeping.push(Queued::Resume(continuation));
    }
    frame.publish_segment();
    for launch in frame.take_launches() {
        if let Some(due) = launch.due {
            if due > current_frame
                && let Ok(encoded) = frame.encode_timer(due, &launch)
            {
                active_timers.push(encoded);
            }
            timers.push((due, launch));
        } else {
            ready.push_back(Ready::Launch(launch));
        }
    }
    frame.set_save_context(
        active_timers.clone(),
        children + sleeping.len() + ready.len(),
    );
    Ok(())
}

impl<'code> MixedScheduler<'code> {
    pub fn new(session: MixedSession<'code>) -> Self {
        Self {
            session,
            frame: 0,
            timers: Vec::new(),
            queued: Vec::new(),
            children: BTreeMap::new(),
        }
    }

    pub fn frame(&self) -> u64 {
        self.frame
    }

    pub fn session(&self) -> &MixedSession<'code> {
        &self.session
    }

    pub fn session_mut(&mut self) -> &mut MixedSession<'code> {
        &mut self.session
    }

    pub fn task_count(&self) -> usize {
        self.queued.len()
    }

    pub(crate) fn has_queued_work(&self) -> bool {
        !self.queued.is_empty() || !self.timers.is_empty()
    }

    pub(crate) fn cancel_child(&mut self, id: i64) {
        if let Some(cont) = self.children.remove(&id) {
            let pending = !self.children.is_empty() || !self.queued.is_empty();
            self.session
                .discard_continuation(cont, pending)
                .expect("子任务续体只取自本会话的已提交段");
        }
    }

    pub fn blockers(&self) -> Vec<String> {
        let describe = |launch: &MixedLaunch| {
            format!(
                "队列 {:?} → {}",
                launch.due,
                self.session.launch_name(launch).unwrap()
            )
        };
        let mut paths: Vec<_> = self
            .queued
            .iter()
            .enumerate()
            .map(|(i, item)| match item {
                Queued::Resume(cont) => format!(
                    "工作 {} → 挂起续体 {i} → {}",
                    self.frame,
                    self.session.continuation_path(cont).unwrap()
                ),
                Queued::Start(task) => describe(task),
            })
            .collect();
        paths.extend(self.children.iter().map(|(id, cont)| {
            format!(
                "挂起的子任务 {id}：{}",
                self.session.continuation_path(cont).unwrap()
            )
        }));
        paths.extend(self.timers.iter().map(|(_, task)| describe(task)));
        paths
    }

    pub(crate) fn inherit(
        &mut self,
        old: &MixedScheduler<'_>,
        state: &faux_exec::model::MigratedState,
        convert: impl FnMut(&str, &str, &serde_json::Value, &str) -> Result<serde_json::Value, String>,
    ) -> Result<(), String> {
        if !old.blockers().is_empty() {
            return Err("旧工作尚未排空".into());
        }
        self.session.inherit(&old.session, state, convert)?;
        self.frame = old.frame;
        Ok(())
    }

    /// 一次通用根工作。只在根提交后才接纳它排入的动作，后续调用 step 可排空。
    pub(crate) fn work(
        &mut self,
        entry: &MixedEntry,
        args: &[serde_json::Value],
        meter: &mut FrameMeter,
        child: Option<i64>,
        cancelled: impl FnOnce() -> bool,
    ) -> WorkResult {
        self.root(entry, Some(args), meter, child, cancelled)
    }

    fn root(
        &mut self,
        entry: &MixedEntry,
        args: Option<&[serde_json::Value]>,
        meter: &mut FrameMeter,
        child: Option<i64>,
        cancelled: impl FnOnce() -> bool,
    ) -> WorkResult {
        let active = self
            .timers
            .iter()
            .filter_map(|(due, launch)| self.session.encode_timer(*due, launch).ok())
            .collect();
        let resume = child.and_then(|id| self.children.get(&id));
        let pending = self.task_count() + self.children.len() - usize::from(resume.is_some());
        self.session.set_save_context(active, pending);
        let mut frame = if entry.view_only() {
            self.session.begin_view(self.frame, 0, vec![], meter, vec![])?
        } else {
            self.session.begin_segment(self.frame, 0, vec![], meter, Some(vec![]))?
        };
        let outcome = match (resume, args) {
            (Some(cont), _) => frame.resume(cont),
            (None, Some(values)) => frame.enter_values(entry, values, None),
            (None, None) => frame.enter_root(entry),
        }?;
        // 取消发生在提交点之前，丢弃 MixedFrame 会撤销世界、外调出箱和排队增量。
        if cancelled() {
            return Err("工作已取消".into());
        }
        let result = match outcome {
            Ok(outcome) => outcome,
            Err(failure) => return Ok(Err(failure)),
        };
        if entry.view_only() {
            let MixedOutcome::Returned(value) = result else {
                return Err("表现根不能挂起".into());
            };
            let (effects, _) = frame.finish_view()?;
            return Ok(Ok((Some(value), effects)));
        }
        let launches = frame.take_launches();
        let pending =
            pending + launches.len() + usize::from(matches!(result, MixedOutcome::Suspended(_)));
        frame.set_save_context(Vec::new(), pending);
        let effects = frame.commit()?;
        for launch in launches {
            if let Some(due) = launch.due {
                self.timers.push((due, launch));
            } else {
                self.queued.push(Queued::Start(launch));
            }
        }
        // 仅在事务提交后替换或移除原栈，故障由调用者选择重试或取消。
        let value = match result {
            MixedOutcome::Returned(v) => {
                if let Some(id) = child {
                    self.children.remove(&id);
                }
                Some(v)
            }
            MixedOutcome::Suspended(cont) => {
                match child {
                    Some(id) => {
                        self.children.insert(id, cont);
                    }
                    None => self.queued.push(Queued::Resume(cont)),
                }
                None
            }
        };
        Ok(Ok((value, effects)))
    }

    /// v1 可编码定时动作，其他排队或挂起工作必须先排空。
    pub fn export_save(&self) -> Result<SaveData, String> {
        faux_vm::save::require_drained(self.task_count() + self.children.len())?;
        let mut encoded_timers = Vec::with_capacity(self.timers.len());
        for (due, launch) in &self.timers {
            encoded_timers.push(self.session.encode_timer(*due, launch)?);
        }
        self.session.export_save(self.frame, &encoded_timers)
    }

    /// 原子读档（R-6）：先由 `MixedSession` 校验并恢复世界，再重建定时器队列并清空挂起状态。
    pub fn import_save(&mut self, save: &SaveData) -> Result<LoadReport, String> {
        faux_vm::save::require_drained(self.children.len())?;
        let (report, valid_timers) = self.session.import_save(save)?;
        let mut restored_timers = Vec::with_capacity(valid_timers.len());
        for timer in &valid_timers {
            let launch = self.session.decode_timer(timer)?;
            restored_timers.push((timer.due_frame, launch));
        }
        self.frame = report.frame;
        self.timers = restored_timers;
        self.queued.clear();
        Ok(report)
    }

    pub fn kickoff(
        &mut self,
        entry: &MixedEntry,
        meter: &mut FrameMeter,
    ) -> Result<Result<Vec<MixedEffect>, Failure>, String> {
        if self.frame != 0 {
            return Err("开局根必须先于模拟帧".into());
        }
        Ok(self
            .root(entry, None, meter, None, || false)?
            .map(|(_, effects)| effects))
    }

    pub fn present(
        &mut self,
        entries: &[MixedEntry],
        segment: u64,
        inputs: &[Event],
        meter: impl Fn() -> FrameMeter,
    ) -> Result<(Vec<MixedEffect>, Vec<Failure>), String> {
        let index = self.frame.checked_sub(1).ok_or("表现阶段需要已提交的帧")?;
        let mut effects = Vec::new();
        let mut faults = Vec::new();
        let mut visible = self.session.committed_events();
        for (offset, entry) in entries.iter().enumerate() {
            let mut meter = meter();
            let mut frame = self.session.begin_view(
                index,
                segment + offset as u64,
                inputs.to_vec(),
                &mut meter,
                visible.clone(),
            )?;
            match frame.enter_root(entry)? {
                Ok(MixedOutcome::Returned(_)) => {
                    let (emitted, events) = frame.finish_view()?;
                    visible = events;
                    effects.extend(emitted);
                }
                Ok(MixedOutcome::Suspended(_)) => return Err("表现根不能挂起".into()),
                Err(fault) => faults.push(fault),
            }
        }
        Ok((effects, faults))
    }

    /// 到期任务先于系统；旧续体先于本帧新启动的任务。
    /// 系统回调须进入已链接根，不得增加调用计费点。
    pub fn step(
        &mut self,
        inputs: Vec<Event>,
        meter: &mut FrameMeter,
        systems: usize,
        enter_system: impl FnMut(
            &mut MixedFrame<'_, 'code>,
            usize,
        ) -> Result<Result<MixedOutcome, Failure>, String>,
    ) -> FrameResult {
        self.step_with_progress(inputs, meter, systems, enter_system, |_, _| {})
    }

    /// 报告每段在前后两次提交队列中的位置。失败时外层也丢弃待发布的对应关系。
    pub(crate) fn step_with_progress(
        &mut self,
        inputs: Vec<Event>,
        meter: &mut FrameMeter,
        systems: usize,
        mut enter_system: impl FnMut(
            &mut MixedFrame<'_, 'code>,
            usize,
        ) -> Result<Result<MixedOutcome, Failure>, String>,
        mut progress: impl FnMut(Option<usize>, Option<usize>),
    ) -> FrameResult {
        let current_frame = self.frame;
        let mut active_timers = Vec::new();
        for (due, launch) in self.timers.iter().filter(|(due, _)| *due > current_frame) {
            if let Ok(encoded) = self.session.encode_timer(*due, launch) {
                active_timers.push(encoded);
            }
        }
        let initial_dropped = self.queued.len();
        self.session
            .set_save_context(active_timers.clone(), initial_dropped + self.children.len());

        let mut frame = self.session.begin(current_frame, inputs, meter)?;
        let mut ready: VecDeque<_> = self
            .queued
            .iter()
            .map(|item| match item {
                Queued::Resume(continuation) => Ready::Resume(continuation),
                Queued::Start(task) => Ready::Kickoff(task),
            })
            .collect();
        let mut sleeping = Vec::new();
        let mut timers = Vec::new();
        let mut segments = 0;
        for (_, task) in self.timers.iter().filter(|(due, _)| *due <= current_frame) {
            let outcome = frame.start_task(task)?;
            let next = sleeping.len();
            if let Err(failure) = publish(
                &mut frame,
                current_frame,
                self.children.len(),
                outcome,
                &mut ready,
                &mut sleeping,
                &mut timers,
                &mut active_timers,
            ) {
                return Ok(Err(failure));
            }
            progress(None, (sleeping.len() > next).then_some(next));
            segments += 1;
        }
        for index in 0..systems {
            let outcome = enter_system(&mut frame, index)?;
            let next = sleeping.len();
            if let Err(failure) = publish(
                &mut frame,
                current_frame,
                self.children.len(),
                outcome,
                &mut ready,
                &mut sleeping,
                &mut timers,
                &mut active_timers,
            ) {
                return Ok(Err(failure));
            }
            progress(None, (sleeping.len() > next).then_some(next));
            segments += 1;
        }
        let mut prior = 0..initial_dropped;
        while let Some(task) = ready.pop_front() {
            let outcome = match task {
                Ready::Resume(continuation) => frame.resume(continuation)?,
                Ready::Kickoff(launch) => frame.start_task(launch)?,
                Ready::Launch(launch) => frame.start_task(&launch)?,
            };
            let next = sleeping.len();
            if let Err(failure) = publish(
                &mut frame,
                current_frame,
                self.children.len(),
                outcome,
                &mut ready,
                &mut sleeping,
                &mut timers,
                &mut active_timers,
            ) {
                return Ok(Err(failure));
            }
            progress(prior.next(), (sleeping.len() > next).then_some(next));
            segments += 1;
        }
        let effects = frame.commit()?;
        self.timers.retain(|(due, _)| *due > current_frame);
        self.timers.extend(timers);
        self.queued = sleeping;
        self.frame += 1;
        Ok(Ok((segments, effects)))
    }
}
