pub(crate) const MODS: &[&str] = &[
    "bias",
    "boost",
    "derive",
    "monitor",
    "normalize",
    "ratio",
    "redirect",
    "source",
];

use crate::engine::{Game, Module, Paths};
use serde_json::{Value, json};
use std::{
    ffi::{CStr, CString, c_char},
    sync::mpsc::{self, Sender},
    thread,
    time::Instant,
};

type Reply = Result<Value, String>;

struct Request {
    paths: Paths,
    message: Value,
    reply: Sender<Reply>,
}

fn play(game: &mut Game<'_>, message: &Value) -> Reply {
    match message["op"].as_str() {
        Some("save") if game.fault.is_none() => {
            game.save(message["slot"].as_str().ok_or("需要存档槽名")?)?;
        }
        Some("step") if game.fault.is_none() => {
            let mut inputs = vec![];
            for item in message["inputs"].as_array().into_iter().flatten() {
                match game.command(item) {
                    Ok(event) => inputs.push(event),
                    Err(error) => game.session.log.push(format!("没有收下一条输入：{error}")),
                }
            }
            let frames = message
                .get("frames")
                .map_or(Some(1), Value::as_u64)
                .ok_or("帧数无效")?;
            for _ in 0..frames {
                if game.advance(std::mem::take(&mut inputs))?.is_none() {
                    break;
                }
            }
        }
        Some("retry") => game.retry()?,
        _ => (),
    }
    game.snapshot()
}

// 同步桥把会话留在一个有足够栈空间的线程上；模块始终比借用它的会话长寿。
fn worker() -> Sender<Request> {
    let (send, recv) = mpsc::channel::<Request>();
    thread::Builder::new().stack_size(16 << 20).spawn(move || {
        let mut module;
        let mut game: Option<Game<'_>> = None;
        for Request { paths, message, reply } in recv {
            let result = match message["op"].as_str() {
                Some("benchmark") => crate::bench::run(&paths),
                #[cfg(any(target_os = "macos", target_abi = "sim"))]
                Some("verify") => crate::verify::run(&paths),
                Some("mods") => paths.extra_mods().map(|mods| json!(mods)),
                Some("load") => {
                    let start = Instant::now();
                    let enabled = serde_json::from_value::<Vec<String>>(message["enabled"].clone())
                        .map_err(|e| e.to_string());
                    match enabled.and_then(|mods| Module::load(&paths, &mods)) {
                        Err(error) => Err(error),
                        Ok(new) => {
                            drop(game);
                            module = new;
                            game = None;
                            match module.start() {
                                Err(error) => Err(error),
                                Ok(mut session) => {
                                    session.session.set_save_dir(Some(paths.data.join("Saves")));
                                    let ms = start.elapsed().as_secs_f64() * 1000.0;
                                    eprintln!("FAUX_LOAD {}", json!({"ms":ms, "mods":module.loaded.mods(),
                                        "select_ms":module.metrics["select_ms"], "prepare_ms":module.metrics["prepare_ms"],
                                        "bytecode_ms":module.metrics["bytecode_ms"],
                                        "cache_hit":module.metrics["cache_hit"]}));
                                    game = Some(session);
                                    game.as_ref().unwrap().snapshot().map(|mut state| {
                                        state["loadMs"] = json!(ms);
                                        state
                                    })
                                }
                            }
                        }
                    }
                }
                _ => game.as_mut().ok_or_else(|| "还没有装载".to_string())
                    .and_then(|game| play(game, &message)),
            };
            if reply.send(result).is_err() { break; }
        }
    }).expect("无法启动实例线程");
    send
}

thread_local! {
    static ENGINE: Sender<Request> = worker();
}

fn handle(paths: Paths, request: &str) -> Reply {
    let message = serde_json::from_str(request).map_err(|e| e.to_string())?;
    let (reply, response) = mpsc::channel();
    ENGINE
        .with(|engine| {
            engine.send(Request {
                paths,
                message,
                reply,
            })
        })
        .map_err(|_| "实例线程已退出")?;
    response.recv().map_err(|_| "实例线程已退出")?
}

/// # Safety
/// 所有参数须是有效的 UTF-8 C 字符串。一次会话的请求须来自同一线程。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn faux_apple_request(
    request: *const c_char,
    mods: *const c_char,
    data: *const c_char,
    cache: *const c_char,
) -> *mut c_char {
    let [request, mods, data, cache] =
        [request, mods, data, cache].map(|p| unsafe { CStr::from_ptr(p) }.to_str().unwrap());
    let paths = Paths {
        mods: mods.into(),
        data: data.into(),
        cache: cache.into(),
    };
    let result = handle(paths, request).unwrap_or_else(|error| json!({"errors":[error]}));
    CString::new(result.to_string()).unwrap().into_raw()
}

/// # Safety
/// 回复须由本库返回，且尚未释放。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn faux_apple_free(reply: *mut c_char) {
    drop(unsafe { CString::from_raw(reply) });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, path::Path};

    #[test]
    fn switch_save_and_load_an_unbundled_module() {
        let out = Path::new(env!("FAUX_STATIC")).parent().unwrap();
        let data = out.join(format!("test-{}", std::process::id()));
        let paths = || Paths {
            mods: out.join("Mods"),
            data: data.clone(),
            cache: data.join("Cache"),
        };
        let send = |request: Value| handle(paths(), &request.to_string()).unwrap();
        assert_eq!(send(json!({"op":"mods"})), json!([]));
        let base = send(json!({"op":"load","enabled":[]}));
        assert!(base["registries"]["Encodings"]["packed"].is_null());
        assert!(!paths().cache.exists());
        let modded = send(json!({"op":"load","enabled":["source","normalize","monitor"]}));
        assert_eq!(modded["registries"]["Encodings"]["packed"]["value"], 27);
        let frame =
            send(json!({"op":"step","inputs":[{"type":"Command","value":{"Save":["slot"]}}]}));
        assert_eq!(frame["frame"], 1);
        assert_eq!(frame["overlay"].as_array().unwrap().len(), 5);
        assert!(!data.join("Saves/slot.fauxsave.json").exists());
        assert!(frame["log"][0].as_str().unwrap().contains("请先排空"));
        let frame = send(json!({"op":"save","slot":"slot"}));
        assert_eq!(frame["frame"], 3);
        assert_eq!(frame["resources"]["worker"]["running"], true);
        assert_eq!(frame["overlay"].as_array().unwrap().len(), 5);
        assert!(frame["log"].as_array().unwrap().iter().any(|line|
            line.as_str().is_some_and(|text| text.contains("已存档到「slot」"))));
        assert!(
            data.join("Saves/slot.fauxsave.json").is_file(),
            "{}",
            frame["log"]
        );

        // 在无文本前端的接收端验证独立分发的变更及旧的单模块制品。
        let bytes = fs::read(out.join("late.change")).unwrap();
        let change = faux_pipeline::release::decode_document(&bytes).unwrap();
        let base = faux_pipeline::release::Release::decode(
            &fs::read_to_string(out.join("Static/base.release")).unwrap(),
        ).unwrap();
        let next = base.derive(&change).unwrap();
        let artifact = next.modules().last().unwrap();
        assert_eq!(artifact.pkg, "late");
        let legacy = data.join("Mods/late.json");
        fs::write(&legacy, serde_json::to_vec(artifact).unwrap()).unwrap();
        let start = send(json!({"op":"load","enabled":["late","boost"]}));
        assert_eq!(start["frame"], 0);
        assert_eq!(send(json!({"op":"step"}))["resources"]["proof"]["n"], 1);
        let path = data.join("Mods/late.change");
        let mut stale = serde_json::to_value(change).unwrap();
        stale["base"] = json!(next.version());
        fs::write(&path, serde_json::to_vec(&stale).unwrap()).unwrap();
        assert_eq!(send(json!({"op":"mods"})), json!(["late"]));
        let error = handle(paths(), r#"{"op":"load","enabled":["late","boost"]}"#).unwrap_err();
        assert!(error.contains("基础版本不符"), "{error}");
        assert_eq!(send(json!({"op":"step"}))["resources"]["proof"]["n"], 2);
        fs::remove_file(legacy).unwrap();
        fs::write(path, bytes).unwrap();
        assert_eq!(send(json!({"op":"mods"})), json!(["late"]));
        let start = send(json!({"op":"load","enabled":["late","boost"]}));
        assert_eq!(start["frame"], 0);
        assert_eq!(
            send(json!({"op":"step","frames":2}))["resources"]["proof"]["n"],
            2
        );
        let error = handle(paths(), r#"{"op":"save","slot":"blocked"}"#).unwrap_err();
        assert!(error.contains("未排空"));
        assert!(!data.join("Saves/blocked.fauxsave.json").exists());
        let state = send(json!({"op":"step"}));
        assert_eq!(state["resources"]["worker"]["running"], true);
        assert_eq!(state["resources"]["proof"]["n"], 4);
    }
}
