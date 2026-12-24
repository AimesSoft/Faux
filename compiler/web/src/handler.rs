//! 给浏览器用的入口。页面把一条 JSON 请求交进来，拿回一条 JSON 回复：
//!
//! - `{"op":"load","files":[{"path","text","mod"}],"setup":"模块.函数"}`：编译并开一局
//! - `{"op":"step","frames":n,"inputs":[{"type":"Command","value":…}]}`：推进，输入在第一帧送入
//! - `{"op":"retry"}`：原样重试出故障的那一帧
//! - `{"op":"snapshot"}`
//!
//! 除了 `load` 失败时回 `{"errors":[…]}`，其余都回当前的快照。

use faux::run::{Json, Session, quote};
use faux::{SourceFile, build};
use std::cell::RefCell;

#[path = "tidegarden.rs"]
mod tidegarden;

thread_local! {
    static SESSION: RefCell<Option<Session>> = const { RefCell::new(None) };
}

fn errors(messages: &[String]) -> String {
    let quoted: Vec<String> = messages.iter().map(|message| quote(message)).collect();
    format!("{{\"errors\":[{}]}}", quoted.join(","))
}

pub fn handle(request: &str) -> String {
    let request = match Json::parse(request) {
        Ok(Json::Object(request)) => request,
        _ => return errors(&["请求应当是一个 JSON 对象".into()]),
    };
    let text = |json: Option<&Json>| match json {
        Some(Json::Text(text)) => text.clone(),
        _ => String::new(),
    };
    SESSION.with_borrow_mut(|slot| {
        match text(request.get("op")).as_str() {
            "load" => {
                let Some(Json::List(files)) = request.get("files") else { return errors(&["缺少 files".into()]) };
                let sources: Vec<SourceFile> = files
                    .iter()
                    .filter_map(|file| match file {
                        Json::Object(file) => Some(SourceFile {
                            path: text(file.get("path")),
                            text: text(file.get("text")),
                            is_mod: matches!(file.get("mod"), Some(Json::Bool(true))),
                        }),
                        _ => None,
                    })
                    .collect();
                let built = match build(&faux::library::complete(sources)) {
                    Ok(built) => built,
                    Err(messages) => return errors(&messages),
                };
                let mut session = match Session::new(built.code, tidegarden::NATIVES) {
                    Ok(session) => session,
                    Err(record) => return errors(&[format!("装载时出了故障：{}（{}:{}）", record.message, record.file, record.line)]),
                };
                let setup = text(request.get("setup"));
                if !setup.is_empty()
                    && let Err(record) = session.call(&setup, vec![])
                {
                    return errors(&[format!("开局时出了故障：{}（{}:{}）", record.message, record.file, record.line)]);
                }
                *slot = Some(session);
            }
            "step" => {
                let Some(session) = slot else { return errors(&["还没有装载".into()]) };
                let mut inputs = vec![];
                if let Some(Json::List(items)) = request.get("inputs") {
                    for item in items {
                        let decoded = match item {
                            Json::Object(item) => match (item.get("type"), item.get("value")) {
                                (Some(Json::Text(ty)), Some(value)) => session.input_json(ty, value),
                                _ => Err("输入应当带有类型和值".into()),
                            },
                            _ => Err("输入应当是一个 JSON 对象".into()),
                        };
                        match decoded {
                            Ok(value) => inputs.push(value),
                            Err(message) => session.log.push(format!("没有收下一条输入：{message}")),
                        }
                    }
                }
                let frames = match request.get("frames") {
                    Some(Json::Number(frames)) => match frames.parse() {
                        Ok(frames) => frames,
                        Err(_) => return errors(&["frames 应当是非负整数".into()]),
                    },
                    _ => 1,
                };
                for _ in 0..frames {
                    if !session.step(std::mem::take(&mut inputs)) {
                        break;
                    }
                }
            }
            "retry" => {
                if let Some(session) = slot {
                    session.retry();
                }
            }
            _ => {}
        }
        match slot {
            Some(session) => session.snapshot(),
            None => errors(&["还没有装载".into()]),
        }
    })
}
