use faux_exec::{
    abi::Layout,
    ir::{Op, Program},
    model::{Place, Root},
    number::Number,
    reference::{Event, ExecutionFault, FrameMeter, Session as Oracle},
};
use faux_native::program::{
    lower, lower_alternate, lower_patchable, lower_static,
    publication::{audit_session_tables, lower_session_tables},
    run::{Library, Session, ValueVmCode},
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
    time::Instant,
};

fn read(path: &Path) -> Result<String, String> {
    fs::read_to_string(path).map_err(|error| format!("无法读取 {}：{error}", path.display()))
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
fn run() -> Result<(), String> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let [mode, directory, script, output, modules @ ..] = args.as_slice() else {
        return Err("用法：program audit|compare|compare-mixed|emit|emit-static|emit-static-alt|facts|audit-entries 制品目录 脚本 输出目录 [--baseline 本体制品目录] 本体模块… [--mods 模组模块…]".into());
    };
    if !matches!(
        mode.as_str(),
        "audit"
            | "compare"
            | "compare-mixed"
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
    let (baseline_dir, modules) = if matches!(mode.as_str(), "audit-entries" | "compare-mixed") {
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
        && !matches!(mode.as_str(), "facts" | "audit-entries" | "compare-mixed")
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
    let (mixed_image, value_vm) = if let Some(baseline_dir) = baseline_dir {
        let base = modules[..hosts]
            .iter()
            .map(|pkg| {
                serde_json::from_str(&read(&Path::new(baseline_dir).join(format!("{pkg}.json")))?)
                    .map_err(|error| format!("本体制品格式不符：{error}"))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let base_link = link_modules(base.clone(), hosts, None)?;
        let baseline = load_modules(base, hosts, &script)?;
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
        let mut image = if hosts == modules.len() {
            lower(&baseline.program, &roots)?
        } else {
            lower_patchable(&baseline.program, &roots)?
        };
        let table = lower_session_tables(&baseline, &loaded, &roots, &image)?;
        let mut folded_constants = BTreeMap::new();
        for (name, decl) in &base_link.decls {
            let nodes = decl
                .default_nodes
                .iter()
                .chain(decl.body.iter().flat_map(|body| &body.nodes));
            for node in nodes {
                let op = serde_json::to_value(&node.op).unwrap();
                if let (Some(pkg), Some(constant)) = (
                    op["constant"]["id"]["pkg"].as_str(),
                    op["constant"]["id"]["name"].as_str(),
                ) {
                    let id = format!("{pkg}::{constant}");
                    let initial = base_link.decls[&id].initial.as_ref().ok_or("常量缺初值")?;
                    folded_constants.insert(
                        (name.clone(), node.key.clone()),
                        (id, initial.value.to_string()),
                    );
                }
            }
        }
        let audit = audit_session_tables(
            &baseline,
            &mut loaded,
            &image,
            &table,
            &domains,
            &folded_constants,
        )?;
        let value_vm = ValueVmCode::prepare(&loaded)?;
        let (fast, checked): (Vec<_>, Vec<_>) = audit.plan.entries.iter()
            .filter(|(_, binding)| matches!(binding, faux_exec::abi::Binding::CheckedCode(_)))
            .map(|(entry, _)| entry)
            .partition(|entry| value_vm.contains(&entry.region));
        let mut report = serde_json::to_value(&audit).unwrap();
        report["fast_vm"] = json!(fast);
        report["exec"] = json!(checked);
        let output = Path::new(output);
        fs::create_dir_all(output).map_err(|error| format!("无法创建审计目录：{error}"))?;
        fs::write(
            output.join("entries.json"),
            serde_json::to_vec_pretty(&report).unwrap(),
        )
        .map_err(|error| format!("无法写入入口计划：{error}"))?;
        let text = audit.summary() + &format!(
            "快速 VM（无世界依赖）{}：{}\nexec（其余解释入口）{}：{}\n",
            fast.len(), fast.iter().map(|entry| entry.region.as_str()).collect::<Vec<_>>().join("、"),
            checked.len(), checked.iter().map(|entry| entry.region.as_str()).collect::<Vec<_>>().join("、"),
        );
        fs::write(output.join("entries.txt"), &text)
            .map_err(|error| format!("无法写入入口摘要：{error}"))?;
        if mode == "audit-entries" {
            print!("{text}");
            return Ok(());
        }
        use faux_exec::abi::Binding;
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
        image.append_table(table.image);
        (Some(image), Some(value_vm))
    } else {
        (None, None)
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
    if cfg!(target_vendor = "apple") {
        clang.arg("-dynamiclib");
    } else {
        clang.arg("-shared");
    }
    if cfg!(windows) {
        for index in image.symbols.values() {
            clang.arg("-Xlinker").arg(format!("/EXPORT:region{index}"));
        }
        if mode == "compare-mixed" {
            clang.args(["-Xlinker", "/EXPORT:n6_region_load", "-Xlinker", "/EXPORT:n6_region_store", "-Xlinker", "/EXPORT:n6_region_read4"]);
        }
    } else {
        clang.arg("-fPIC");
    }
    if !clang
        .arg(ll)
        .arg("-o")
        .arg(&dylib)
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
    let mut oracle = Oracle::new(program)?;
    let mut native = unsafe {
        if let Some(value_vm) = &value_vm {
            Session::new_mixed(&loaded, &image, &library, value_vm)
        } else {
            Session::new(program, &image, &library)
        }
    }?;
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
            let input = inputs
                .get(native.frame() as usize)
                .cloned()
                .unwrap_or_default();
            let oracle_input = input.clone();
            let start = Instant::now();
            let actual = native.step(&systems, input, script.budget, script.fuel);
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
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            std::process::ExitCode::FAILURE
        }
    }
}
