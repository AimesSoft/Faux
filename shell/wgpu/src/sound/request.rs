//! 从三种执行引擎的外部调用里挑出 `wgpu.sound` 的部分。

use super::Command;
use faux::code::{Float, Value};
use faux::vm::Request;
use faux_runtime::Value as Word;
use faux_vm::HostRequest;

/// 第一档解释器的请求。
pub fn from_requests(requests: &[Request]) -> Vec<Command> {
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
        .filter_map(|r| command(r.name.strip_prefix("wgpu.sound.")?, &r.args, float, int))
        .collect()
}

/// 字节码虚拟机与原生代码的请求。
pub fn from_host_requests(requests: &[HostRequest]) -> Vec<Command> {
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
        .filter_map(|r| command(r.call.strip_prefix("wgpu.sound::")?, &r.args, float, int))
        .collect()
}

fn command<V>(name: &str, args: &[V], f: impl Fn(&V) -> f32, i: impl Fn(&V) -> i32) -> Option<Command> {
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
        ("master", [loud]) => Command::Master(f(loud)),
        _ => return None,
    })
}
