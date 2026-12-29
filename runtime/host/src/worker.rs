//! 原生代码和会话含线程本地资源。在所有者线程创建、执行和释放。
//! 调用者线程只在一次同步调用内接收按值传来的外部请求。
use super::{Command, Error, Host, TypedHandler, Value};
use faux_exec::external::{Call, Signature};
use std::sync::{
    Arc,
    mpsc::{self, Receiver, Sender},
};
use std::thread::{self, JoinHandle};

type Response = Result<Value, Error>;
enum Event {
    External(
        String,
        Signature,
        Vec<Value>,
        Sender<Option<Result<Value, String>>>,
    ),
    Returned(Response),
}

pub struct Worker {
    calls: Option<Sender<(Command, bool)>>,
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
        let (calls, queue) = mpsc::channel::<(Command, bool)>();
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
                for (command, has_callback) in queue {
                    let handler = has_callback.then(|| {
                        let output = notify.clone();
                        let callback: TypedHandler<Value> = Arc::new(move |site, args| {
                            let (reply, receiver) = mpsc::channel();
                            let signature = Signature {
                                params: site.params.to_vec(),
                                result: site.result.to_owned(),
                            };
                            output
                                .send(Event::External(
                                    site.name.to_owned(),
                                    signature,
                                    args.to_vec(),
                                    reply,
                                ))
                                .ok()?;
                            receiver.recv().ok()?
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

    pub fn dispatch(&mut self, command: Command, handler: Option<TypedHandler<Value>>) -> Response {
        self.calls
            .as_ref()
            .ok_or_else(closed)?
            .send((command, handler.is_some()))
            .map_err(|_| closed())?;
        loop {
            match self.events.recv().map_err(|_| closed())? {
                Event::Returned(result) => return result,
                Event::External(entry, signature, args, reply) => {
                    let site = Call {
                        name: &entry,
                        params: &signature.params,
                        result: &signature.result,
                    };
                    let response = handler.as_ref().and_then(|callback| callback(site, &args));
                    reply.send(response).map_err(|_| closed())?;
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
