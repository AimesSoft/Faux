//! 两个独立会话间的内存频道。发送只处理已提交的请求。
use crate::protocol::HostInput;
use faux::code::Value;
use faux_runtime::Value as Raw;
use std::{
    cell::RefCell,
    collections::{BTreeSet, VecDeque},
    sync::{Arc, Mutex, Weak},
};

pub const MAX_BYTES: usize = 65536;
const LIMIT: usize = 256;

#[derive(Clone, Debug, PartialEq)]
pub struct ChannelEvent {
    pub peer: i32,
    pub channel: i32,
    pub sequence: i64,
    pub status: i32,
    pub data: Vec<u8>,
}

impl ChannelEvent {
    pub(crate) fn json(&self) -> Result<serde_json::Value, String> {
        if self.data.len() > MAX_BYTES {
            return Err("频道载荷超限".into());
        }
        Ok(
            serde_json::json!({"peer":self.peer, "channel":self.channel, "sequence":self.sequence,
            "status":self.status,"data":self.data}),
        )
    }
}

#[derive(Default)]
struct Inbox {
    next: i64,
    queue: VecDeque<ChannelEvent>,
}

impl Inbox {
    fn push(&mut self, peer: i32, channel: i32, status: i32, data: Vec<u8>) -> bool {
        // 一个额外的控制槽用于报告队列已满或断开。
        if self.queue.len() >= LIMIT + usize::from(status != 0) {
            return false;
        }
        self.next += 1;
        self.queue.push_back(ChannelEvent {
            peer,
            channel,
            sequence: self.next,
            status,
            data,
        });
        true
    }
}

pub struct Port {
    id: i32,
    peer: i32,
    channels: Arc<BTreeSet<i32>>,
    inbox: Arc<Mutex<Inbox>>,
    out: Weak<Mutex<Inbox>>,
    pending: usize,
}

impl Port {
    pub fn pair(a: i32, b: i32, channels: impl IntoIterator<Item = i32>) -> (Self, Self) {
        let channels = Arc::new(channels.into_iter().collect::<BTreeSet<_>>());
        let left = Arc::new(Mutex::new(Inbox::default()));
        let right = Arc::new(Mutex::new(Inbox::default()));
        let port = |id, peer, inbox, out| Self {
            id,
            peer,
            channels: channels.clone(),
            inbox,
            out,
            pending: 0,
        };
        (
            port(a, b, left.clone(), Arc::downgrade(&right)),
            port(b, a, right, Arc::downgrade(&left)),
        )
    }

    pub(crate) fn revoke(&mut self, channel: i32) -> bool {
        Arc::make_mut(&mut self.channels).remove(&channel)
    }

    pub(crate) fn inputs(&mut self) -> Vec<HostInput> {
        let inbox = self.inbox.lock().unwrap();
        self.pending = inbox.queue.len();
        inbox
            .queue
            .iter()
            .cloned()
            .map(HostInput::Channel)
            .collect()
    }

    pub(crate) fn acknowledge(&mut self) {
        self.inbox.lock().unwrap().queue.drain(..self.pending);
        self.pending = 0;
    }

    fn send(&self, ticket: &str, len: usize, payload: impl FnOnce() -> Option<Vec<u8>>) {
        let Some((peer, channel)) = ticket
            .split_once('/')
            .and_then(|(p, c)| Some((p.parse::<i32>().ok()?, c.parse::<i32>().ok()?)))
        else {
            return;
        };
        let status = if peer != self.peer || !self.channels.contains(&channel) {
            2
        } else if len > MAX_BYTES {
            1
        } else if let Some(out) = self.out.upgrade() {
            let Some(data) = payload() else { return };
            if out.lock().unwrap().push(self.id, channel, 0, data) {
                return;
            }
            3
        } else {
            4
        };
        self.inbox
            .lock()
            .unwrap()
            .push(peer, channel, status, vec![]);
    }

    pub(crate) fn interp(&self, requests: &[faux::vm::Request]) {
        for r in requests {
            if let ("std.channel.send_message", [Value::Text(ticket), Value::Array(_, bytes)]) =
                (r.name.as_str(), r.args.as_slice())
            {
                self.send(ticket, bytes.len(), || {
                    bytes
                        .iter()
                        .map(|(_, v)| match v {
                            Value::Int(x) => u8::try_from(*x).ok(),
                            _ => None,
                        })
                        .collect()
                });
            }
        }
    }

    pub(crate) fn tier2(&self, requests: &[faux_vm::HostRequest]) {
        for r in requests {
            if let ("std.channel::send_message", [Raw::Text(ticket), Raw::Array(bytes)]) =
                (r.call.as_str(), r.args.as_slice())
            {
                self.send(ticket, bytes.len(), || {
                    bytes
                        .iter()
                        .map(|v| match v {
                            Raw::Word(x) => u8::try_from(*x).ok(),
                            _ => None,
                        })
                        .collect()
                });
            }
        }
    }
}

impl Drop for Port {
    fn drop(&mut self) {
        if let Some(out) = self.out.upgrade() {
            out.lock().unwrap().push(self.id, -1, 4, vec![]);
        }
    }
}

type Grant = (i32, Arc<BTreeSet<i32>>);
thread_local! { static ACTIVE:RefCell<Option<Grant>> = const { RefCell::new(None) }; }

pub(crate) struct Scope(Option<Grant>);
impl Scope {
    pub fn enter(port: Option<&Port>) -> Self {
        let grant = port
            .filter(|p| p.out.strong_count() != 0)
            .map(|p| (p.peer, p.channels.clone()));
        Self(ACTIVE.with(|cell| cell.replace(grant)))
    }
}
impl Drop for Scope {
    fn drop(&mut self) {
        ACTIVE.with(|cell| cell.replace(self.0.take()));
    }
}

fn available(peer: i32, channel: i32) -> bool {
    ACTIVE.with(|cell| {
        cell.borrow()
            .as_ref()
            .is_some_and(|(id, enabled)| *id == peer && enabled.contains(&channel))
    })
}

pub(crate) fn interp_available(args: &[Value]) -> Option<Value> {
    let [Value::Int(p), Value::Int(c)] = args else {
        return None;
    };
    Some(Value::Bool(available(*p as i32, *c as i32)))
}
pub(crate) fn interp_ticket(args: &[Value]) -> Option<Value> {
    let [Value::Int(p), Value::Int(c)] = args else {
        return None;
    };
    Some(Value::Text(format!("{p}/{c}")))
}
pub(crate) fn tier2(name: &str, args: &[Raw]) -> Option<Result<Raw, String>> {
    let [Raw::Word(p), Raw::Word(c)] = args else {
        return None;
    };
    let (p, c) = (*p as i32, *c as i32);
    Some(Ok(match name {
        "std.channel::channel_available" => Raw::Word(available(p, c) as u64),
        "std.channel::channel_ticket" => Raw::Text(format!("{p}/{c}")),
        _ => return None,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_and_disconnection_are_ordered_inputs() {
        let (mut a, b) = Port::pair(1, 2, [7]);
        a.send("2/7", MAX_BYTES + 1, || {
            panic!("oversized payload was copied")
        });
        a.send("2/9", 0, || panic!("channel not granted"));
        for _ in 0..=LIMIT {
            a.send("2/7", 0, || Some(vec![]));
        }
        assert_eq!(b.inbox.lock().unwrap().queue.len(), LIMIT);
        drop(b);
        let seen: Vec<_> = a
            .inputs()
            .into_iter()
            .map(|e| match e {
                HostInput::Channel(e) => (e.sequence, e.status),
                _ => unreachable!(),
            })
            .collect();
        assert_eq!(seen, [(1, 1), (2, 2), (3, 3), (4, 4)]);
        a.acknowledge();
        assert!(a.inputs().is_empty());
    }
}
