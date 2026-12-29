//! 原生代码和会话含线程本地资源。在所有者线程创建、执行和释放。
//! 调用者线程只在一次同步调用内接收按值传来的外部请求。
use super::{Command, Error, Host, TypedHandler, Value};
use serde::Serialize;
use std::sync::{
    Arc,
    mpsc::{self, Receiver, Sender},
};
use std::thread::{self, JoinHandle};

type Response = Result<Value, Error>;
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

impl Worker {
    pub fn spawn(
        start: impl FnOnce() -> Result<Host, Error> + Send + 'static,
    ) -> Result<(Self, Value), Error> {
        let (calls, queue) = mpsc::channel::<(Command, Option<Format>)>();
        let (notify, events) = mpsc::channel::<Event>();
        let thread = thread::Builder::new()
            .name("faux-host".into())
            .spawn(move || {
                let mut host = match start() {
                    Ok(host) => host,
                    Err(error) => {
                        let _ = notify.send(Event::Returned(Err(error)));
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
                    let result = host.dispatch_typed(command, handler);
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
            return Err(closed());
        };
        Ok((worker, info?))
    }

    pub fn dispatch(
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
        path: "messages.fx".into(),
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
