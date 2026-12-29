use faux_exec::reference::{Event, FrameMeter};
use faux_vm::{
    Failure, MixedContinuation, MixedEffect, MixedEntry, MixedFrame, MixedLaunch, MixedOutcome,
    MixedSession,
    save::{LoadReport, SaveData, SavedTimer},
};
use std::collections::VecDeque;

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
    sleeping: Vec<MixedContinuation>,
    kickoff_ready: Vec<MixedLaunch>,
}

type FrameResult = Result<Result<(u64, Vec<MixedEffect>), Failure>, String>;

fn publish<'a>(
    frame: &mut MixedFrame<'_, '_>,
    current_frame: u64,
    outcome: Result<MixedOutcome, Failure>,
    ready: &mut VecDeque<Ready<'a>>,
    sleeping: &mut Vec<MixedContinuation>,
    timers: &mut Vec<(u64, MixedLaunch)>,
    active_timers: &mut Vec<SavedTimer>,
) -> Result<(), Failure> {
    if let MixedOutcome::Suspended(continuation) = outcome? {
        sleeping.push(continuation);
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
    frame.set_save_context(active_timers.clone(), sleeping.len() + ready.len());
    Ok(())
}

impl<'code> MixedScheduler<'code> {
    pub fn new(session: MixedSession<'code>) -> Self {
        Self {
            session,
            frame: 0,
            timers: Vec::new(),
            sleeping: Vec::new(),
            kickoff_ready: Vec::new(),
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
        self.sleeping.len() + self.kickoff_ready.len()
    }

    pub fn blockers(&self) -> Vec<String> {
        let mut paths = Vec::new();
        for (i, _) in self.sleeping.iter().enumerate() {
            paths.push(format!("工作 {} → 挂起续体 {i}", self.frame));
        }
        for launch in self
            .kickoff_ready
            .iter()
            .chain(self.timers.iter().map(|(_, task)| task))
        {
            paths.push(format!(
                "队列 {:?} → {}",
                launch.due,
                self.session.launch_name(launch).unwrap()
            ));
        }
        paths
    }

    pub(crate) fn inherit(
        &mut self,
        old: &MixedScheduler<'_>,
        values: &std::collections::BTreeMap<String, serde_json::Value>,
        convert: impl FnMut(&str, &str, &serde_json::Value, &str) -> Result<serde_json::Value, String>,
    ) -> Result<(), String> {
        if !old.blockers().is_empty() {
            return Err("旧工作尚未排空".into());
        }
        self.session.inherit(&old.session, values, convert)?;
        self.frame = old.frame;
        Ok(())
    }

    /// 一次通用根工作。只在根提交后才接纳它排入的动作，后续调用 step 可排空。
    pub(crate) fn work(
        &mut self,
        entry: &MixedEntry,
        args: &[serde_json::Value],
        meter: &mut FrameMeter,
    ) -> Result<Result<(Option<serde_json::Value>, Vec<MixedEffect>), Failure>, String> {
        let active = self
            .timers
            .iter()
            .filter_map(|(due, launch)| self.session.encode_timer(*due, launch).ok())
            .collect();
        self.session.set_save_context(active, self.task_count());
        let mut frame = self.session.begin(self.frame, vec![], meter)?;
        let result = match frame.enter_values(entry, args, None)? {
            Ok(outcome) => outcome,
            Err(failure) => return Ok(Err(failure)),
        };
        frame.publish_segment();
        let launches = frame.take_launches();
        let effects = frame.commit()?;
        for launch in launches {
            if let Some(due) = launch.due {
                self.timers.push((due, launch));
            } else {
                self.kickoff_ready.push(launch);
            }
        }
        self.frame += 1;
        let value = match result {
            MixedOutcome::Returned(v) => Some(v),
            MixedOutcome::Suspended(cont) => {
                self.sleeping.push(cont);
                None
            }
        };
        Ok(Ok((value, effects)))
    }

    /// 导出当前已提交状态的完整存档（含当前帧号、全部待触发定时器与挂起任务数）。
    pub fn export_save(&self) -> Result<SaveData, String> {
        let mut encoded_timers = Vec::with_capacity(self.timers.len());
        for (due, launch) in &self.timers {
            encoded_timers.push(self.session.encode_timer(*due, launch)?);
        }
        self.session.export_save_with_dropped(
            self.frame,
            &encoded_timers,
            self.sleeping.len() + self.kickoff_ready.len(),
        )
    }

    /// 原子读档（R-6）：先由 `MixedSession` 校验并恢复世界，再重建定时器队列并清空挂起状态。
    pub fn import_save(&mut self, save: &SaveData) -> Result<LoadReport, String> {
        let (report, valid_timers) = self.session.import_save(save)?;
        let mut restored_timers = Vec::with_capacity(valid_timers.len());
        for timer in &valid_timers {
            let launch = self.session.decode_timer(timer)?;
            restored_timers.push((timer.due_frame, launch));
        }
        self.frame = report.frame;
        self.timers = restored_timers;
        self.sleeping.clear();
        self.kickoff_ready.clear();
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
        let mut active_timers = Vec::new();
        for (due, launch) in &self.timers {
            if let Ok(encoded) = self.session.encode_timer(*due, launch) {
                active_timers.push(encoded);
            }
        }
        let dropped = self.sleeping.len() + self.kickoff_ready.len();
        self.session.set_save_context(active_timers, dropped);
        let mut frame = self
            .session
            .begin_segment(0, 0, vec![], meter, Some(vec![]))?;
        let outcome = match frame.enter_root(entry)? {
            Ok(outcome) => outcome,
            Err(failure) => return Ok(Err(failure)),
        };
        let launches = frame.take_launches();
        let effects = frame.commit()?;
        for launch in launches {
            if let Some(due) = launch.due {
                self.timers.push((due, launch));
            } else {
                self.kickoff_ready.push(launch);
            }
        }
        if let MixedOutcome::Suspended(continuation) = outcome {
            self.sleeping.push(continuation);
        }
        Ok(Ok(effects))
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
        mut enter_system: impl FnMut(
            &mut MixedFrame<'_, 'code>,
            usize,
        ) -> Result<Result<MixedOutcome, Failure>, String>,
    ) -> FrameResult {
        let current_frame = self.frame;
        let mut active_timers = Vec::new();
        for (due, launch) in self.timers.iter().filter(|(due, _)| *due > current_frame) {
            if let Ok(encoded) = self.session.encode_timer(*due, launch) {
                active_timers.push(encoded);
            }
        }
        let initial_dropped = self.sleeping.len() + self.kickoff_ready.len();
        self.session
            .set_save_context(active_timers.clone(), initial_dropped);

        let mut frame = self.session.begin(current_frame, inputs, meter)?;
        let mut ready: VecDeque<_> = self
            .kickoff_ready
            .iter()
            .map(Ready::Kickoff)
            .chain(self.sleeping.iter().map(Ready::Resume))
            .collect();
        let mut sleeping = Vec::new();
        let mut timers = Vec::new();
        let mut segments = 0;
        for (_, task) in self.timers.iter().filter(|(due, _)| *due <= current_frame) {
            let outcome = frame.start_task(task)?;
            if let Err(failure) = publish(
                &mut frame,
                current_frame,
                outcome,
                &mut ready,
                &mut sleeping,
                &mut timers,
                &mut active_timers,
            ) {
                return Ok(Err(failure));
            }
            segments += 1;
        }
        for index in 0..systems {
            let outcome = enter_system(&mut frame, index)?;
            if let Err(failure) = publish(
                &mut frame,
                current_frame,
                outcome,
                &mut ready,
                &mut sleeping,
                &mut timers,
                &mut active_timers,
            ) {
                return Ok(Err(failure));
            }
            segments += 1;
        }
        while let Some(task) = ready.pop_front() {
            let outcome = match task {
                Ready::Resume(continuation) => frame.resume(continuation)?,
                Ready::Kickoff(launch) => frame.start_task(launch)?,
                Ready::Launch(launch) => frame.start_task(&launch)?,
            };
            if let Err(failure) = publish(
                &mut frame,
                current_frame,
                outcome,
                &mut ready,
                &mut sleeping,
                &mut timers,
                &mut active_timers,
            ) {
                return Ok(Err(failure));
            }
            segments += 1;
        }
        let effects = frame.commit()?;
        self.timers.retain(|(due, _)| *due > current_frame);
        self.timers.extend(timers);
        self.sleeping = sleeping;
        self.kickoff_ready.clear();
        self.frame += 1;
        Ok(Ok((segments, effects)))
    }
}
