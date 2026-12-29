//! std.io 的操作表归一个活实例。工作线程只持有回复槽的弱引用。
//! 领取和本地取消随调用段提交。已发出的操作不会回滚，工作线程仍可写入到达的结果。
use super::{Reply, Request};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex},
};

struct Slot<L> {
    _lease: L,
    reply: Option<Arc<Reply>>,
}

struct State<L> {
    next: i64,
    slots: BTreeMap<i64, Slot<L>>,
    // 已向当前段交付。提交前保留原槽，故障时无需重发请求，也不会错过并发完成。
    claimed: BTreeSet<i64>,
}

pub struct Service<L> {
    state: Arc<Mutex<State<L>>>,
    hold: Box<dyn Fn(String) -> L + Send + Sync>,
}

fn request(name: &str, args: &[Value]) -> Result<Request, String> {
    fn bytes(data: &Value) -> Result<Vec<u8>, String> {
        serde_json::from_value(data.clone()).map_err(|_| "字节值应在 0 到 255 之间".into())
    }
    Ok(match (name, args) {
        ("read_file", [Value::String(path)]) => Request::Read { path: path.into() },
        ("write_file", [Value::String(path), data]) => Request::Write {
            path: path.into(),
            data: bytes(data)?,
        },
        ("tcp_exchange", [Value::String(socket), data, timeout]) => {
            let timeout_ms = timeout
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .filter(|n| *n > 0)
                .ok_or("超时应为正毫秒数")?;
            Request::Exchange {
                peer: socket.parse().map_err(|_| "需要 IP 地址和端口号")?,
                data: bytes(data)?,
                timeout_ms,
            }
        }
        ("unix_millis", []) => Request::Clock,
        _ => return Err("没有匹配的 I/O 请求".into()),
    })
}

impl<L: Send + 'static> Service<L> {
    pub fn new(last: i64, hold: impl Fn(String) -> L + Send + Sync + 'static) -> Self {
        Self {
            state: Arc::new(Mutex::new(State {
                next: last,
                slots: BTreeMap::new(),
                claimed: BTreeSet::new(),
            })),
            hold: Box::new(hold),
        }
    }

    pub fn last_id(&self) -> i64 {
        self.state.lock().unwrap().next
    }

    fn submit(&self, name: &str, request: Request) -> Result<i64, String> {
        let mut state = self.state.lock().unwrap();
        let id = state.next.checked_add(1).ok_or("I/O 操作号耗尽")?;
        let weak = Arc::downgrade(&self.state);
        let lease = (self.hold)(format!("std.io::{name} #{id}"));
        request
            .submit(id as u64, move |operation, reply| {
                if let Some(state) = weak.upgrade()
                    && let Some(slot) = state.lock().unwrap().slots.get_mut(&(operation as i64))
                {
                    slot.reply = Some(Arc::new(reply));
                }
            })
            .map_err(|error| error.to_string())?;
        state.next = id;
        state.slots.insert(
            id,
            Slot {
                _lease: lease,
                reply: None,
            },
        );
        Ok(id)
    }

    fn settle(&self, id: i64, cancel: bool, staged: bool) -> Value {
        let mut state = self.state.lock().unwrap();
        let Some(slot) = state
            .slots
            .get(&id)
            .filter(|_| !state.claimed.contains(&id))
        else {
            return json!({"Unknown":id});
        };
        if !cancel && slot.reply.is_none() {
            return json!({"Pending": id});
        }
        let reply = slot.reply.clone();
        if staged {
            state.claimed.insert(id);
        } else {
            state.slots.remove(&id);
        }
        drop(state);
        match reply {
            None => json!({"Cancelled":id}),
            Some(reply) if reply.error.is_empty() => json!({"Ok":reply.data}),
            Some(reply) => json!({"Error":reply.error}),
        }
    }

    /// 串行执行器在托管段的提交结果确定后、处理该段的换版申请前调用一次。
    pub fn finish_segment(&self, committed: bool) {
        let mut state = self.state.lock().unwrap();
        let claimed = std::mem::take(&mut state.claimed);
        if committed {
            for id in claimed {
                state.slots.remove(&id);
            }
        }
    }

    pub fn invoke_in_segment(&self, entry: &str, args: &[Value]) -> Option<Result<Value, String>> {
        self.invoke_with(entry, args, true)
    }

    /// 单独执行一项宿主操作，立即领取结果。
    pub fn invoke(&self, entry: &str, args: &[Value]) -> Option<Result<Value, String>> {
        self.invoke_with(entry, args, false)
    }

    fn invoke_with(
        &self,
        entry: &str,
        args: &[Value],
        staged: bool,
    ) -> Option<Result<Value, String>> {
        let name = entry.strip_prefix("std.io::")?;
        Some(Ok(match (name, args) {
            ("pending_io", []) => {
                let state = self.state.lock().unwrap();
                json!(
                    state
                        .slots
                        .keys()
                        .filter(|id| !state.claimed.contains(id))
                        .collect::<Vec<_>>()
                )
            }
            ("poll_io" | "cancel_io", [id]) if id.is_i64() => {
                self.settle(id.as_i64().unwrap(), name == "cancel_io", staged)
            }
            ("read_file" | "write_file" | "tcp_exchange" | "unix_millis", args) => {
                match request(name, args).and_then(|request| self.submit(name, request)) {
                    Ok(id) => json!({"Ok":id}),
                    Err(error) => json!({"Error":error}),
                }
            }
            _ => return None,
        }))
    }
}
