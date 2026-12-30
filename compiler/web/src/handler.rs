//! 给浏览器用的入口。页面把一条 JSON 请求交进来，拿回一条 JSON 回复：
//!
//! - `{"op":"load","files":[{"path","text","mod"}],"setup":"模块.函数"}`：编译装载，setup 可省略
//! - `{"op":"call","entry":"模块::函数","args":[…]}`：直接调用同步函数，返回 `{"result":…}`
//! - `{"op":"step","frames":n,"inputs":[{"type":"Command","value":…}]}`：推进，输入在第一帧送入
//! - `{"op":"retry"}`：原样重试出故障的那一帧
//! - `{"op":"snapshot"}`
//!
//! 请求失败时回 `{"errors":[…]}`。除 call 外各操作成功时返回当前快照。

use faux::run::{Json, Session, quote};
use faux::{SourceFile, build};
use std::cell::RefCell;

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
                let Some(Json::List(files)) = request.get("files") else {
                    return errors(&["缺少 files".into()]);
                };
                let mut sources = Vec::with_capacity(files.len());
                for file in files {
                    let Json::Object(file) = file else {
                        return errors(&["files 中每项都应是源文件对象".into()]);
                    };
                    let Some(Json::Text(source)) = file.get("text") else {
                        return errors(&["源文件缺少文本".into()]);
                    };
                    sources.push(SourceFile {
                        path: text(file.get("path")),
                        text: source.clone(),
                        is_mod: matches!(file.get("mod"), Some(Json::Bool(true))),
                    });
                }
                let built = match build(&faux::library::complete(sources)) {
                    Ok(built) => built,
                    Err(messages) => return errors(&messages),
                };
                let mut session = match Session::new(built.code, &[]) {
                    Ok(session) => session,
                    Err(record) => {
                        return errors(&[format!(
                            "装载时出了故障：{}（{}:{}）",
                            record.message, record.file, record.line
                        )]);
                    }
                };
                let setup = text(request.get("setup"));
                if !setup.is_empty()
                    && let Err(record) = session.call(&setup, vec![])
                {
                    return errors(&[format!(
                        "开局时出了故障：{}（{}:{}）",
                        record.message, record.file, record.line
                    )]);
                }
                *slot = Some(session);
            }
            "call" => {
                let Some(session) = slot else {
                    return errors(&["还没有装载".into()]);
                };
                if session.fault().is_some() {
                    return errors(&["一次推进失败，请先重试或重新装载".into()]);
                }
                let Some(Json::Text(entry)) = request.get("entry") else {
                    return errors(&["缺少 entry".into()]);
                };
                let args = match request.get("args") {
                    Some(Json::List(items)) => items.as_slice(),
                    None => &[],
                    _ => return errors(&["args 应当是 JSON 数组".into()]),
                };
                return match session.call_json(entry, args) {
                    Ok(value) => format!("{{\"result\":{}}}", session.value_json(&value)),
                    Err(record) => format!(
                        "{{\"errors\":[{}],\"fault\":{}}}",
                        quote(&record.message),
                        record.json()
                    ),
                };
            }
            "step" => {
                let Some(session) = slot else {
                    return errors(&["还没有装载".into()]);
                };
                let mut inputs = vec![];
                if let Some(Json::List(items)) = request.get("inputs") {
                    for item in items {
                        let decoded = match item {
                            Json::Object(item) => match (item.get("type"), item.get("value")) {
                                (Some(Json::Text(ty)), Some(value)) => {
                                    session.input_json(ty, value)
                                }
                                _ => Err("输入应当带有类型和值".into()),
                            },
                            _ => Err("输入应当是一个 JSON 对象".into()),
                        };
                        match decoded {
                            Ok(value) => inputs.push(value),
                            Err(message) => {
                                session.log.push(format!("没有收下一条输入：{message}"))
                            }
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
