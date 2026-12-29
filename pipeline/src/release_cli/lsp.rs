//! 发布物的只读语言服务。每个请求固定一个版本，复用 CLI 和运行时的语义查询。
use super::open;
use serde_json::{Value, json};
use std::io::{self, BufRead, Write};

const COMMANDS: &[&str] = &[
    "faux.program",
    "faux.project",
    "faux.inspect",
    "faux.frames",
    "faux.preview",
];

fn error(code: i32, message: impl AsRef<str>) -> Value {
    json!({"code":code,"message":message.as_ref()})
}

fn execute(path: &str, params: &Value) -> Result<Value, Value> {
    let invalid = |msg: &str| error(-32602, msg);
    let command = params["command"]
        .as_str()
        .ok_or_else(|| invalid("缺少命令"))?;
    if !COMMANDS.contains(&command) {
        return Err(invalid("未知的发布物查询命令"));
    }
    let args = match params.get("arguments") {
        Some(Value::Array(items)) => items.as_slice(),
        None => &[],
        _ => return Err(invalid("arguments 应为数组")),
    };
    let release = open(path).map_err(|e| error(-32803, e))?;
    let version = release.version();
    let revision = release.project_revision();
    let mut identity = json!({"version":version});
    if let Some(source) = revision {
        identity["projectRevision"] = json!(source);
    }
    let failed = |msg: String| json!({"code":-32803,"message":msg,"data":identity});
    if command == "faux.program" && args.is_empty() {
        return release.inspect("").map_err(failed);
    }
    let [query] = args else {
        return Err(invalid("需要一个查询对象"));
    };
    let required = |key: &str| {
        query[key]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| invalid(&format!("需要非空字符串 {key}")))
    };
    if required("version")? != version || query["projectRevision"] != identity["projectRevision"] {
        return Err(json!({"code":-32801,"message":"程序版本或工程修订已变更","data":identity}));
    }
    match command {
        "faux.program" => release.inspect(""),
        "faux.project" => release.project_info(),
        "faux.inspect" => {
            let name = required("name")?;
            if let Some(record) = query.get("observation") {
                let observation = serde_json::from_value(record.clone())
                    .map_err(|e| invalid(&format!("观察记录格式错误：{e}")))?;
                release.inspect_observed(name, &observation)
            } else {
                release.inspect(name)
            }
        }
        "faux.frames" => release.inline_map(required("region")?),
        "faux.preview" => {
            if !query["edits"].is_array() {
                return Err(invalid("需要结构化编辑数组 edits"));
            }
            let name = if query.get("name").is_some() {
                required("name")?
            } else {
                ""
            };
            return release
                .preview_report(&query["edits"], name)
                .map_err(|mut data| {
                    if let Some(source) = revision {
                        data["projectRevision"] = json!(source);
                    }
                    json!({"code":-32803,"message":data["error"],"data":data})
                });
        }
        _ => unreachable!(),
    }
    .map_err(failed)
}

fn packet(input: &mut impl BufRead) -> io::Result<Option<Vec<u8>>> {
    let mut length = None;
    let mut line = String::new();
    loop {
        line.clear();
        if input.read_line(&mut line)? == 0 {
            return if length.is_none() {
                Ok(None)
            } else {
                Err(io::ErrorKind::UnexpectedEof.into())
            };
        }
        if line.trim().is_empty() {
            break;
        }
        let (key, value) = line.split_once(':').ok_or(io::ErrorKind::InvalidData)?;
        if key.eq_ignore_ascii_case("Content-Length") {
            if length.is_some() {
                return Err(io::ErrorKind::InvalidData.into());
            }
            length = Some(
                value
                    .trim()
                    .parse()
                    .map_err(|_| io::ErrorKind::InvalidData)?,
            );
        }
    }
    let mut body = vec![0; length.ok_or(io::ErrorKind::InvalidData)?];
    input.read_exact(&mut body)?;
    Ok(Some(body))
}

fn reply(out: &mut impl Write, id: &Value, answer: Result<Value, Value>) -> io::Result<()> {
    let mut response = json!({"jsonrpc":"2.0","id":id});
    match answer {
        Ok(result) => response["result"] = result,
        Err(error) => response["error"] = error,
    }
    let body = response.to_string();
    write!(out, "Content-Length: {}\r\n\r\n{body}", body.len())?;
    out.flush()
}

pub(super) fn run(path: &str) -> Result<(), String> {
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    let mut initialized = false;
    let mut shutdown = false;
    while let Some(body) = packet(&mut input).map_err(|e| e.to_string())? {
        let request: Value = match faux_pipeline::release::decode_document(&body) {
            Ok(value) => value,
            Err(e) => {
                reply(&mut output, &Value::Null, Err(error(-32700, e)))
                    .map_err(|e| e.to_string())?;
                continue;
            }
        };
        let id = &request["id"];
        let method = request["method"].as_str();
        let result = if request["jsonrpc"] != "2.0" || method.is_none() {
            Err(error(-32600, "无效的 JSON-RPC 请求"))
        } else if request.get("id").is_none() {
            if method == Some("exit") {
                return if shutdown {
                    Ok(())
                } else {
                    Err("服务未收到 shutdown".into())
                };
            }
            continue;
        } else if shutdown || (initialized && method == Some("initialize")) {
            Err(error(-32600, "语言服务状态不允许此请求"))
        } else if method == Some("initialize") {
            initialized = true;
            Ok(
                json!({"capabilities":{"executeCommandProvider":{"commands":COMMANDS}},
                      "serverInfo":{"name":"faux-pipeline","version":env!("CARGO_PKG_VERSION")}}),
            )
        } else if !initialized {
            Err(error(-32002, "语言服务尚未初始化"))
        } else {
            match method {
                Some("shutdown") => {
                    shutdown = true;
                    Ok(Value::Null)
                }
                Some("workspace/executeCommand") => execute(path, &request["params"]),
                _ => Err(error(-32601, "未支持的 LSP 方法")),
            }
        };
        reply(&mut output, id, result).map_err(|e| e.to_string())?;
    }
    Ok(())
}
