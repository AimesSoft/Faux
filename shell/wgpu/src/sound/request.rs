//! 从三种执行引擎的外部调用里挑出 `wgpu.sound` 的部分。

use super::{Bank, Command};
use faux::code::{Float, Value};
use faux::vm::Request;
use faux_runtime::Value as Word;
use faux_vm::HostRequest;

/// 第一档解释器的请求。
pub fn from_requests(requests: &[Request]) -> Vec<Command> {
    interp_commands(requests, &Bank::default())
}

pub(crate) fn interp_commands(requests: &[Request], bank: &Bank) -> Vec<Command> {
    let float = |v: &Value| match v {
        Value::Float(Float(x)) => *x as f32,
        _ => f32::NAN,
    };
    let int = |v: &Value| match v {
        Value::Int(x) => *x as i32,
        _ => -1,
    };
    requests
        .iter()
        .filter_map(|r| command(r.name.strip_prefix("wgpu.sound.")?, &r.args, float, int, |v| match v { Value::Text(path) => bank.get(path), _ => None }))
        .collect()
}

/// 字节码虚拟机与原生代码的请求。
pub fn from_host_requests(requests: &[HostRequest]) -> Vec<Command> {
    tier2_commands(requests, &Bank::default())
}

pub(crate) fn tier2_commands(requests: &[HostRequest], bank: &Bank) -> Vec<Command> {
    let float = |v: &Word| match v {
        Word::Word(bits) => f32::from_bits(*bits as u32),
        _ => f32::NAN,
    };
    let int = |v: &Word| match v {
        Word::Word(bits) => *bits as i32,
        _ => -1,
    };
    requests
        .iter()
        .filter_map(|r| command(r.call.strip_prefix("wgpu.sound::")?, &r.args, float, int, |v| match v { Word::Text(path) => bank.get(path), _ => None }))
        .collect()
}

fn command<V>(name: &str, args: &[V], f: impl Fn(&V) -> f32, i: impl Fn(&V) -> i32, sample: impl Fn(&V) -> Option<std::sync::Arc<super::Sample>>) -> Option<Command> {
    Some(match (name, args) {
        ("note", [pitch, loud, seconds, voice, pan, delay]) => Command::Note {
            pitch: f(pitch),
            loud: f(loud),
            seconds: f(seconds),
            voice: i(voice),
            pan: f(pan),
            delay: f(delay),
        },
        ("drone", [slot, pitch, loud, voice, bright]) => {
            Command::Drone { slot: i(slot), pitch: f(pitch), loud: f(loud), voice: i(voice), bright: f(bright) }
        }
        ("room", [size, echo, damp]) => Command::Room { size: f(size), echo: f(echo), damp: f(damp) },
        ("play_sample", [path, slot, loud, rate, pan]) => Command::Play {
            sample: sample(path)?, slot: i(slot), loud: f(loud), rate: f(rate), pan: f(pan),
        },
        ("stop_sample", [slot]) => Command::Stop(i(slot)),
        ("master", [loud]) => Command::Master(f(loud)),
        _ => return None,
    })
}
