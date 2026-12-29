//! 从公开的发布接口构建应用。在同一进程中逐项执行 JSON 工作、检查和换版。
use faux::SourceFile;
use faux_native::delivery::{Executable, Instance, Plan, Preparation, Profile, Trial};
use faux_pipeline::{
    evolution::{Error, Migration, Replay},
    release::{Change, Release},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    env, fs,
    io::{self, BufRead, Write},
    path::{Path, PathBuf},
    process::ExitCode,
};

const USAGE: &str = "faux-live [--profile jit|interpreter] [--cache 目录] 命令
  build 应用目录 本体.fx… [--mods 扩展.fx…]
  import 应用目录 版本.json
  inspect 应用目录 [模块::定义]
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
    },
    Inspect {
        #[serde(default)]
        id: String,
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
    },
    TrialDrain {
        name: String,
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
    Drain,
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
            | Self::TrialDrain { name }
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

struct Live {
    instance: Instance,
    plan: Option<Plan>,
    trials: BTreeMap<String, Branch>,
    pending: Option<(Preparation, Value)>,
    cache: PathBuf,
}

fn describe(error: &Error) -> &'static str {
    match error {
        Error::Conflict(_) => "Conflict",
        Error::Invalid => "Invalid",
        Error::Stale => "Stale",
        Error::Blocked(_) => "Blocked",
        Error::Fault(_) => "Fault",
        Error::Failed(_) => "Failed",
        Error::Unavailable(_) => "Unavailable",
        Error::Cancelled => "Cancelled",
    }
}

impl Live {
    fn execute(&mut self, action: Action) -> Result<(&'static str, Value), Error> {
        let instance = &mut self.instance;
        let release = instance.current_release();
        Ok(match action {
            Action::Call { entry, args } => match instance.work(&entry, &args)? {
                Some(value) => ("Returned", value),
                None => ("Suspended", Value::Null),
            },
            Action::Inspect { id } => ("Inspected", instance.inspect(&id).map_err(Error::Failed)?),
            Action::Observe { field, limit } => (
                "Observed",
                instance
                    .observe_field(&field, limit)
                    .map_err(Error::Failed)?,
            ),
            Action::Frames { region } => (
                "Frames",
                instance.executable().frames(&region).map_err(Error::Failed)?,
            ),
            Action::Closures => ("Closures", json!(instance.closures().ids())),
            Action::ReleaseClosure { id } => {
                instance.closures().release(id)?;
                ("Released", Value::Null)
            }
            Action::Report => ("Report", json!(instance.executable().report())),
            Action::Prepare {
                change,
                migration,
                background,
            } => {
                self.pending = None;
                self.plan = None;
                let next = if change.is_array() {
                    release.edit(&change)
                } else {
                    let bound: Change = serde_json::from_value(change)
                        .map_err(|e| Error::Conflict(e.to_string()))?;
                    release.derive(&bound)
                }
                .map_err(Error::Conflict)?;
                let impact = release.impact(&next);
                if background {
                    self.pending = Some((instance.prepare_async(next, migration)?, impact.clone()));
                    return Ok(("Preparing", impact));
                }
                let plan = instance.prepare(next, migration)?;
                let result =
                    json!({"impact":impact,"report":plan.report(),"blockers":plan.blockers()});
                self.plan = Some(plan);
                ("Prepared", result)
            }
            Action::Ready => {
                let (worker, _) = self.pending.as_ref().ok_or(Error::Invalid)?;
                ("Ready", json!(worker.is_finished()))
            }
            Action::Finish => {
                let (worker, impact) = self.pending.take().ok_or(Error::Invalid)?;
                let plan = worker.finish()?;
                let result =
                    json!({"impact":impact,"report":plan.report(),"blockers":plan.blockers()});
                self.plan = Some(plan);
                ("Prepared", result)
            }
            Action::Preview => {
                let state = instance.preview(self.plan.as_mut().ok_or(Error::Invalid)?)?;
                (
                    "Previewed",
                    json!({"resources":state.resources, "entities":state.entities}),
                )
            }
            Action::Trial { name, replay } => {
                if name.is_empty() || self.trials.contains_key(&name) {
                    return Err(Error::Failed("试验名称为空或已经使用".into()));
                }
                let plan = self.plan.as_ref().ok_or(Error::Invalid)?;
                let trial = instance.trial_replay(plan, &replay)?;
                self.trials.insert(name, Branch { trial, replay });
                ("Started", json!(plan.report()))
            }
            Action::TrialCall { name, entry, args } => {
                let branch = self.trials.get_mut(&name).ok_or(Error::Invalid)?;
                match branch.trial.work(&entry, &args)? {
                    Some(value) => ("Returned", value),
                    None => ("Suspended", Value::Null),
                }
            }
            Action::TrialDrain { name } => {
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
                instance.adopt(self.plan.as_ref().ok_or(Error::Invalid)?)?;
                self.plan = None;
                ("Adopted", Value::Null)
            }
            Action::Drain => ("Drained", json!(instance.advance()?)),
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
        for (index, line) in input.lines().enumerate() {
            let line = line.map_err(|e| e.to_string())?;
            if line.trim().is_empty() {
                continue;
            }
            let before = self.instance.current_release().version().to_owned();
            let generation = self.instance.generation();
            let mut branch = None;
            let result = serde_json::from_str::<Action>(&line)
                .map_err(|e| Error::Failed(e.to_string()))
                .and_then(|action| {
                    branch = action.branch().map(str::to_owned);
                    self.execute(action)
                });
            let mut reply = match result {
                Ok((status, value)) => json!({"status":status,"result":value}),
                Err(error) => {
                    failures += 1;
                    let mut reply = json!({"status":describe(&error),"error":error.to_string()});
                    match error {
                        Error::Blocked(blockers) => reply["blockers"] = json!(blockers),
                        Error::Fault(fault) => {
                            reply["fault"] = json!({"kind":fault.kind,"site":fault.site,"segment":fault.segment,"frame":fault.frame})
                        }
                        _ => (),
                    }
                    reply
                }
            };
            if let Some(name) = branch {
                reply["trial"] = match self.trials.get_mut(&name) {
                    Some(Branch { trial, replay }) => json!({
                        "name":name, "version":trial.current_release().version(),
                        "generation":trial.generation(), "remaining":replay.remaining(),
                        "output":trial.take_output(),
                    }),
                    None => json!({"name":name,"closed":true}),
                };
            }
            reply["line"] = json!(index + 1);
            reply["start"] = json!({"version":before,"generation":generation});
            reply["version"] = json!(self.instance.current_release().version());
            reply["generation"] = json!(self.instance.generation());
            reply["output"] = json!(self.instance.take_output());
            reply["requests"] = json!(
                self.instance
                    .take_json_requests()
                    .map_err(|e| e.to_string())?
            );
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
        ("inspect", [] | [_]) => show(
            load()?
                .release()
                .inspect(rest.first().map_or("", String::as_str))?,
        )?,
        ("report", []) => show(json!(load()?.report()))?,
        ("republish", [new]) => {
            let app = load()?;
            app.republish(Path::new(new), &cache)?;
            show(json!({"version":app.release().version(),"dir":new}))?;
        }
        ("run", [] | [_]) | ("resume", [_] | [_, _]) => {
            let (instance, rest) = if command == "resume" {
                let saved = serde_json::from_str(&read(&rest[0])?).map_err(|e| e.to_string())?;
                (
                    Instance::restore(std::rc::Rc::new(load()?), saved),
                    &rest[1..],
                )
            } else {
                (Instance::new(load()?), rest)
            };
            let mut live = Live {
                instance: instance.map_err(|e| e.to_string())?,
                plan: None,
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
