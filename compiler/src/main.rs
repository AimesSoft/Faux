use faux::{Built, SourceFile, build, run::Session};
use std::process::ExitCode;

const USAGE: &str = "用法：
    fauxc <源文件>…                          检查
    fauxc emit <源文件>… [--mod 文件] [--base 版本] [--prior 旧版目录] -o 目录  写出核心形
    fauxc api 制品.json --base 版本 [--prior 上一版.json] [--anchors 手工映射.json]
    fauxc compat 旧版.json 新版.json [扩展.json…]
    fauxc run [选项] <源文件>…               检查并运行
        --mod <文件>      指定扩展文件（可重复）
        --call <函数>     启动时调用的函数，如 hello.main
        --args <JSON>     同步函数的完整实参数组，按形参顺序传入
        --frames <帧数>   指定推进帧数（有调度工作或输入时默认 60，其他程序直接返回）
        --input <帧>:<类型>:<JSON>   在某一帧送入一条输入
        --save-dir <目录> 磁盘存档沙盒目录
        --load-save <槽名或文件路径> 启动时从指定槽位或文件恢复状态
        --dump            结束时打印整个状态";

fn main() -> ExitCode {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|arg| arg == "--version") {
        // 版本的代号按潮汐取：涨潮、平潮、落潮、停潮。
        println!("fauxc {}「涨潮」", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }
    if args.iter().any(|arg| arg == "-h" || arg == "--help") {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    if args.is_empty() {
        eprintln!("{USAGE}");
        return ExitCode::FAILURE;
    }
    if args[0] == "api" {
        return match api(&args[1..]) {
            Ok(()) => ExitCode::SUCCESS,
            Err(message) => { eprintln!("{message}"); ExitCode::FAILURE }
        };
    }
    if args[0] == "compat" {
        let pipeline = std::env::current_exe().map(|exe| exe.with_file_name(format!("faux-pipeline{}", std::env::consts::EXE_SUFFIX)));
        return match pipeline.and_then(|path| std::process::Command::new(path).args(&args).status()) {
            Ok(status) if status.success() => ExitCode::SUCCESS,
            Ok(_) => ExitCode::FAILURE,
            Err(error) => { eprintln!("不能运行同目录的 faux-pipeline：{error}"); ExitCode::FAILURE }
        };
    }
    let running = args[0] == "run";
    let emitting = args[0] == "emit";
    let mut directory = None;
    let mut prior = None;
    let mut base = "1".to_owned();
    if running || emitting {
        args.remove(0);
    }

    let (mut paths, mut call, mut frames, mut inputs, mut dump) = (vec![], None, None, vec![], false);
    let mut call_args = None;
    let (mut save_dir, mut load_save): (Option<std::path::PathBuf>, Option<String>) = (None, None);
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-o" if emitting => directory = args.next(),
            "--prior" if emitting => {
                let Some(path) = args.next() else { eprintln!("--prior 需要旧本体目录"); return ExitCode::FAILURE; };
                prior = Some(path);
            }
            "--base" if emitting => {
                let Some(version) = args.next() else { eprintln!("--base 需要版本"); return ExitCode::FAILURE; };
                base = version;
            }
            "--mod" => paths.extend(args.next().map(|path| (path, true))),
            "--call" => call = args.next(),
            "--args" if running => {
                let Some(faux::run::Json::List(values)) = args.next().and_then(|text| faux::run::Json::parse(&text).ok()) else {
                    eprintln!("--args 需要 JSON 数组");
                    return ExitCode::FAILURE;
                };
                call_args = Some(values);
            }
            "--frames" => {
                let Some(n) = args.next().and_then(|n| n.parse::<u64>().ok()) else {
                    eprintln!("--frames 需要非负整数");
                    return ExitCode::FAILURE;
                };
                frames = Some(n);
            }
            "--input" => inputs.extend(args.next()),
            "--save-dir" => {
                let Some(dir) = args.next() else { eprintln!("--save-dir 需要目录路径"); return ExitCode::FAILURE; };
                save_dir = Some(std::path::PathBuf::from(dir));
            }
            "--load-save" => {
                let Some(target) = args.next() else { eprintln!("--load-save 需要槽名或文件路径"); return ExitCode::FAILURE; };
                load_save = Some(target);
            }
            "--dump" => dump = true,
            _ => paths.push((arg, false)),
        }
    }

    if call_args.is_some() && call.is_none() {
        eprintln!("--args 需要同时指定 --call");
        return ExitCode::FAILURE;
    }
    let mut sources = vec![];
    for (path, is_mod) in paths {
        match std::fs::read_to_string(&path) {
            Ok(text) => sources.push(SourceFile { path, text, is_mod }),
            Err(error) => {
                eprintln!("{path}: {error}");
                return ExitCode::FAILURE;
            }
        }
    }
    let sources = faux::library::complete(sources);
    if emitting {
        let Some(dir) = directory else { eprintln!("emit 需要 -o 目录"); return ExitCode::FAILURE; };
        return match faux::emit::write_version_with_prior(&sources, dir.as_ref(), &base, prior.as_deref().map(std::path::Path::new)) {
            Ok(()) => ExitCode::SUCCESS,
            Err(message) => { eprintln!("{message}"); ExitCode::FAILURE }
        };
    }
    let built = match build(&sources) {
        Ok(built) => built,
        Err(errors) => {
            for error in &errors {
                eprintln!("{error}");
            }
            eprintln!("{} 处错误", errors.len());
            return ExitCode::FAILURE;
        }
    };
    report(&built);
    if built.program.files.iter().any(|(_, file)| file.uses.iter().any(|u| u.path == ["std", "tide"])) {
        println!("{}", tide_almanac());
    }
    if !running {
        return ExitCode::SUCCESS;
    }

    let mut session = match Session::new(built.code, &[]) {
        Ok(session) => session,
        Err(record) => {
            eprintln!("装载失败：{}（{}:{}:{}，{}）", record.message, record.file, record.line, record.col, record.function);
            return ExitCode::FAILURE;
        }
    };
    if let Some(dir) = save_dir {
        session.set_save_dir(Some(dir));
    }
    let mut printed = 0;
    let print_output = |session: &Session, printed: &mut usize| {
        for line in &session.output[*printed..] { println!("{line}"); }
        *printed = session.output.len();
    };
    print_output(&session, &mut printed);
    if let Some(name) = call {
        let result = match call_args {
            Some(args) => session.call_json(&name, &args),
            None => session.call(&name, vec![]),
        };
        match result {
            Ok(value) => {
                print_output(&session, &mut printed);
                println!("{}", session.value_json(&value));
            }
            Err(record) => {
                eprintln!("`{name}` 出了故障：{}（{}:{}:{}）", record.message, record.file, record.line, record.col);
                return ExitCode::FAILURE;
            }
        }
    }
    if let Some(target) = load_save {
        let target_path = std::path::Path::new(&target);
        let has_sep = target.contains('/') || target.contains('\\');
        let loaded = if session.save_dir().is_some() && !has_sep && !target_path.exists() {
            session.load_slot_from_disk(&target)
        } else {
            session.load_save_file(target_path)
        };
        match loaded {
            Ok(report) => {
                for warning in report.warnings {
                    eprintln!("读档告警：{warning}");
                }
            }
            Err(message) => {
                eprintln!("读档失败：{message}");
                return ExitCode::FAILURE;
            }
        }
    }
    let frames = frames.or_else(|| (session.has_scheduled_work() || !inputs.is_empty()).then_some(60));
    for _ in 0..frames.unwrap_or_default() {
        let mut now = vec![];
        for input in &inputs {
            let mut parts = input.splitn(3, ':');
            let (Some(frame), Some(ty), Some(json)) = (parts.next(), parts.next(), parts.next()) else { continue };
            if frame.parse() == Ok(session.frame()) {
                match session.input(ty, json) {
                    Ok(value) => now.push(value),
                    Err(message) => eprintln!("输入 `{input}`：{message}"),
                }
            }
        }
        if !session.step(now) {
            let record = session.fault().unwrap();
            println!(
                "第 {} 帧出了故障：{}\n    在 {}:{}:{}（函数 {}，模块 {}{}）\n    这一帧没有提交，状态停在帧首。",
                record.frame,
                record.message,
                record.file,
                record.line,
                record.col,
                record.function,
                record.module,
                if record.is_mod { "，模组" } else { "" }
            );
            break;
        }
        print_output(&session, &mut printed);
    }
    if frames.is_some() {
        println!("运行到第 {} 帧", session.frame());
    }
    for line in &session.log {
        println!("    {line}");
    }
    for record in &session.view_errors {
        println!("    表现域出错：{}（{}:{}:{}）", record.message, record.file, record.line, record.col);
    }
    if dump {
        println!("{}", session.snapshot());
    }
    ExitCode::SUCCESS
}

fn api(args: &[String]) -> Result<(), String> {
    let [path, flags @ ..] = args else { return Err(USAGE.into()); };
    let mut prior = None;
    let mut base = None;
    let mut anchors = None;
    let mut flags = flags.chunks_exact(2);
    for pair in flags.by_ref() {
        let target = match pair[0].as_str() {
            "--base" => &mut base, "--prior" => &mut prior, "--anchors" => &mut anchors,
            _ => return Err(USAGE.into()),
        };
        if target.replace(pair[1].as_str()).is_some() { return Err(format!("选项重复：{}", pair[0])); }
    }
    let Some(base) = base.filter(|base| !base.is_empty() && flags.remainder().is_empty()) else { return Err(USAGE.into()); };
    let read = |path: &str| std::fs::read_to_string(path).map_err(|error| format!("不能读取 {path}：{error}"));
    fn parse<T: serde::de::DeserializeOwned>(text: &str) -> Result<T, String> {
        serde_json::from_str(text).map_err(|error| format!("身份账解码失败：{error}"))
    }
    let prior = prior.map(|path| parse(&read(path)?)).transpose()?;
    let anchors = anchors.map(|path| parse(&read(path)?)).transpose()?.unwrap_or_default();
    let publication = faux::lineage::publish(faux::core::decode(&read(path)?)?, base.into(), prior, anchors)?;
    println!("{}", serde_json::to_string_pretty(&publication).map_err(|error| format!("不能编码身份账：{error}"))?);
    Ok(())
}

fn report(built: &Built) {
    let (resolution, s) = (&built.resolution, &built.signatures);
    println!(
        "{} 个模块，{} 个声明，{} 处名字已解析",
        built.program.files.len(),
        resolution.symbols.len(),
        resolution.refs.len()
    );
    println!("类型：{} 个表达式", built.checked.types.len());
    println!("补丁：");
    for binding in &built.checked.bindings {
        let patch = &resolution.symbols[binding.patch.0];
        let target = &resolution.symbols[binding.target.0];
        let site = binding.node.map_or("整个声明".into(), |node| format!("节点 {}", node.0));
        println!("    {}.{} → {}.{}（{site}）", patch.module, patch.name, target.module, target.name);
    }
    println!(
        "签名：{} 个结构，{} 个枚举，{} 个函数，{} 个常量，{} 个注册表",
        s.fields.len(),
        s.variants.len(),
        s.routines.len(),
        s.consts.len(),
        s.registries.len()
    );
    let instructions: usize = built.code.funcs.iter().map(|func| func.code.len()).sum();
    println!("指令：{} 个函数，{instructions} 条；每帧 {} 个系统", built.code.funcs.len(), built.code.systems.len());
}

/// 引入 `std.tide` 的程序在编译时会看到一页潮汐黄历。按日期取，同一天看到的一样。
fn tide_almanac() -> String {
    const TIDES: &[&str] = &["涨潮", "平潮", "落潮", "停潮"];
    const GOOD: &[&str] = &["打补丁", "删代码", "给变量改名", "写注释", "补测试", "早点睡"];
    const BAD: &[&str] = &["trust_me", "周五上线", "在最内层循环里打补丁", "手写偏移量", "相信\"应该没问题\""];

    let day = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs() / 86_400) as usize;
    let pick = |list: &[&'static str]| list[day % list.len()];
    format!("\n    今日{}。\n    宜：{}。\n    忌：{}。\n", pick(TIDES), pick(GOOD), pick(BAD))
}
