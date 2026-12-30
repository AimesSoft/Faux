//! 从公开的发布接口构建应用。在同一进程中逐项执行 JSON 工作、检查和换版。
use faux::SourceFile;
use faux_native::delivery::{Executable, Instance, Plan, Preparation, Profile, Publication, Trial};
use faux_pipeline::{
    evolution::{Error, Migration, Replay, ReplayLayouts},
    program::LiveProgram,
    release::{Change, ProjectStore, Release, project_diff},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    env, fs,
    io::{self, BufRead, Write},
    path::{Path, PathBuf},
    process::ExitCode,
    time::{Duration, Instant},
};

const USAGE: &str = "faux-live [--profile jit|interpreter] [--cache 目录] 命令
  build 应用目录 本体.fox… [--mods 扩展.fox…]
  import 应用目录 版本.json
  inspect 应用目录 [模块::定义]
  project 应用目录 [新草稿目录]
  archive 应用目录 版本.json
  report 应用目录
  run 应用目录 [操作.jsonl]
  resume 应用目录 检查点.json [操作.jsonl]
  republish 应用目录 新目录
run 未给文件时从标准输入逐行读取操作，详见 examples/evolving/self_edit.md";

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", deny_unknown_fields)]
enum Action {
    Call {
        entry: String,
        #[serde(default)]
        args: Vec<Value>,
        #[serde(default)]
        sample: bool,
    },
    Inspect {
        #[serde(default)]
        id: String,
    },
    CheckEdits {
        version: String,
        #[serde(rename = "projectRevision")]
        project_revision: Option<String>,
        edits: Value,
        #[serde(default)]
        name: String,
    },
    Observe {
        field: String,
        limit: usize,
    },
    Frames {
        region: String,
    },
    Closures,
    ReleaseClosure {
        id: u64,
    },
    Report,
    Project,
    Checkout {
        dir: PathBuf,
    },
    PrepareArchive {
        path: PathBuf,
        version: String,
        #[serde(rename = "projectRevision")]
        project_revision: Option<String>,
        generation: u64,
        #[serde(default)]
        migration: Migration,
        #[serde(default)]
        background: bool,
    },
    PrepareRelease {
        path: PathBuf,
        version: String,
        #[serde(rename = "projectRevision")]
        project_revision: Option<String>,
        generation: u64,
        #[serde(rename = "targetVersion")]
        target_version: String,
        #[serde(rename = "targetProjectRevision")]
        target_project_revision: Option<String>,
        #[serde(default)]
        migration: Migration,
        #[serde(default)]
        background: bool,
    },
    Prepare {
        change: Value,
        #[serde(default)]
        migration: Migration,
        #[serde(default)]
        background: bool,
    },
    Ready,
    Finish,
    Preview,
    Trial {
        name: String,
        #[serde(default)]
        replay: Replay,
    },
    TrialCall {
        name: String,
        entry: String,
        #[serde(default)]
        args: Vec<Value>,
        #[serde(default)]
        sample: bool,
    },
    TrialDrain {
        name: String,
        #[serde(default)]
        sample: bool,
    },
    TrialReport {
        name: String,
    },
    TrialFrames {
        name: String,
        region: String,
    },
    TrialInspect {
        name: String,
        #[serde(default)]
        id: String,
    },
    TrialSnapshot {
        name: String,
    },
    TrialRoots {
        name: String,
    },
    TrialRelease {
        name: String,
        id: u64,
    },
    Promote {
        name: String,
    },
    DiscardTrial {
        name: String,
    },
    Adopt,
    DrainAndAdopt {
        #[serde(rename = "timeoutMs")]
        timeout_ms: u64,
    },
    Drain {
        #[serde(default)]
        sample: bool,
    },
    Roots,
    Snapshot,
    Checkpoint {
        path: PathBuf,
    },
    Export {
        dir: PathBuf,
    },
    Republish {
        dir: PathBuf,
    },
    Archive {
        path: PathBuf,
    },
}

impl Action {
    fn branch(&self) -> Option<&str> {
        match self {
            Self::Trial { name, .. }
            | Self::TrialCall { name, .. }
            | Self::TrialDrain { name, .. }
            | Self::TrialReport { name }
            | Self::TrialFrames { name, .. }
            | Self::TrialInspect { name, .. }
            | Self::TrialSnapshot { name }
            | Self::TrialRoots { name }
            | Self::TrialRelease { name, .. }
            | Self::Promote { name }
            | Self::DiscardTrial { name } => Some(name),
            _ => None,
        }
    }
}

struct Branch {
    trial: Trial,
    replay: Replay,
}

#[derive(Default)]
enum HeldPlan {
    #[default]
    Empty,
    Ready(Plan),
    Stale,
}

impl HeldPlan {
    fn get(&mut self) -> Result<&mut Plan, Error> {
        match self {
            Self::Empty => Err(Error::Invalid),
            Self::Ready(plan) => Ok(plan),
            Self::Stale => Err(Error::Stale),
        }
    }
}

// 从当前工程派生的请求和宿主按完整身份选择的历史归档分开处理。
enum Target {
    Derived,
    Published {
        version: String,
        project_revision: Option<String>,
    },
}

struct Live {
    instance: Instance,
    plan: HeldPlan,
    trials: BTreeMap<String, Branch>,
    pending: Option<(Preparation, Value)>,
    cache: PathBuf,
}

fn with_revision(release: &Release, mut data: Value) -> Value {
    if let Some(revision) = release.project_revision() {
        data["projectRevision"] = json!(revision);
    }
    data
}

impl Live {
    fn execute(&mut self, action: Action) -> Result<(&'static str, Value), Error> {
        let result = self.apply(action);
        // 自更新、提升试验或预演后提交普通工作都能使计划永久过期。
        // 留下 Stale 供下一条命令查询，立即放开候选及其机器码。
        if let HeldPlan::Ready(plan) = &self.plan
            && matches!(self.instance.check_plan(plan), Err(Error::Stale))
        {
            self.plan = HeldPlan::Stale;
        }
        result
    }

    fn prepared(&mut self, plan: Plan, impact: Value) -> (&'static str, Value) {
        let result = json!({"impact":impact,"report":plan.report(),"blockers":plan.blockers()});
        self.plan = HeldPlan::Ready(plan);
        ("Prepared", result)
    }

    fn read_archive(
        &mut self,
        path: &Path,
        version: &str,
        project_revision: Option<&str>,
        generation: u64,
    ) -> Result<Release, Error> {
        self.pending = None;
        self.plan = HeldPlan::Empty;
        let current = self.instance.current_release();
        if generation != self.instance.generation()
            || version != current.version()
            || project_revision != current.project_revision()
        {
            return Err(Error::Stale);
        }
        let bytes =
            fs::read(path).map_err(|e| Error::Failed(format!("{}：{e}", path.display())))?;
        let text = std::str::from_utf8(&bytes).map_err(|e| Error::Conflict(e.to_string()))?;
        Release::decode(text).map_err(Error::Conflict)
    }

    fn prepare(
        &mut self,
        next: Release,
        target: Target,
        migration: Migration,
        background: bool,
    ) -> Result<(&'static str, Value), Error> {
        let instance = &self.instance;
        let release = instance.current_release();
        let direct = match target {
            Target::Derived => release.project_revision().is_some(),
            Target::Published {
                version,
                project_revision,
            } => {
                if version != next.version()
                    || project_revision.as_deref() != next.project_revision()
                {
                    return Err(Error::Stale);
                }
                false
            }
        };
        let mut impact = release.impact(&next);
        if release.project_revision().is_some() && next.project_revision().is_some() {
            impact["projectDiff"] = project_diff(release, &next).map_err(Error::Conflict)?;
        }
        if background {
            let job = if direct {
                instance.prepare_project_async(release, &next, migration)?
            } else {
                instance.prepare_release_async(next, migration)?
            };
            self.pending = Some((job, impact.clone()));
            return Ok(("Preparing", impact));
        }
        let plan = if direct {
            instance.prepare_project(release, &next, migration)?
        } else {
            instance.prepare_release(next, migration)?
        };
        Ok(self.prepared(plan, impact))
    }

    fn apply(&mut self, action: Action) -> Result<(&'static str, Value), Error> {
        let instance = &mut self.instance;
        let release = instance.current_release();
        Ok(match action {
            Action::Call { entry, args, .. } => match instance.work(&entry, &args)? {
                Some(value) => ("Returned", value),
                None => ("Suspended", Value::Null),
            },
            Action::Inspect { id } => ("Inspected", instance.inspect(&id).map_err(Error::Failed)?),
            Action::CheckEdits {
                version,
                project_revision,
                edits,
                name,
            } => {
                if version != release.version()
                    || project_revision.as_deref() != release.project_revision()
                {
                    return Err(Error::Stale);
                }
                (
                    "Checked",
                    release
                        .preview_report(&edits, &name)
                        .unwrap_or_else(|data| data),
                )
            }
            Action::Observe { field, limit } => (
                "Observed",
                instance
                    .observe_field(&field, limit)
                    .map_err(Error::Failed)?,
            ),
            Action::Frames { region } => (
                "Frames",
                instance
                    .executable()
                    .frames(&region)
                    .map_err(Error::Failed)?,
            ),
            Action::Closures => ("Closures", json!(instance.closures().ids())),
            Action::ReleaseClosure { id } => {
                instance.closures().release(id)?;
                ("Released", Value::Null)
            }
            Action::Report => ("Report", json!(instance.executable().report())),
            Action::Project => ("Project", release.project_info().map_err(Error::Failed)?),
            Action::Checkout { dir } => {
                let info = release.project_info().map_err(Error::Failed)?;
                ProjectStore::checkout_release(release, &dir).map_err(Error::Failed)?;
                ("CheckedOut", info)
            }
            Action::PrepareArchive {
                path,
                version,
                project_revision,
                generation,
                migration,
                background,
            } => {
                let next =
                    self.read_archive(&path, &version, project_revision.as_deref(), generation)?;
                return self.prepare(next, Target::Derived, migration, background);
            }
            Action::PrepareRelease {
                path,
                version,
                project_revision,
                generation,
                target_version,
                target_project_revision,
                migration,
                background,
            } => {
                let next =
                    self.read_archive(&path, &version, project_revision.as_deref(), generation)?;
                let target = Target::Published {
                    version: target_version,
                    project_revision: target_project_revision,
                };
                return self.prepare(next, target, migration, background);
            }
            Action::Prepare {
                change,
                migration,
                background,
            } => {
                self.pending = None;
                self.plan = HeldPlan::Empty;
                let next = if change.is_array() {
                    release.edit(&change)
                } else {
                    let bound: Change = serde_json::from_value(change)
                        .map_err(|e| Error::Conflict(e.to_string()))?;
                    release.derive(&bound)
                }
                .map_err(Error::Conflict)?;
                return self.prepare(next, Target::Derived, migration, background);
            }
            Action::Ready => {
                let (worker, _) = self.pending.as_ref().ok_or(Error::Invalid)?;
                ("Ready", json!(worker.is_finished()))
            }
            Action::Finish => {
                let (worker, impact) = self.pending.take().ok_or(Error::Invalid)?;
                let plan = worker.finish()?;
                self.prepared(plan, impact)
            }
            Action::Preview => ("Previewed", instance.json_preview(self.plan.get()?)?),
            Action::Trial { name, replay } => {
                if name.is_empty() || self.trials.contains_key(&name) {
                    return Err(Error::Failed("试验名称为空或已经使用".into()));
                }
                let plan = self.plan.get()?;
                let trial = instance.trial_replay(plan, &replay)?;
                self.trials.insert(name, Branch { trial, replay });
                ("Started", json!(plan.report()))
            }
            Action::TrialReport { name } => {
                let trial = &self.trials.get(&name).ok_or(Error::Invalid)?.trial;
                ("Report", json!(trial.report()))
            }
            Action::TrialFrames { name, region } => {
                let trial = &self.trials.get(&name).ok_or(Error::Invalid)?.trial;
                ("Frames", trial.frames(&region).map_err(Error::Failed)?)
            }
            Action::TrialInspect { name, id } => {
                let trial = &self.trials.get(&name).ok_or(Error::Invalid)?.trial;
                ("Inspected", trial.inspect(&id).map_err(Error::Failed)?)
            }
            Action::TrialCall {
                name, entry, args, ..
            } => {
                let branch = self.trials.get_mut(&name).ok_or(Error::Invalid)?;
                match branch.trial.work(&entry, &args)? {
                    Some(value) => ("Returned", value),
                    None => ("Suspended", Value::Null),
                }
            }
            Action::TrialDrain { name, .. } => {
                let branch = self.trials.get_mut(&name).ok_or(Error::Invalid)?;
                ("Drained", json!(branch.trial.drain_once()?))
            }
            Action::TrialRoots { name } => {
                let trial = &self.trials.get(&name).ok_or(Error::Invalid)?.trial;
                ("Roots", trial.root_index())
            }
            Action::TrialSnapshot { name } => {
                let trial = &self.trials.get(&name).ok_or(Error::Invalid)?.trial;
                let mut snapshot = trial.json_snapshot()?;
                snapshot["blockers"] = json!(trial.blockers());
                snapshot["closures"] = json!(trial.closures().ids());
                ("Snapshot", snapshot)
            }
            Action::TrialRelease { name, id } => {
                let trial = &self.trials.get(&name).ok_or(Error::Invalid)?.trial;
                trial.closures().release(id)?;
                ("Released", Value::Null)
            }
            Action::Promote { name } => {
                let branch = self.trials.get(&name).ok_or(Error::Invalid)?;
                instance.promote(&branch.trial)?;
                self.trials.remove(&name);
                ("Adopted", Value::Null)
            }
            Action::DiscardTrial { name } => {
                self.trials.remove(&name).ok_or(Error::Invalid)?;
                ("Discarded", Value::Null)
            }
            Action::Adopt => {
                instance.adopt(self.plan.get()?)?;
                self.plan = HeldPlan::Empty;
                ("Adopted", Value::Null)
            }
            Action::DrainAndAdopt { timeout_ms } => {
                let plan = self.plan.get()?;
                let end = Instant::now()
                    .checked_add(Duration::from_millis(timeout_ms))
                    .ok_or_else(|| Error::Failed("排空期限超出范围".into()))?;
                let mut last = instance.state_revision();
                instance.drain_and_adopt(plan, end, |old| {
                    // 有旧工作提交时立即推进下一步。只剩宿主持有的引用时避免忙等。
                    let current = old.state_revision();
                    if current == last {
                        std::thread::sleep(
                            end.saturating_duration_since(Instant::now())
                                .min(Duration::from_millis(1)),
                        );
                    }
                    last = current;
                    Ok(())
                })?;
                self.plan = HeldPlan::Empty;
                ("Adopted", Value::Null)
            }
            Action::Drain { .. } => ("Drained", json!(instance.advance()?)),
            Action::Checkpoint { path } => {
                instance.checkpoint()?.write(&path)?;
                ("Checkpointed", json!(path))
            }
            Action::Roots => ("Roots", instance.root_index()),
            Action::Snapshot => {
                let mut snapshot = instance.json_snapshot()?;
                snapshot["blockers"] = json!(instance.blockers());
                snapshot["closures"] = json!(instance.closures().ids());
                ("Snapshot", snapshot)
            }
            Action::Export { dir } => {
                instance.executable().export(&dir).map_err(Error::Failed)?;
                ("Exported", json!(dir))
            }
            Action::Republish { dir } => {
                instance
                    .executable()
                    .republish(&dir, &self.cache)
                    .map_err(Error::Failed)?;
                ("Republished", json!(dir))
            }
            Action::Archive { path } => {
                fs::write(&path, release.encode().map_err(Error::Failed)?)
                    .map_err(|e| Error::Failed(format!("{}：{e}", path.display())))?;
                ("Archived", json!(path))
            }
        })
    }

    fn run(&mut self, input: impl BufRead) -> Result<(), String> {
        let mut out = io::stdout().lock();
        let mut failures = 0;
        let clock = Instant::now();
        let signatures =
            |app: &Instance| ReplayLayouts::new(app.loaded(), Some(app.current_release()));
        let mut layouts = signatures(&self.instance);
        for (index, line) in input.lines().enumerate() {
            let line = line.map_err(|e| e.to_string())?;
            if line.trim().is_empty() {
                continue;
            }
            let release = self.instance.current_release();
            let generation = self.instance.generation();
            let start = with_revision(
                release,
                json!({"version":release.version(),"generation":generation}),
            );
            let mut branch = None;
            let mut sample = None;
            let mut missing = None;
            let result = faux_pipeline::release::decode_document::<Action>(line.as_bytes())
                .map_err(Error::Failed)
                .and_then(|action| {
                    branch = action.branch().map(str::to_owned);
                    // 这些命令使用本会话持有的对象。缺失时保留 Invalid 类别并说明具体前提。
                    missing = match &action {
                        Action::Ready | Action::Finish if self.pending.is_none() => {
                            Some(("preparation", "没有待领取的后台准备结果"))
                        }
                        Action::Adopt | Action::Preview | Action::DrainAndAdopt { .. }
                        | Action::Trial { .. } if matches!(self.plan, HeldPlan::Empty) => {
                            Some(("plan", if self.pending.is_some() {
                                "请先用 finish 领取后台准备的计划"
                            } else {
                                "没有待采用的计划，请先用 prepare 准备变更"
                            }))
                        }
                        Action::Trial { .. } => None,
                        _ if branch.as_ref().is_some_and(|n| !self.trials.contains_key(n)) => {
                            Some(("trial", "试验尚未创建或已经关闭"))
                        }
                        _ => None,
                    };
                    let input = match &action {
                        Action::Call {
                            entry,
                            args,
                            sample: true,
                        }
                        | Action::TrialCall { entry, args, sample: true, .. } => json!({"entry":entry,"args":args}),
                        Action::Drain { sample: true }
                        | Action::TrialDrain { sample: true, .. } => json!({"drain":true}),
                        _ => return self.execute(action),
                    };
                    // 自更新可能在本次工作结束时生效。采样绑定接纳时的版本。
                    let sampled = branch.as_ref()
                        .map(|name| self.trials.get(name).ok_or(Error::Invalid))
                        .transpose()?;
                    let (report, accepted) = match sampled {
                        Some(b) => (b.trial.report(), b.trial.generation()),
                        None => (self.instance.executable().report(), generation),
                    };
                    let mut data = json!({
                        "version":report.version,"generation":accepted,"executionId":report.execution_id,
                        "profile":report.profile,"input":input,
                    });
                    if let Some(revision) = &report.project_revision {
                        data["projectRevision"] = json!(revision);
                    }
                    if let Some(b) = sampled {
                        data["trial"] = json!({"name":branch, "remaining":b.replay.remaining()});
                    }
                    if faux_vm::count::ENABLED {
                        faux_vm::count::start();
                    }
                    let begin = clock.elapsed();
                    let result = self.execute(action);
                    let end = clock.elapsed();
                    let counts = faux_vm::count::ENABLED.then(faux_vm::count::take);
                    data["intervalNs"] = json!([begin.as_nanos(), end.as_nanos()]);
                    data["counts"] = json!(counts);
                    sample = Some(data);
                    result
                });
            let mut reply = match result {
                Ok((status, value)) => json!({"status":status,"result":value}),
                Err(error) => {
                    failures += 1;
                    match (error, missing) {
                        (Error::Invalid, Some((input, message))) => {
                            json!({"status":"Invalid","input":input,"error":message})
                        }
                        (error @ Error::Fault(_), _) => {
                            // 试验可能只移动了源码。故障属于执行它的分支，即使程序版本相同。
                            let release = match branch.as_ref().and_then(|n| self.trials.get(n)) {
                                Some(b) => b.trial.current_release(),
                                None => self.instance.current_release(),
                            };
                            error.diagnostic_at(release)
                        }
                        (error, _) => error.diagnostic(),
                    }
                }
            };
            if let Some(data) = sample {
                reply["sample"] = data;
            }
            if let Some(name) = branch {
                reply["trial"] = match self.trials.get_mut(&name) {
                    Some(Branch { trial, replay }) => {
                        let output = trial.take_output();
                        with_revision(
                            trial.current_release(),
                            json!({
                                "name":name, "version":trial.current_release().version(),
                                "generation":trial.generation(), "remaining":replay.remaining(),
                                "output":output,
                            }),
                        )
                    }
                    None => json!({"name":name,"closed":true}),
                };
            }
            reply["line"] = json!(index + 1);
            reply["start"] = start;
            reply = with_revision(self.instance.current_release(), reply);
            reply["version"] = json!(self.instance.current_release().version());
            reply["generation"] = json!(self.instance.generation());
            reply["output"] = json!(self.instance.take_output());
            let saves = self.instance.take_saves();
            if !saves.is_empty() {
                reply["saves"] = json!(saves);
            }
            let requests = self
                .instance
                .take_json_requests()
                .map_err(|e| e.to_string())?;
            reply["requestLayouts"] =
                Value::Array(requests.iter().map(|item| layouts.request(item)).collect());
            // 本段可能自行换版。出箱先按接单时的布局登记，再绑定下一段。
            if self.instance.generation() != generation {
                layouts = signatures(&self.instance);
            }
            reply["requests"] = json!(requests);
            writeln!(out, "{reply}")
                .and_then(|_| out.flush())
                .map_err(|e| e.to_string())?;
        }
        if failures != 0 {
            return Err(format!("{failures} 项操作失败"));
        }
        Ok(())
    }
}

fn read(path: &str) -> Result<String, String> {
    fs::read_to_string(path).map_err(|e| format!("{path}：{e}"))
}

fn show(value: Value) -> Result<(), String> {
    writeln!(io::stdout().lock(), "{value}").map_err(|e| e.to_string())
}

fn compile(paths: &[String]) -> Result<Release, String> {
    let mut files = vec![];
    let mut is_mod = false;
    for (index, path) in paths.iter().enumerate() {
        if path == "--mods" {
            if is_mod || files.is_empty() || index + 1 == paths.len() {
                return Err(USAGE.into());
            }
            is_mod = true;
        } else {
            files.push(SourceFile {
                path: path.clone(),
                text: read(path)?,
                is_mod,
            });
        }
    }
    Release::compile(&faux::library::complete(files))
}

fn run(args: &[String]) -> Result<(), String> {
    let mut profile = Profile::default();
    let mut cache = env::temp_dir().join("faux-live-cache");
    let mut remaining = args;
    while let [name, value, rest @ ..] = remaining {
        match name.as_str() {
            "--cache" => cache = value.into(),
            "--profile" => {
                profile = match value.as_str() {
                    "jit" => Profile::Jit,
                    "interpreter" => Profile::Interpreter,
                    _ => return Err(USAGE.into()),
                }
            }
            _ => break,
        }
        remaining = rest;
    }
    let [command, dir, rest @ ..] = remaining else {
        return Err(USAGE.into());
    };
    let dir = Path::new(dir);
    let load = || Executable::load(dir, profile);
    match (command.as_str(), rest) {
        ("build", [_, ..]) | ("import", [_]) => {
            let release = if command == "build" {
                compile(rest)?
            } else {
                Release::decode(&read(&rest[0])?)?
            };
            let app = Executable::build_program(release, Default::default(), &cache, profile)?;
            app.export(dir)?;
            show(json!(app.report()))?;
        }
        ("inspect", [] | [_]) => {
            let release = Publication::read(dir)?.release;
            let info = release.inspect(rest.first().map_or("", String::as_str))?;
            show(info)?;
        }
        ("project", [] | [_]) => {
            let release = Publication::read(dir)?.release;
            let info = release.project_info()?;
            if let [draft] = rest {
                ProjectStore::checkout_release(&release, Path::new(draft))?;
            }
            show(info)?;
        }
        ("archive", [path]) => {
            let source = Publication::read(dir)?;
            source.archive(Path::new(path))?;
            show(with_revision(
                &source.release,
                json!({"version":source.release.version(),"path":path}),
            ))?;
        }
        ("report", []) => show(json!(load()?.report()))?,
        ("republish", [new]) => {
            let source = Publication::read(dir)?;
            let result = with_revision(
                &source.release,
                json!({"version":source.release.version(),"dir":new}),
            );
            source.republish(Path::new(new), &cache, profile)?;
            show(result)?;
        }
        ("run", [] | [_]) | ("resume", [_] | [_, _]) => {
            let (instance, rest) = if command == "resume" {
                let saved = faux_native::delivery::Checkpoint::decode(read(&rest[0])?.as_bytes())
                    .map_err(|e| e.to_string())?;
                (
                    Instance::restore(std::rc::Rc::new(load()?), saved),
                    &rest[1..],
                )
            } else {
                (Instance::new(load()?), rest)
            };
            let mut live = Live {
                instance: instance.map_err(|e| e.to_string())?,
                plan: HeldPlan::Empty,
                trials: BTreeMap::new(),
                pending: None,
                cache,
            };
            match rest.first() {
                Some(path) => live.run(io::BufReader::new(
                    fs::File::open(path).map_err(|e| format!("{path}：{e}"))?,
                ))?,
                None => live.run(io::stdin().lock())?,
            }
        }
        _ => return Err(USAGE.into()),
    }
    Ok(())
}

fn main() -> ExitCode {
    let args = env::args().skip(1).collect::<Vec<_>>();
    if matches!(args.first().map(String::as_str), Some("--help" | "-h")) {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stale_cli_plans_do_not_keep_retired_code_after_promoting_a_trial() {
        let cache = env::temp_dir().join(format!("faux-live-plan-{}", std::process::id()));
        let base = Release::compile(&faux::library::complete(vec![SourceFile {
            path: "notebook.fox".into(),
            text: include_str!("../../../examples/evolving/self_edit.fox").into(),
            is_mod: false,
        }]))
        .unwrap();
        let prepare = |background| Action::Prepare {
            change: json!([{"add":"module bonus : sim\npatch more on notebook.score { around(n) { next(n) + 9 } }"}]),
            migration: Migration::default(),
            background,
        };
        let trial = || Action::Trial {
            name: "check".into(),
            replay: Replay::default(),
        };
        for profile in [Profile::Interpreter, Profile::Jit] {
            let executable =
                Executable::build_program(base.clone(), Default::default(), &cache, profile)
                    .unwrap();
            let mut live = Live {
                instance: Instance::new(executable).unwrap(),
                plan: HeldPlan::Empty,
                trials: BTreeMap::new(),
                pending: None,
                cache: cache.clone(),
            };
            live.execute(prepare(false)).unwrap();
            live.execute(trial()).unwrap();
            live.execute(Action::Promote {
                name: "check".into(),
            })
            .unwrap();
            let old = live.instance.watch();
            assert_eq!(old.live_batches() > 0, profile == Profile::Jit);
            let undo = json!([{"remove":"bonus"}]);
            let (_, result) = live
                .execute(Action::Call {
                    sample: false,
                    entry: "notebook::compose".into(),
                    args: vec![json!(undo.to_string())],
                })
                .unwrap();
            assert_eq!(result, 11);
            assert_eq!(live.instance.generation(), 2);
            assert_eq!(live.instance.current_release().version(), base.version());
            assert!(!old.alive(), "已提升的试验仍被过期计划持有");
            assert_eq!(old.live_batches(), 0);
            for action in [Action::Preview, trial(), Action::Adopt] {
                assert_eq!(live.execute(action), Err(Error::Stale));
            }
            live.execute(prepare(true)).unwrap();
            assert_eq!(live.execute(Action::Adopt), Err(Error::Invalid));
            live.execute(Action::Finish).unwrap();
            live.execute(Action::Preview).unwrap();
            live.execute(Action::Call {
                sample: false,
                entry: "notebook::score".into(),
                args: vec![json!(1)],
            })
            .unwrap();
            assert!(matches!(live.plan, HeldPlan::Stale));
            assert_eq!(live.execute(Action::Adopt), Err(Error::Stale));
            live.execute(prepare(true)).unwrap();
            live.execute(Action::Call {
                sample: false,
                entry: "notebook::revise".into(),
                args: vec![json!(3)],
            })
            .unwrap();
            assert_eq!(live.instance.generation(), 3);
            assert_eq!(live.execute(Action::Finish).unwrap().0, "Prepared");
            assert!(matches!(live.plan, HeldPlan::Stale));
            assert_eq!(live.execute(Action::Adopt), Err(Error::Stale));
            live.execute(prepare(false)).unwrap();
            live.execute(Action::Adopt).unwrap();
            assert_eq!(live.execute(Action::Adopt), Err(Error::Invalid));
        }
        fs::remove_dir_all(cache).unwrap();
    }
}
