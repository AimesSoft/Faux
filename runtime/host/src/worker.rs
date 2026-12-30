//! 原生代码和会话含线程本地资源。在所有者线程创建、执行和释放。
//! 调用者线程只在一次同步调用内接收按值传来的外部请求。
use super::{Command, Error, Host, TypedHandler, Value, ffi::Failure};
use serde::Serialize;
use serde_json::json;
use std::sync::{
    Arc,
    mpsc::{self, Receiver, Sender},
};
use std::thread::{self, JoinHandle};

type Response = Result<Value, Failure>;
// 在会话线程借用实参生成最终消息。C 回调和它的上下文留在发起调用的线程。
#[derive(Serialize)]
struct Request<'a> {
    args: &'a [Value],
    entry: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    layout: Option<Layout<'a>>,
}

#[derive(Serialize)]
struct Layout<'a> {
    params: &'a [String],
    result: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    schema: Option<&'a str>,
}

#[derive(Clone, Copy)]
pub enum Format {
    Plain,
    Typed,
}

enum Event {
    External(Vec<u8>, Sender<Result<Value, String>>),
    Returned(Response),
}

pub struct Worker {
    calls: Option<Sender<(Command, Option<Format>)>>,
    events: Receiver<Event>,
    thread: Option<JoinHandle<()>>,
}

fn closed() -> Error {
    Error::Failed("执行线程已停止".into())
}

fn diagnostic(host: &Host, trial: Option<u64>, error: Error) -> Failure {
    if !matches!(error, Error::Fault(_)) {
        return error.into();
    }
    // 故障段不提交换版请求。线程尚未接收下一条命令，此时可以按发生故障的
    // 实例查当前发布物，包括已经在分支内自行换版的工作。
    let (release, generation) = match trial {
        Some(id) => host.trials[&id].publication(),
        None => (&host.release, host.instance.generation()),
    };
    let mut info = super::with_revision(release, error.diagnostic_at(release));
    info["version"] = json!(release.version());
    info["generation"] = json!(generation);
    Failure::Runtime(error, info)
}

impl Worker {
    pub(super) fn spawn(
        start: impl FnOnce() -> Result<Host, Error> + Send + 'static,
    ) -> Result<(Self, Value), Failure> {
        let (calls, queue) = mpsc::channel::<(Command, Option<Format>)>();
        let (notify, events) = mpsc::channel::<Event>();
        let thread = thread::Builder::new()
            .name("faux-host".into())
            .spawn(move || {
                let mut host = match start() {
                    Ok(host) => host,
                    Err(error) => {
                        let _ = notify.send(Event::Returned(Err(error.into())));
                        return;
                    }
                };
                if notify.send(Event::Returned(Ok(host.status()))).is_err() {
                    return;
                }
                for (command, format) in queue {
                    let handler = format.map(|format| {
                        let output = notify.clone();
                        let layouts = host.layouts.clone();
                        let callback: TypedHandler<Value> = Arc::new(move |site, args| {
                            let request = Request {
                                args,
                                entry: site.name,
                                layout: matches!(format, Format::Typed).then(|| Layout {
                                    params: site.params,
                                    result: site.result,
                                    schema: layouts.schema(site.name, site.params, site.result),
                                }),
                            };
                            let bytes = match serde_json::to_vec(&request) {
                                Ok(bytes) => bytes,
                                Err(err) => return Some(Err(err.to_string())),
                            };
                            let (reply, receiver) = mpsc::channel();
                            if output.send(Event::External(bytes, reply)).is_err() {
                                return Some(Err("调用者已退出".into()));
                            }
                            Some(
                                receiver
                                    .recv()
                                    .unwrap_or_else(|_| Err("调用者已退出".into())),
                            )
                        });
                        callback
                    });
                    let trial = match &command {
                        Command::TrialWork { id, .. } | Command::TrialDrain { id } => Some(*id),
                        _ => None,
                    };
                    let result = host
                        .dispatch_typed(command, handler)
                        .map_err(|error| diagnostic(&host, trial, error));
                    if notify.send(Event::Returned(result)).is_err() {
                        break;
                    }
                }
            })
            .map_err(|e| Error::Unavailable(e.to_string()))?;
        let worker = Self {
            calls: Some(calls),
            events,
            thread: Some(thread),
        };
        let Event::Returned(info) = worker.events.recv().map_err(|_| closed())? else {
            return Err(closed().into());
        };
        Ok((worker, info?))
    }

    pub(super) fn dispatch(
        &mut self,
        command: Command,
        format: Option<Format>,
        callback: impl Fn(&[u8]) -> Result<Value, String>,
    ) -> Response {
        self.calls
            .as_ref()
            .ok_or_else(closed)?
            .send((command, format))
            .map_err(|_| closed())?;
        loop {
            match self.events.recv().map_err(|_| closed())? {
                Event::Returned(result) => return result,
                Event::External(bytes, reply) => {
                    reply.send(callback(&bytes)).map_err(|_| closed())?;
                }
            }
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        drop(self.calls.take());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
#[test]
fn typed_callback_and_outbox_report_the_same_published_layout_as_inspection() {
    use faux_pipeline::release::Release;
    use serde_json::json;
    let release = Release::compile(&[faux::SourceFile {
        path: "messages.fox".into(),
        is_mod: false,
        text: "module messages : sim
enum State { Draft, Final }
extern fn deliver(s:State)
fn send(s:State) { deliver(s) }"
            .into(),
    }])
    .unwrap();
    let layout = release.inspect("messages::deliver").unwrap()["externalLayouts"][0].clone();
    assert!(layout["schema"].is_string());
    let (mut worker, _) = Worker::spawn(move || Host::open(release)).unwrap();
    let send = || Command::Invoke {
        entry: "messages::send".into(),
        args: vec![json!({"$tag":1})],
    };
    worker
        .dispatch(send(), Some(Format::Typed), |bytes| {
            let item: Value = serde_json::from_slice(bytes).unwrap();
            assert_eq!(item["layout"], layout);
            Ok(json!({}))
        })
        .unwrap();
    worker.dispatch(send(), None, |_| unreachable!()).unwrap();
    let messages = worker
        .dispatch(Command::TypedRequests, None, |_| unreachable!())
        .unwrap();
    assert_eq!(messages[0]["layout"], layout);
}

#[cfg(test)]
#[test]
fn resuming_a_faulting_trial_uses_the_revision_it_adopted_inside_the_branch() {
    use faux_pipeline::release::Release;

    let base = Release::compile_project(&[faux::SourceFile {
        path: "service.fox".into(),
        is_mod: false,
        text: "module service : sim
use std.program.*
var total:i32 = 0
fn edit(change:Text)->i64 { request_adoption(change) }
fn divide(n:i32)->i32 { 4/n }
task delayed(n:i32) { yield; total = divide(n) }"
            .into(),
    }])
    .unwrap();
    let edit = |release: &Release, value| {
        release
            .change(&json!([{"revise":"service::divide","body":format!("{{ {value}/n }}")}]))
            .unwrap()
    };
    let initial = edit(&base, 20);
    let candidate = base.derive(&initial).unwrap();
    let change = edit(&candidate, 347);
    let updated = candidate.derive(&change).unwrap();
    let verify = |mut worker: Worker| {
        let mut run = |cmd| worker.dispatch(cmd, None, |_| unreachable!());
        let id = run(Command::Trial {
            generation: 0,
            change: initial.clone(),
            migration: Default::default(),
            replay: Default::default(),
        })
        .unwrap()
        .as_u64()
        .unwrap();
        run(Command::TrialWork {
            id,
            entry: "service::edit".into(),
            args: vec![json!(serde_json::to_string(&change).unwrap())],
        })
        .unwrap();
        let suspended = run(Command::TrialWork {
            id,
            entry: "service::delayed".into(),
            args: vec![json!(0)],
        })
        .unwrap();
        assert_eq!(suspended["status"], "Suspended");
        let Failure::Runtime(Error::Fault(_), info) = run(Command::TrialDrain { id }).unwrap_err()
        else {
            panic!("分支恢复后应报告除零故障");
        };
        assert_eq!(info["generation"], 1);
        assert_eq!(info["version"], updated.version());
        assert_eq!(info["projectRevision"], updated.project_revision().unwrap());
        let place = &info["fault"]["projectSource"];
        assert_eq!(place["path"], "service.fox");
        let range: std::ops::Range<usize> = serde_json::from_value(place["range"].clone()).unwrap();
        let files = updated.project_files().unwrap();
        let source = files.iter().find(|f| f.path == "service.fox").unwrap();
        assert_eq!(&source.text[range], "347/n");
        assert_eq!(run(Command::Status).unwrap()["version"], base.version());
    };
    let first = base.clone();
    verify(Worker::spawn(move || Host::open(first)).unwrap().0);
    #[cfg(feature = "native")]
    {
        use faux_native::delivery::{Executable, Profile};
        let cache = std::env::temp_dir().join(format!("trial-fault-{}", std::process::id()));
        for profile in [Profile::Interpreter, Profile::Jit] {
            let first = base.clone();
            let dir = cache.clone();
            let (worker, _) = Worker::spawn(move || {
                let app = Executable::build_program(first, Default::default(), &dir, profile)
                    .map_err(Error::Unavailable)?;
                Host::native(app)
            })
            .unwrap();
            verify(worker);
        }
        std::fs::remove_dir_all(cache).unwrap();
    }
}
