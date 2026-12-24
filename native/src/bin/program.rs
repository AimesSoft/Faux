use faux_exec::{
    abi::Layout,
    ir::{Op, Program},
    model::{Place, Root},
    number::Number,
    reference::{Event, ExecutionFault, FrameMeter, Session as Oracle},
};
use faux_native::program::{
    lower, lower_all_native, lower_alternate, lower_shared, lower_static,
    publication::{audit_session_tables_with_regions, lower_session_tables},
    run::{Library, MixedScheduler, MixedTable, Session},
};
use faux_pipeline::{
    Control, Script,
    link::{key, link_modules, topo},
    load_modules,
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
    process::Command,
    rc::Rc,
    time::Instant,
};

fn read(path: &Path) -> Result<String, String> {
    fs::read_to_string(path).map_err(|error| format!("无法读取 {}：{error}", path.display()))
}

/// 区域 C 替换钩子：指定替换路径时，用该文件的源码替换本次生成的托管区域 C。
/// 只换源码文本；`n3.h`、入口计划与 LLVM 镜像保持生成时的那一份，替换件必须保持同一 ABI 与语义。
fn region_source_from(
    generated: Option<(&'static str, String)>,
    override_path: Option<&std::ffi::OsStr>,
) -> Result<Option<(&'static str, String)>, String> {
    let Some(path) = override_path else {
        return Ok(generated);
    };
    let path = Path::new(path);
    let Some((header, _)) = generated else {
        return Err(format!("N6_REGION_C={}：本次镜像没有托管区域入口可替换", path.display()));
    };
    Ok(Some((
        header,
        read(path).map_err(|error| format!("无法读取替换件：{error}"))?,
    )))
}

/// `N6_REGION_DUMP` 指定路径时先把本次生成的托管区域 C 写到那里（供量具派生变体），再套替换钩子。
fn region_source(
    generated: Option<(&'static str, String)>,
) -> Result<Option<(&'static str, String)>, String> {
    if let (Some(path), Some((_, source))) = (std::env::var_os("N6_REGION_DUMP"), &generated) {
        fs::write(&path, source).map_err(|error| format!("无法写出区域 C：{error}"))?;
    }
    region_source_from(generated, std::env::var_os("N6_REGION_C").as_deref())
}

fn can_suspend(program: &Program, roots: &[String]) -> bool {
    let mut pending = roots.to_vec();
    let mut seen = BTreeSet::new();
    while let Some(name) = pending.pop() {
        if !seen.insert(name.clone()) {
            continue;
        }
        let region = &program.regions[&name];
        for step in &region.steps {
            match &step.op {
                Op::Yield => return true,
                Op::Call(_, target, _) | Op::Start(target, _) | Op::Schedule(target, _, _) => {
                    pending.push(target.clone())
                }
                Op::Next(..) => pending.extend(region.header.lower.clone()),
                _ => {}
            }
        }
    }
    false
}

fn fault(failure: &ExecutionFault) -> Value {
    json!([failure.kind, failure.frame, failure.segment, failure.site])
}

fn mixed_fault(failure: &faux_vm::Failure) -> Value {
    json!([failure.kind, failure.frame, failure.segment, failure.site])
}

fn bench_shared(code: &faux_vm::Code, table: &MixedTable<'_>, plan: &faux_exec::abi::SessionPlan,
    script: &Script, systems: &[String], views: &[String], kickoff: Option<&str>, inputs: &[Vec<Event>],
) -> Result<(), String> {
    let number = |name, default| std::env::var(name).ok().map(|value| value.parse::<u64>())
        .transpose().map(|value| value.unwrap_or(default)).map_err(|_| format!("{name} 不是有效帧数"));
    let warmup = number("N6_WARMUP", 20)?;
    let repeats = number("N6_REPEATS", 5)?;
    if warmup >= script.frames || repeats == 0 { return Err("计时帧数和轮数必须为正".into()); }
    let meter = || FrameMeter { budget: script.budget, fuel: script.fuel };
    let mut rounds = Vec::new();
    let mut counts = faux_vm::count::Stats::default();
    for _ in 0..repeats {
        let session = unsafe { table.session(code, plan) }?;
        let link = |names: &[String]| names.iter().map(|name| session.link(name)).collect::<Result<Vec<_>, _>>();
        let roots = link(systems)?;
        let presentation = link(views)?;
        let kickoff = kickoff.map(|name| session.link(name)).transpose()?;
        let mut scheduler = MixedScheduler::new(session);
        let mut effects = Effects::default();
        if let Some(kickoff) = kickoff {
            effects.append(scheduler.kickoff(&kickoff, &mut meter())?.map_err(|error| mixed_fault(&error).to_string())?, 0, false);
        }
        let mut start = Instant::now();
        for index in 0..script.frames {
            if index == warmup {
                faux_vm::count::start();
                start = Instant::now();
            }
            let input = inputs.get(index as usize).map(Vec::as_slice).unwrap_or_default();
            let (segments, emitted) = scheduler.step(input.to_vec(), &mut meter(), roots.len(), |frame, index| frame.enter_root(&roots[index]))?
                .map_err(|error| mixed_fault(&error).to_string())?;
            effects.overlay.clear();
            effects.append(emitted, index, false);
            if !views.is_empty() {
                let (emitted, _) = scheduler.present(&presentation, segments, input, meter)?;
                effects.append(emitted, index, true);
            }
        }
        rounds.push(start.elapsed().as_nanos());
        counts = faux_vm::count::take();
    }
    println!("{}", json!({"timed": script.frames - warmup, "warmup": warmup, "native_ns": rounds, "vm_count": counts}));
    Ok(())
}

#[derive(Default)]
struct Effects {
    output: Vec<String>,
    log: Vec<String>,
    overlay: Vec<faux_vm::Overlay>,
}

impl Effects {
    fn append(&mut self, effects: Vec<faux_vm::MixedEffect>, frame: u64, view: bool) {
        for effect in effects {
            match effect {
                faux_vm::MixedEffect::Print(text) => self.output.push(text),
                faux_vm::MixedEffect::Save(issued, slot, _) => self.log.push(if issued == slot {
                    format!("第 {frame} 帧：已存档到「{slot}」")
                } else {
                    format!("第 {frame} 帧：拒绝存档。票是发给「{issued}」的，请求写的是「{slot}」")
                }),
                faux_vm::MixedEffect::Overlay(value) if view => self.overlay.push(value),
                faux_vm::MixedEffect::Overlay(_) | faux_vm::MixedEffect::HostRequest(_) => (),
            }
        }
    }
}

fn compare_shared(session: faux_vm::MixedSession<'_>, program: &Program, script: &Script,
    systems: &[String], views: &[String], kickoff: Option<&str>, inputs: &[Vec<Event>], controls: Vec<Control>,
) -> Result<(), String> {
    let link = |names: &[String]| names.iter().map(|name| session.link(name)).collect::<Result<Vec<_>, _>>();
    let roots = link(systems)?;
    let presentation = link(views)?;
    let kickoff_entry = kickoff.map(|name| session.link(name)).transpose()?;
    let mut scheduler = MixedScheduler::new(session);
    let mut oracle = Oracle::new(program)?;
    let meter = || FrameMeter { budget: script.budget, fuel: script.fuel };
    let mut effects = Effects::default();
    let check = |scheduler: &MixedScheduler<'_>, oracle: &mut Oracle<'_>, effects: &Effects, attempt| {
        let snapshot = scheduler.session().snapshot();
        if scheduler.frame() != oracle.frame { return Err(format!("第 {attempt} 次尝试帧号不同")); }
        for (name, actual) in snapshot.resources {
            let expected = oracle.world.read(&Place { root: Root::Resource(name.clone()), path: vec![] }).unwrap();
            if actual != expected { return Err(format!("第 {attempt} 次尝试资源 {name}：{actual} ≠ {expected}")); }
        }
        if snapshot.entities != oracle.world.entity_snapshot() { return Err(format!("第 {attempt} 次尝试实体不同")); }
        if snapshot.events != oracle.events || scheduler.task_count() != oracle.task_count() {
            return Err(format!("第 {attempt} 次尝试事件或任务存量不同"));
        }
        if effects.output != oracle.output || effects.log != oracle.log || effects.overlay != oracle.overlay {
            return Err(format!("第 {attempt} 次尝试外壳效果不同"));
        }
        Ok(())
    };
    if let Some(entry) = kickoff_entry {
        let target = kickoff.unwrap();
        let actual = scheduler.kickoff(&entry, &mut meter())?;
        let expected = oracle.root(target, 0, false, meter())?;
        if actual.as_ref().err().map(mixed_fault) != expected.as_ref().err().map(fault) {
            return Err(format!("开局故障不同：{:?} ≠ {:?}", actual.err().as_ref().map(mixed_fault), expected.err().as_ref().map(fault)));
        }
        effects.append(actual.map_err(|failure| format!("开局故障：{}", mixed_fault(&failure)))?, 0, false);
    }
    check(&scheduler, &mut oracle, &effects, 0)?;
    let warmup = std::env::var("N6_WARMUP").ok().map(|value| value.parse::<u64>().map_err(|_| "预热帧数不合法")).transpose()?.unwrap_or(0);
    let (mut attempts, mut timed, mut native_ns, mut oracle_ns) = (0, 0, 0, 0);
    let mut failure = None;
    let mut controls = controls.into_iter();
    loop {
        if failure.is_some() || attempts >= script.frames {
            match controls.next() {
                Some(Control::Retry) if failure.is_some() => (),
                Some(Control::Snapshot) => { check(&scheduler, &mut oracle, &effects, attempts)?; continue; }
                Some(Control::BadLoad) => {
                    if load_modules(vec![], 1, script).is_ok() { return Err("无效的新程序未遭拒绝".into()); }
                    continue;
                }
                Some(Control::Retry) => continue,
                None => break,
            }
        }
        let index = scheduler.frame();
        let input = inputs.get(index as usize).map(Vec::as_slice).unwrap_or_default();
        attempts += 1;
        let start = Instant::now();
        let actual = scheduler.step(input.to_vec(), &mut meter(), roots.len(), |frame, index| frame.enter_root(&roots[index]))?;
        let native_elapsed = start.elapsed().as_nanos();
        let start = Instant::now();
        let expected = oracle.step(systems, input.to_vec(), meter())?;
        let oracle_elapsed = start.elapsed().as_nanos();
        if attempts > warmup { timed += 1; native_ns += native_elapsed; oracle_ns += oracle_elapsed; }
        match (actual, expected) {
            (Ok((actual, emitted)), Ok(expected)) if actual == expected => {
                effects.overlay.clear();
                effects.append(emitted, index, false);
                if !views.is_empty() {
                    let start = Instant::now();
                    let (emitted, failures) = scheduler.present(&presentation, actual, input, meter)?;
                    if attempts > warmup { native_ns += start.elapsed().as_nanos(); }
                    effects.append(emitted, index, true);
                    let start = Instant::now();
                    let mut presented = oracle.clone();
                    presented.frame -= 1;
                    let mut expected = vec![];
                    for (offset, target) in views.iter().enumerate() {
                        if let Err(failure) = presented.root(target, actual + offset as u64, true, meter())? { expected.push(fault(&failure)); }
                    }
                    if attempts > warmup { oracle_ns += start.elapsed().as_nanos(); }
                    if failures.iter().map(mixed_fault).collect::<Vec<_>>() != expected {
                        return Err(format!("第 {attempts} 次尝试表现域故障不同"));
                    }
                    oracle.output = presented.output;
                    oracle.log = presented.log;
                    oracle.overlay = presented.overlay;
                }
                failure = None;
            }
            (Err(actual), Err(expected)) if mixed_fault(&actual) == fault(&expected) => failure = Some(mixed_fault(&actual)),
            (actual, expected) => return Err(format!("第 {attempts} 次尝试段数或故障不同：{:?} ≠ {:?}", actual.map(|(segments, _)| segments).map_err(|failure| mixed_fault(&failure)), expected.map_err(|failure| fault(&failure)))),
        }
        check(&scheduler, &mut oracle, &effects, attempts)?;
        if attempts % 100 == 0 { eprintln!("共享世界已核对 {attempts} 帧"); }
    }
    println!("{}", json!({"attempts":attempts,"committed":scheduler.frame(),"fault":failure,"timed_frames":timed,"native_frame_ns":native_ns,"oracle_frame_ns":oracle_ns}));
    Ok(())
}
fn input_value(
    program: &Program,
    linked: &faux_pipeline::link::Linked,
    layout: &str,
    value: &Value,
) -> Result<Option<Value>, String> {
    let shape = &program.config.layouts[layout];
    Ok(match shape {
        Layout::Record(fields) if fields.contains_key("$tag") => {
            let ordinal = linked.decls[layout]
                .members
                .iter()
                .position(|member| Some(member.name.as_str()) == value["tag"].as_str());
            ordinal.map(|index| json!({"$tag":index}))
        }
        Layout::Record(fields) if layout.starts_with("tuple<") => {
            let Some(items) = value.as_array().filter(|items| items.len() == fields.len()) else {
                return Ok(None);
            };
            let mut record = serde_json::Map::new();
            for (index, item) in items.iter().enumerate() {
                let name = index.to_string();
                let Some(field) = input_value(program, linked, &fields[&name], item)? else {
                    return Ok(None);
                };
                record.insert(name, field);
            }
            Some(Value::Object(record))
        }
        Layout::Record(fields) => {
            let Some(record) = value.as_object() else {
                return Ok(None);
            };
            if record.len() != fields.len() {
                return Ok(None);
            }
            let mut normalized = serde_json::Map::new();
            for (name, layout) in fields {
                let Some(value) = record.get(name) else {
                    return Ok(None);
                };
                let Some(value) = input_value(program, linked, layout, value)? else {
                    return Ok(None);
                };
                normalized.insert(name.clone(), value);
            }
            Some(Value::Object(normalized))
        }
        Layout::Array(item) | Layout::FixedArray(item, _) => {
            let Some(items) = value.as_array() else {
                return Ok(None);
            };
            if matches!(shape,Layout::FixedArray(_,size) if items.len()!=*size) {
                return Ok(None);
            }
            let mut normalized = vec![];
            for value in items {
                let Some(value) = input_value(program, linked, item, value)? else {
                    return Ok(None);
                };
                normalized.push(value);
            }
            Some(Value::Array(normalized))
        }
        Layout::Entity => value.as_u64().map(|_| value.clone()),
        Layout::RegistryId(names) => value
            .as_str()
            .filter(|name| names.iter().any(|item| item == name))
            .map(|_| value.clone()),
        Layout::Sum(tags) if layout.starts_with("optional<") => {
            if value.is_null() {
                Some(json!({"none":{}}))
            } else if let Some(inner) = value.get("some") {
                input_value(program, linked, &tags["some"], inner)?.map(|data| json!({"some":data}))
            } else {
                None
            }
        }
        Layout::Sum(tags) => {
            let (tag, payload) = if let Some(tag) = value["tag"].as_str() {
                (tag, &value["args"])
            } else if let Some(object) = value.as_object().filter(|object| object.len() == 1) {
                let (tag, payload) = object.iter().next().unwrap();
                (tag.as_str(), payload)
            } else {
                return Ok(None);
            };
            let Some(args) = payload.as_array() else {
                return Ok(None);
            };
            let Some(ty) = tags.get(tag) else {
                return Ok(None);
            };
            if ty == "unit" && args.is_empty() {
                Some(json!({tag:{}}))
            } else if ty.starts_with("tuple<") {
                input_value(program, linked, ty, payload)?.map(|data| json!({tag:data}))
            } else if let [inner] = args.as_slice() {
                input_value(program, linked, ty, inner)?.map(|data| json!({tag:data}))
            } else {
                None
            }
        }
        Layout::Map(item) | Layout::RegistryMap(_, item) => {
            let Some(rows) = value.as_array() else {
                return Ok(None);
            };
            let mut output = serde_json::Map::new();
            for row in rows {
                let Some([key, data]) = row.as_array().map(Vec::as_slice) else {
                    return Ok(None);
                };
                let key = if let Layout::RegistryMap(key_ty, _) = shape {
                    let Some(Value::String(name)) = input_value(program, linked, key_ty, key)?
                    else {
                        return Ok(None);
                    };
                    name
                } else {
                    let Some(number) = key.as_i64().and_then(|number| i32::try_from(number).ok())
                    else {
                        return Ok(None);
                    };
                    number.to_string()
                };
                let Some(data) = input_value(program, linked, item, data)? else {
                    return Ok(None);
                };
                if output.insert(key, data).is_some() {
                    return Ok(None);
                }
            }
            Some(Value::Object(output))
        }
        Layout::Snapshot | Layout::SaveTicket => None,
        Layout::Bool => value.as_bool().map(|_| value.clone()),
        Layout::Text => value.as_str().map(|_| value.clone()),
        _ => Number::of(shape)
            .ok_or_else(|| format!("未支持外部输入布局：{layout}"))?
            .from_literal(value),
    })
}
/// 所有入口都绑到原生版的区域：解释器从不执行它们。
fn native_regions(plan: &faux_exec::abi::SessionPlan) -> std::collections::BTreeSet<String> {
    use faux_exec::abi::Binding;
    let mut native = std::collections::BTreeSet::new();
    let mut code = std::collections::BTreeSet::new();
    for (key, binding) in &plan.entries {
        match binding {
            Binding::Signed(_) | Binding::Bridge(_) => {
                native.insert(key.region.clone());
            }
            Binding::CheckedCode(name) => code.extend([key.region.clone(), name.clone()]),
        }
    }
    native.retain(|name| !code.contains(name));
    native
}

fn run() -> Result<(), String> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let [mode, directory, script, output, modules @ ..] = args.as_slice() else {
        return Err("用法：program audit|compare|compare-sealed|bench-sealed|compare-mixed|compare-shared|bench-shared|audit-shared|emit|emit-static|emit-static-alt|facts|audit-entries 制品目录 脚本 输出目录 [--baseline 本体制品目录] 本体模块… [--mods 模组模块…]".into());
    };
    if !matches!(
        mode.as_str(),
        "audit"
            | "compare"
            | "compare-sealed" | "bench-sealed"
            | "compare-mixed"
            | "audit-shared"
            | "compare-shared"
            | "bench-shared"
            | "emit"
            | "emit-alt"
            | "emit-static"
            | "emit-static-alt"
            | "facts"
            | "audit-entries"
    ) {
        return Err("未知程序构建模式".into());
    }
    let script: Script = serde_json::from_str(&read(Path::new(script))?)
        .map_err(|error| format!("脚本格式不符：{error}"))?;
    let (controls, modules) = if let [flag, path, rest @ ..] = modules
        && flag == "--control"
    {
        let controls: Vec<Control> = serde_json::from_str(&read(Path::new(path))?)
            .map_err(|error| format!("会话控制格式不符：{error}"))?;
        (controls, rest)
    } else {
        (vec![], modules)
    };
    let shared = matches!(mode.as_str(), "audit-shared" | "audit-entries" | "compare-mixed" | "compare-shared" | "bench-shared");
    let (baseline_dir, modules) = if shared {
        let [flag, dir, rest @ ..] = modules else {
            return Err("入口审计缺 --baseline 本体制品目录".into());
        };
        if flag != "--baseline" {
            return Err("入口审计缺 --baseline 本体制品目录".into());
        }
        (Some(dir), rest)
    } else {
        (None, modules)
    };
    let hosts = modules
        .iter()
        .position(|module| module == "--mods")
        .unwrap_or(modules.len());
    if hosts != modules.len()
        && !shared && mode != "facts"
    {
        return Err("模组组合须用 compare-mixed 对照，或用 facts、audit-entries 审计".into());
    }
    let artifacts = modules
        .iter()
        .enumerate()
        .filter(|(index, _)| *index != hosts)
        .map(|(_, pkg)| {
            serde_json::from_str(&read(&Path::new(directory).join(format!("{pkg}.json")))?)
                .map_err(|error| format!("制品格式不符：{error}"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    if mode == "facts" {
        let loaded = load_modules(artifacts, hosts, &script)?;
        println!(
            "{}",
            json!({"regions": loaded.program.regions.len(), "changes": loaded.changes})
        );
        return Ok(());
    }
    let linked = link_modules(artifacts.clone(), hosts, None)?;
    let mut loaded = load_modules(artifacts, hosts, &script)?;
    // 共享世界镜像导出全速版和读表版的全部入口，动态库与会话选了哪些无关。
    let mut exports = BTreeSet::new();
    let mixed_image = if let Some(baseline_dir) = baseline_dir {
        // 只有模组用到的标准库模块，编本体原生版时还没有；它们在会话里解释执行。
        let base = modules[..hosts]
            .iter()
            .filter(|pkg| !pkg.starts_with("std.") || Path::new(baseline_dir).join(format!("{pkg}.json")).exists())
            .map(|pkg| {
                serde_json::from_str(&read(&Path::new(baseline_dir).join(format!("{pkg}.json")))?)
                    .map_err(|error| format!("本体制品格式不符：{error}"))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let base_hosts = base.len();
        let base_link = link_modules(base.clone(), base_hosts, None)?;
        let baseline = load_modules(base, base_hosts, &script)?;
        let mut roots: Vec<_> = base_link
            .decls
            .iter()
            .filter(|(_, decl)| format!("{:?}", decl.kind) == "System")
            .map(|(name, _)| name.clone())
            .collect();
        if let Some(call) = &script.call {
            let (pkg, name) = call.rsplit_once('.').ok_or("开局函数缺模块名")?;
            roots.push(format!("{pkg}::{name}"));
        }
        let domains = linked
            .domains
            .clone()
            .into_iter()
            .filter_map(|(pkg, domain)| {
                use faux_exec::abi::Domain;
                let domain = match serde_json::to_value(domain).unwrap().as_str()? {
                    "sim" => Domain::Sim,
                    "view" => Domain::View,
                    "gpu" => Domain::Gpu,
                    "any" => return None,
                    _ => unreachable!("未知模块域"),
                };
                Some((pkg, domain))
            })
            .collect();
        // 镜像只从本体程序构建，区域入口代码也在这里一次编好；N6_HOSTED_ENTRY=none 时不带区域入口。
        let mut image = if std::env::var("N6_HOSTED_ENTRY").as_deref() == Ok("none") {
            lower_shared(&baseline.program, &roots, hosts != modules.len())?
        } else {
            faux_native::program::lower_shared_hosted(&baseline.program, &roots, hosts != modules.len())?
        };
        let table = lower_session_tables(&baseline, &roots, &image)?;
        let audit = audit_session_tables_with_regions(
            &baseline,
            &mut loaded,
            &image,
            &table,
            &domains,
            shared,
        )?;
        let fast: Vec<_> = audit.plan.entries.iter()
            .filter(|(_, binding)| matches!(binding, faux_exec::abi::Binding::CheckedCode(_)))
            .map(|(entry, _)| entry)
            .collect();
        let mut report = serde_json::to_value(&audit).unwrap();
        report["fast_vm"] = json!(fast);
        report["exec"] = json!([]);
        let output = Path::new(output);
        fs::create_dir_all(output).map_err(|error| format!("无法创建审计目录：{error}"))?;
        fs::write(
            output.join("entries.json"),
            serde_json::to_vec_pretty(&report).unwrap(),
        )
        .map_err(|error| format!("无法写入入口计划：{error}"))?;
        let text = audit.summary() + &format!(
            "快速 VM（同一世界与帧事务）{}：{}\nexec（其余解释入口）0：\n",
            fast.len(), fast.iter().map(|entry| entry.region.as_str()).collect::<Vec<_>>().join("、"),
        );
        fs::write(output.join("entries.txt"), &text)
            .map_err(|error| format!("无法写入入口摘要：{error}"))?;
        if mode == "audit-entries" {
            print!("{text}");
            return Ok(());
        }
        use faux_exec::abi::Binding;
        let sealed_symbols = image.symbols.clone();
        image.symbols = audit
            .plan
            .entries
            .iter()
            .filter_map(|(entry, binding)| match binding {
                Binding::Signed(symbol) => {
                    Some((entry.region.clone(), symbol[6..].parse().unwrap()))
                }
                _ => None,
            })
            .collect();
        let table_symbols = table.image.symbols.clone();
        exports.extend(sealed_symbols.values().chain(table_symbols.values()).copied());
        image.append_table(table.image);
        // 只按发布结果挑构建时编好的区域入口，不生成代码。
        let rejected = image.select_shared_hosted(&loaded.program, &audit.plan, &sealed_symbols, &table_symbols);
        if std::env::var("N6_HOSTED_ENTRY").as_deref() != Ok("none") {
            eprintln!("{}", json!({"hosted": image.hosted_entries(),
                "not_hosted": rejected.iter().map(|(name, reason)| format!("{name}：{reason}")).collect::<Vec<_>>()}));
        }
        // 模拟域入口按函数计：区域路径、旧原生桥（全速或读表）、快速 VM。
        let hosted = image.hosted_entries().into_iter().map(str::to_owned).collect::<BTreeSet<_>>();
        let mut routes = BTreeMap::<&str, BTreeSet<&str>>::new();
        for (key, binding) in &audit.plan.entries {
            if key.domain != faux_exec::abi::Domain::Sim { continue; }
            let route = match binding {
                Binding::CheckedCode(_) => "fast_vm",
                _ if hosted.contains(&key.region) => "region",
                _ => "native_bridge",
            };
            routes.entry(route).or_default().insert(&key.region);
        }
        eprintln!("{}", json!({"entries": routes.iter().map(|(route, names)| (*route, names.len())).collect::<BTreeMap<_, _>>()}));
        Some(image)
    } else {
        None
    };
    let program = &loaded.program;
    let graph = |kind: &str| {
        linked
            .order
            .iter()
            .filter(|id| format!("{:?}", linked.decls[*id].kind) == kind)
            .map(|id| {
                (
                    id.clone(),
                    linked.decls[id].after.iter().map(key).collect::<Vec<_>>(),
                )
            })
            .collect::<Vec<_>>()
    };
    let stages = topo(&graph("Stage"), &BTreeSet::new())?;
    let mut order = vec![];
    let mut prior = BTreeSet::new();
    for stage in std::iter::once(None).chain(stages.into_iter().map(Some)) {
        let group = graph("System")
            .into_iter()
            .filter(|(id, _)| linked.decls[id].stage.as_ref().map(key) == stage)
            .collect::<Vec<_>>();
        let sorted = topo(&group, &prior)?;
        prior.extend(sorted.iter().cloned());
        order.extend(sorted);
    }
    let (views, systems): (Vec<_>, Vec<_>) = order
        .into_iter()
        .partition(|id| format!("{:?}", linked.domains[&linked.decls[id].id.pkg]) == "View");
    let kickoff = script
        .call
        .as_ref()
        .map(|call| {
            call.rsplit_once('.')
                .map(|(pkg, name)| format!("{pkg}::{name}"))
                .ok_or("开局函数缺模块名")
        })
        .transpose()?;
    let roots = systems
        .iter()
        .chain(&views)
        .chain(&kickoff)
        .cloned()
        .collect::<Vec<_>>();
    if mode == "audit" && can_suspend(program, &roots) {
        return Err("不在封闭验收范围：可达让出".into());
    }
    if mode == "audit" {
        println!("符合封闭筛选");
        return Ok(());
    }
    let inputs = script
        .inputs
        .iter()
        .map(|frame| {
            let mut events = vec![];
            for item in frame {
                let (Some(name), Some(value)) =
                    (item.get("type").and_then(Value::as_str), item.get("data"))
                else {
                    continue;
                };
                let Some((layout, _)) = linked
                    .decls
                    .iter()
                    .find(|(id, decl)| id.as_str() == name || decl.id.name == name)
                else {
                    continue;
                };
                if program.config.layouts.contains_key(layout)
                    && let Some(value) = input_value(program, &linked, layout, value)?
                {
                    events.push(Event {
                        layout: layout.clone(),
                        value,
                    });
                }
            }
            Ok::<_, String>(events)
        })
        .collect::<Result<Vec<_>, _>>()?;
    let image = if let Some(image) = mixed_image {
        image
    } else if matches!(mode.as_str(), "compare-sealed" | "bench-sealed") {
        // 默认按函数自动选区域路径；N6_HOSTED_ENTRY=none 只走旧桥，给出列表则只用这些入口。
        match std::env::var("N6_HOSTED_ENTRY").as_deref() {
            Ok("none") => lower_all_native(program, &roots)?,
            Ok(entries) => {
                let entries = entries.split(',').map(str::to_owned).collect::<Vec<_>>();
                faux_native::program::lower_all_native_hosted(program, &roots, &entries)?
            }
            Err(_) => {
                let (image, selection) = faux_native::program::lower_all_native_auto(program, &roots)?;
                eprintln!("{}", json!({"hosted_roots": selection.roots, "hosted_calls": selection.calls,
                    "legacy": selection.legacy.iter().map(|(name, reason)| format!("{name}：{reason}")).collect::<Vec<_>>()}));
                image
            }
        }
    } else if mode == "emit-alt" {
        lower_alternate(program, &roots)?
    } else if mode.starts_with("emit-static") {
        lower_static(program, &roots, mode == "emit-static-alt")?
    } else {
        lower(program, &roots)?
    };
    let output = Path::new(output);
    fs::create_dir_all(output).map_err(|error| format!("无法创建生成目录：{error}"))?;
    let ll = output.join("program.ll");
    fs::write(&ll, &image.ll).map_err(|error| format!("无法写入 LLVM：{error}"))?;
    if mode.starts_with("emit") {
        fs::write(
            output.join("symbols.json"),
            json!(image.symbols).to_string(),
        )
        .map_err(|error| format!("无法写入符号：{error}"))?;
        if mode.starts_with("emit-static") {
            fs::write(output.join("linked.json"), json!({
                "program": program.to_string(), "symbols": image.symbols, "sites": image.sites,
                "runtime_ids": faux_native::program::numbered_ids(image.direct_ids().unwrap()),
                "systems": systems, "views": views, "kickoff": kickoff,
                "inputs": inputs.iter().map(|frame| frame.iter().map(|event| (&event.layout, &event.value)).collect::<Vec<_>>()).collect::<Vec<_>>(),
                "frames": script.frames, "budget": script.budget, "fuel": script.fuel,
            }).to_string()).map_err(|error| format!("无法写入静态调度数据：{error}"))?;
        }
        return Ok(());
    }
    let dylib = output.join(format!("program.{}", std::env::consts::DLL_EXTENSION));
    let mut clang = Command::new("clang");
    clang.args(["-O3", "-Wno-override-module"]);
    if let Some((header, source)) = image.sealed_region_source() {
        let helper = output.join("paired_region.c");
        fs::write(output.join("n3.h"), header).and_then(|()| fs::write(&helper, source))
            .map_err(|error| format!("无法写入区域入口：{error}"))?;
        clang.arg(helper);
        if cfg!(windows) {
            clang.args(["-Xlinker", "/EXPORT:n6_paired_read_v2"]);
        }
    }
    if let Some((header, source)) = region_source(image.hosted_source())? {
        let helper = output.join("hosted.c");
        fs::write(output.join("n3.h"), header).and_then(|()| fs::write(&helper, source))
            .map_err(|error| format!("无法写入托管区域入口：{error}"))?;
        clang.arg(helper);
    }
    if cfg!(target_vendor = "apple") {
        clang.arg("-dynamiclib");
    } else {
        clang.arg("-shared");
    }
    if cfg!(windows) {
        if cfg!(target_env = "msvc") {
            clang.arg("-rtlib=compiler-rt");
        }
        if !shared {
            exports.extend(image.symbols.values().copied());
        }
        for index in &exports {
            clang.arg("-Xlinker").arg(format!("/EXPORT:region{index}"));
        }
        if shared {
            clang.args(["-Xlinker", "/EXPORT:n6_region_load", "-Xlinker", "/EXPORT:n6_region_store", "-Xlinker", "/EXPORT:n6_region_read4", "-Xlinker", "/EXPORT:n6_region_distance"]);
        }
    } else {
        clang.arg("-fPIC");
    }
    clang.arg(ll).arg("-o").arg(&dylib);
    if cfg!(target_os = "linux") && image.hosted_source().is_some() {
        clang.arg("-lm");
    }
    if !clang
        .status()
        .map_err(|error| format!("无法启动 clang：{error}"))?
        .success()
    {
        return Err("clang 拒绝原生程序".into());
    }
    let path = dylib
        .canonicalize()
        .map_err(|error| format!("无法找到动态库：{error}"))?;
    let library = unsafe { Library::open(&path) }?;
    if mode == "bench-sealed" {
        let warmup: u64 = std::env::var("N6_WARMUP").map_or(Ok(20), |value| value.parse()).map_err(|_| "预热帧数不合法")?;
        let repeats: u64 = std::env::var("N6_REPEATS").map_or(Ok(5), |value| value.parse()).map_err(|_| "轮数不合法")?;
        if warmup >= script.frames || repeats == 0 { return Err("没有计时帧或轮数为零".into()); }
        let mut rounds = Vec::new();
        let mut prepared = None;
        for _ in 0..repeats {
            let mut native = unsafe { Session::new(program, &image, &library) }?;
            let (frames, empty) = prepared.get_or_insert_with(|| (
                inputs.iter().map(|events| native.prepare_inputs(events)).collect::<Vec<_>>(),
                native.prepare_inputs(&[]),
            ));
            if let Some(target) = &kickoff { native.root(target, script.budget, script.fuel).map_err(|failure| fault(&failure).to_string())?; }
            let mut start = Instant::now();
            for index in 0..script.frames {
                if index == warmup { start = Instant::now(); }
                let input = frames.get(index as usize).unwrap_or(empty);
                native.step_prepared(&systems, input, script.budget, script.fuel).map_err(|failure| fault(&failure).to_string())?;
                if let Some(failure) = native.views(&views, script.budget, script.fuel).first() { return Err(fault(failure).to_string()); }
            }
            rounds.push(start.elapsed().as_nanos());
            if native.interpreted_segments != 0 { return Err("封闭计时进入了解释段".into()); }
        }
        println!("{}", json!({"native_ns":rounds,"warmup":warmup,"timed":script.frames-warmup,"interpreted_segments":0}));
        return Ok(());
    }
    if shared {
        // 装载时优化：`MID_PASSES=none` 用执行形降级的字节码。
        // `FAUX_VM_CACHE` 指定字节码缓存目录时先查缓存。
        let (plan, _) = loaded.published_backend().ok_or("缺冻结入口计划")?;
        let plan = &image.interpret_bridged(plan);
        let mut code = match faux_vm::Passes::from_env() {
            Some(passes) => {
                let start = Instant::now();
                let native = native_regions(plan);
                let (code, report, hit) = match std::env::var_os("FAUX_VM_CACHE") {
                    Some(dir) => faux_vm::compile_cached_beside(program, passes, faux_vm::Budget::default(), &native, Path::new(&dir))?,
                    None => {
                        let (code, report) = faux_vm::compile_beside(program, passes, faux_vm::Budget::default(), &native)?;
                        (code, report, false)
                    }
                };
                eprintln!("{}", json!({"load_optimized": report.optimized.len(), "load_kept": report.kept,
                    "load_work": report.work, "load_cache_hit": hit, "load_ms": start.elapsed().as_millis()}));
                code
            }
            None => faux_vm::compile(program)?,
        };
        // 会话编号本体段在前：本体身份沿用镜像构建时的编号，模组新增的接在后面。
        if let Some(base) = image.base_ids() {
            code.set_base_ids(base.clone());
        }
        let table = MixedTable { program, image: &image, library: Rc::new(library), sites: image.sites.clone().into() };
        if mode == "bench-shared" {
            return bench_shared(&code, &table, plan, &script, &systems, &views, kickoff.as_deref(), &inputs);
        }
        let session = unsafe { table.session(&code, plan) }?;
        if matches!(mode.as_str(), "compare-shared" | "compare-mixed") {
            return compare_shared(session, program, &script, &systems, &views, kickoff.as_deref(), &inputs, controls);
        }
        println!("共享世界冻结入口链接通过：{}", plan.entries.len());
        return Ok(());
    }
    let mut oracle = Oracle::new(program)?;
    let mut native = unsafe { Session::new(program, &image, &library) }?;
    let prepared = inputs.iter().map(|events| native.prepare_inputs(events)).collect::<Vec<_>>();
    let empty = native.prepare_inputs(&[]);
    let meter = || FrameMeter {
        budget: script.budget,
        fuel: script.fuel,
    };
    if let Some(target) = kickoff {
        let expected = oracle.root(&target, 0, false, meter())?;
        let actual = native.root(&target, script.budget, script.fuel);
        if actual != expected {
            return Err(format!(
                "开局故障不一致：{:?} ≠ {:?}",
                actual.as_ref().err().map(fault),
                expected.as_ref().err().map(fault)
            ));
        }
        if let Err(failure) = actual {
            return Err(format!("开局调用故障：{}", fault(&failure)));
        }
    }
    let warmup = std::env::var("N6_WARMUP")
        .ok()
        .map(|value| value.parse::<u64>().map_err(|_| "预热帧数不合法"))
        .transpose()?
        .unwrap_or(0);
    let mut frames = 0;
    let mut timed = 0;
    let mut native_ns = 0;
    let mut oracle_ns = 0;
    let mut native_view_ns = 0;
    let mut oracle_view_ns = 0;
    let mut failure = None;
    let mut controls = controls.into_iter();
    let mut advance = false;
    let mut snapshots = 0;
    'compare: loop {
        if advance {
            let attempt = frames + 1;
            let input = inputs.get(native.frame() as usize).map_or(&[][..], Vec::as_slice);
            let oracle_input = input.to_vec();
            let start = Instant::now();
            let frame = prepared.get(native.frame() as usize).unwrap_or(&empty);
            let actual = native.step_prepared(&systems, frame, script.budget, script.fuel);
            let native_elapsed = start.elapsed().as_nanos();
            let start = Instant::now();
            let expected = oracle.step(&systems, oracle_input, meter())?;
            let oracle_elapsed = start.elapsed().as_nanos();
            if attempt > warmup {
                native_ns += native_elapsed;
                oracle_ns += oracle_elapsed;
                timed += 1;
            }
            if actual.as_ref().err() != expected.as_ref().err() {
                return Err(format!(
                    "第 {attempt} 次尝试故障不一致：{:?} ≠ {:?}",
                    actual.as_ref().err().map(fault),
                    expected.as_ref().err().map(fault)
                ));
            }
            if let Ok(segments) = expected
                && !views.is_empty()
            {
                let start = Instant::now();
                let mut view = oracle.clone();
                view.frame -= 1;
                let mut view_faults = vec![];
                for (index, target) in views.iter().enumerate() {
                    if let Err(failure) =
                        view.root(target, segments + index as u64, true, meter())?
                    {
                        view_faults.push(failure);
                    }
                }
                oracle.output = view.output;
                oracle.overlay = view.overlay;
                if attempt > warmup {
                    oracle_view_ns += start.elapsed().as_nanos();
                }
                let start = Instant::now();
                let actual = native.views(&views, script.budget, script.fuel);
                if attempt > warmup {
                    native_view_ns += start.elapsed().as_nanos();
                }
                if actual != view_faults {
                    return Err(format!("第 {attempt} 次尝试表现域故障不一致"));
                }
            }
            failure = actual.err();
            frames += 1;
        }
        snapshots += 1;
        let attempt = frames;
        if native.frame() != oracle.frame {
            return Err(format!("第 {attempt} 次尝试帧号不同"));
        }
        for name in program.config.resources.keys() {
            let expected = oracle
                .world
                .read(&Place {
                    root: Root::Resource(name.clone()),
                    path: vec![],
                })
                .unwrap();
            let got = native.resource(name);
            if got != expected {
                return Err(format!(
                    "第 {attempt} 次尝试资源 {name}：{got} ≠ {expected}"
                ));
            }
        }
        if native.entities() != oracle.world.entity_snapshot() {
            return Err(format!("第 {attempt} 次尝试实体不同"));
        }
        if native.events != oracle.events || native.task_count() != oracle.task_count() {
            return Err(format!("第 {attempt} 次尝试事件或任务存量不同"));
        }
        if native.output != oracle.output
            || native.log != oracle.log
            || native.overlay != oracle.overlay
        {
            return Err(format!("第 {attempt} 次尝试含未接入的外壳观察"));
        }
        if advance && script.frames >= 100 && attempt % 100 == 0 {
            eprintln!("已核对 {attempt} 帧");
        }
        if failure.is_none() && frames < script.frames {
            advance = true;
            continue;
        }
        advance = loop {
            match controls.next() {
                Some(Control::BadLoad) => {
                    if load_modules(vec![], 1, &script).is_ok() {
                        return Err("无效的新程序未遭拒绝".into());
                    }
                }
                Some(Control::Snapshot) => break false,
                Some(Control::Retry) => break failure.is_some(),
                None => break 'compare,
            }
        };
    }
    if let Some((fast, checked)) = native.interpreter_calls() {
        fs::write(output.join("interpreter-calls.json"), serde_json::to_vec_pretty(&json!({
            "fast_vm_boundary_calls": fast, "exec_calls": checked,
        })).unwrap()).map_err(|error| format!("无法写入解释入口次数：{error}"))?;
    }
    println!(
        "{}",
        json!({"attempts":frames,"snapshots":snapshots,"committed":native.frame(),"fault":failure.as_ref().map(fault),"native_ns":native_ns,"oracle_ns":oracle_ns,"native_frame_ns":native_ns+native_view_ns,"oracle_frame_ns":oracle_ns+oracle_view_ns,"native_regions":image.symbols.len(),"interpreted_segments":native.interpreted_segments,"timed_frames":timed,"warmup_frames":warmup})
    );
    Ok(())
}
fn main() -> std::process::ExitCode {
    // N6_ASSUME_TRAP=1：区域代码带断言陷阱降级，核对已证明的断言与省去的访问检查在本次负载上零触发。
    let outcome = if std::env::var("N6_ASSUME_TRAP").as_deref() == Ok("1") {
        faux_native::program::with_assume_traps(run)
    } else {
        run()
    };
    match outcome {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn region_source_keeps_generated_code_when_unset() {
        let generated = Some(("/* hdr */", "/* gen */".to_owned()));
        assert_eq!(region_source_from(generated.clone(), None).unwrap(), generated);
        assert_eq!(region_source_from(None, None).unwrap(), None);
    }

    #[test]
    fn region_source_replaces_only_c_body_and_preserves_header() {
        let path = std::env::temp_dir().join(format!(
            "faux-region-hook-test-{}.c",
            std::process::id()
        ));
        fs::write(&path, "/* custom probe */").unwrap();
        let replaced = region_source_from(
            Some(("/* hdr */", "/* gen */".to_owned())),
            Some(path.as_os_str()),
        )
        .unwrap();
        fs::remove_file(&path).unwrap();
        assert_eq!(replaced, Some(("/* hdr */", "/* custom probe */".to_owned())));
    }

    #[test]
    fn region_source_rejects_override_without_hosted_entries_or_missing_file() {
        let missing = std::env::temp_dir().join("faux-region-hook-nonexistent.c");
        let no_hosted = region_source_from(None, Some(missing.as_os_str())).unwrap_err();
        assert!(no_hosted.contains("没有托管区域入口"), "{no_hosted}");
        let bad_file = region_source_from(
            Some(("/* hdr */", "/* gen */".to_owned())),
            Some(missing.as_os_str()),
        )
        .unwrap_err();
        assert!(bad_file.contains("无法读取替换件"), "{bad_file}");
    }
}
