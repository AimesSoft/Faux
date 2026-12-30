use faux::{SourceFile, build, core, emit, run::Session};
use faux_pipeline::{Script, load_modules};
#[cfg(any(feature = "jit", feature = "aot"))]
mod jit;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, env, fs, path::Path};
use std::{
    io::{BufRead, BufReader, Write},
    process::{Command, Stdio},
};

fn file(name: &str, text: String, is_mod: bool) -> SourceFile {
    SourceFile {
        path: format!("{name}.fox"),
        text,
        is_mod,
    }
}

struct Random(u64);
impl Random {
    fn pick(&mut self, bound: u64) -> u64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1);
        (self.0 >> 32) % bound
    }
    fn expr(&mut self, ty: &str, depth: u64) -> String {
        if ty == "bool" {
            return format!(
                "({} < {})",
                self.expr("i32", depth),
                self.expr("i32", depth)
            );
        }
        if depth == 0 || self.pick(3) == 0 {
            let number = self.pick(27);
            return if ty == "fix" {
                format!("{number}.5")
            } else {
                number.to_string()
            };
        }
        let operator = ["+", "-", "*"][self.pick(3) as usize];
        format!(
            "({} {operator} {})",
            self.expr(ty, depth - 1),
            self.expr(ty, depth - 1)
        )
    }
}

fn generate(seed: u64) -> Vec<SourceFile> {
    if env::var_os("FAUX_EXTENDED").is_some() {
        return extended(seed);
    }
    let mut random = Random(seed);
    let family = seed % 12;
    let ty = match family {
        1 => "Wrap<i8>",
        2 => "Sat<i8>",
        3 => "fix",
        _ => "i32",
    };
    let expr = random.expr(ty, 3);
    let guard = random.expr("bool", 2);
    let mut modules = Vec::new();
    let mut decl = String::new();
    let body = match family {
        0..=3 => format!("if {guard} {{ out.n += {expr} }} else {{ out.n -= {expr} }}"),
        4 => {
            format!("var seq = [{expr}, 1]; alias item = seq[0]; item += 1; out.n += seq[0]")
        }
        5 => format!("var seq = [{expr}]; alias item = seq[0]; seq = [2]; out.n = item"),
        6 => {
            decl =
                "task later(value:i32) { defer { out.n += value }; yield; out.n += 1 }"
                    .into();
            format!("start later({expr})")
        }
        7 => {
            decl = "struct Pulse { value:i32 }; impl Event for Pulse {}\nsystem recv in p after step { for msg in events::<Pulse>() { out.n += msg.value } }".into();
            format!("emit(Pulse {{ value:{expr} }})")
        }
        8 => {
            decl = "fn adjust(value:i32) -> i32 { #amount (value + 1) }".into();
            for (name, advice) in [
                ("alpha", "around(value) { next(value) + 2 }"),
                ("beta", "replace(value) { value * 3 }"),
            ] {
                modules.push(file(
                    name,
                    format!(
                        "module {name} : sim\nuse sample.*\npatch change on adjust {{ {advice} }}"
                    ),
                    true,
                ));
            }
            if random.pick(2) == 0 {
                modules.reverse();
            }
            format!("out.n = adjust({expr})")
        }
        9 => {
            decl = "fn fail<T>(item:T) -> i32 { let zero = 0; 1 / zero }".into();
            format!("out.n += {expr}; out.n = fail(out.n)")
        }
        10 => format!(
            "var table:Map<i32,i32> = Map(); table[1] = {expr}; alias item = table[1]; item += 2; out.n += table[1]"
        ),
        11 => {
            decl = "enum Mood { Awake }\nfn mood() -> Mood { Mood.Awake }\nfn score(m:Mood) -> i32 { match m { Mood.Awake => 1 } }\nfn adjust(value:i32) -> i32 { let raw = score(mood()); raw + value }".into();
            modules.push(file("addon", "module addon : sim\nuse sample.*\nextend Mood { Busy else Mood.Awake }\npatch active on mood { replace() { Mood.Busy } }\npatch busy on score at match Mood { case Mood.Busy { 3 } }\npatch inside on adjust at init raw { map(result) { result + host.value } }".into(), true));
            format!("out.n += adjust({expr})")
        }
        _ => unreachable!(),
    };
    modules.insert(0, file("sample", format!("module sample : sim; use std.game.*\nphase p\nstruct OutState {{ n:{ty}, stamp:i32 }}; var out: OutState = default\n{decl}\nsystem step in p {{\nout.stamp = {seed}\n{body}\n}}"), false));
    modules
}

fn extended(seed: u64) -> Vec<SourceFile> {
    let variant = seed / 3;
    let mut random = Random(variant);
    let mut mods = vec![];
    let (ty, decl, body) = match seed % 3 {
        0 => {
            let mut body = String::new();
            for index in 0..variant % 8 {
                let value = random.pick(31);
                body += &format!("let entity{index} = spawn(Cell {{ n:{value} }})\n");
            }
            let delta = random.pick(17);
            body += &format!(
                "var total = 0\nfor (_,cell) in query1::<&Cell>() {{ cell.n += {delta}; total += cell.n }}\nout.n = total"
            );
            ("i32", "struct Cell { n:i32 }; impl Component for Cell {}", body)
        }
        1 => {
            let unit = "0.00000000023283064365386962890625";
            let edge = if variant % 2 != 0 {
                "(-2147483647.0 - 1.0)".to_owned()
            } else if (variant / 140) % 2 == 0 {
                "2147483647.99999999976716935634613037109375".to_owned()
            } else {
                format!("(2147483647.0 + (1.0 - {unit}))")
            };
            let expr = match (variant / 2) % 7 {
                0 => format!("value + {unit}"),
                1 => format!("value - {unit}"),
                2 => "value * -1.0".into(),
                3 => format!("value * {unit}"),
                4 => "value * 1.00000000023283064365386962890625".into(),
                5 => format!("value << {}", variant % 65),
                _ => format!("value >> {}", variant % 65),
            };
            (
                "fix",
                "",
                format!("let value:fix = {edge}; out.n = {expr}"),
            )
        }
        _ => {
            let group = variant / 6;
            let layers = [
                ("alpha", format!("v + {}", group % 17 + 1)),
                ("beta", "v * 3".into()),
                ("gamma", "1 - v".into()),
            ];
            let order = [
                [0, 1, 2],
                [0, 2, 1],
                [1, 0, 2],
                [1, 2, 0],
                [2, 0, 1],
                [2, 1, 0],
            ][(variant % 6) as usize];
            for index in order {
                let (name, expr) = &layers[index];
                mods.push(file(name, format!("module {name} : sim\nuse sample.*\npatch change on score at #amount {{ map(v) {{ {expr} }} }}"), true));
            }
            (
                "i32",
                "fn score(x:i32) -> i32 { #amount (x + 1) }",
                format!("out.n = score({})", group % 997),
            )
        }
    };
    let stamp = if seed % 3 == 2 { variant / 6 } else { seed };
    mods.insert(0, file("sample", format!("module sample : sim; use std.game.*\nphase p\nstruct OutState {{ n:{ty}, stamp:i32 }}; var out: OutState = default\n{decl}\nsystem step in p {{ out.stamp = {stamp}\n{body}\n}}"), false));
    mods
}

fn fast_check(program: &faux_exec::ir::Program, frames: u64) -> Result<(), String> {
    use faux_exec::{
        model::{Place, Root},
        reference::{FrameMeter, Session},
    };
    let code = faux_vm::compile(program)?;
    let mut fast = code.simulation();
    let mut oracle = Session::new(program)?;
    let mut systems = vec!["sample::step".to_string()];
    if program.regions.contains_key("sample::recv") {
        systems.push("sample::recv".into());
    }
    let meter = || FrameMeter {
        budget: 10000000,
        fuel: 5000000,
    };
    for _ in 0..frames {
        let result = fast.step::<true>(&systems, vec![], meter())?;
        let expected = oracle.step(&systems, vec![], meter())?;
        let actual = result.map_err(|fault| (fault.kind, fault.frame, fault.segment, fault.site));
        let expected =
            expected.map_err(|fault| (fault.kind, fault.frame, fault.segment, fault.site));
        let resources = program
            .config
            .resources
            .keys()
            .map(|name| {
                (
                    name.clone(),
                    oracle
                        .world
                        .read(&Place {
                            root: Root::Resource(name.clone()),
                            path: vec![],
                        })
                        .unwrap(),
                )
            })
            .collect();
        let events = |values: &[faux_exec::reference::Event]| {
            values
                .iter()
                .map(|event| json!([event.layout, event.value]))
                .collect::<Vec<_>>()
        };
        let left = json!([
            fast.frame(),
            fast.resources(),
            fast.entities(),
            events(&fast.events()),
            fast.task_count(),
            fast.log,
            fast.output,
            fast.overlay
        ]);
        let right = json!([
            oracle.frame,
            Value::Object(resources),
            oracle.world.entity_snapshot(),
            events(&oracle.events),
            oracle.task_count(),
            oracle.log,
            oracle.output,
            oracle.overlay
        ]);
        if actual != expected || !same(&left, &right) {
            return Err(format!("状态不同：{actual:?} {expected:?} {left} {right}"));
        }
        if expected.is_err() {
            break;
        }
    }
    Ok(())
}

fn observe(files: &[SourceFile], dir: &Path, frames: u64) -> Value {
    let code = match build(files) {
        Ok(built) => built.code,
        Err(errors) => return json!({"reject":errors}),
    };
    let mut session = Session::new(code, &[]).unwrap();
    let mut reference = Vec::new();
    for _ in 0..frames {
        let ok = session.step(vec![]);
        reference.push(serde_json::from_str::<Value>(&session.snapshot()).unwrap());
        if !ok {
            break;
        }
    }
    let mut fast = None;
    let pipeline = (|| -> Result<_, String> {
        emit::write(files, dir)?;
        let artifacts = files
            .iter()
            .map(|source| {
                let name = source.text.split_whitespace().nth(1).unwrap();
                core::decode(&fs::read_to_string(dir.join(format!("{name}.json"))).unwrap())
            })
            .collect::<Result<_, _>>()?;
        let script: Script = serde_json::from_value(json!({"frames":frames})).unwrap();
        let mut loaded = load_modules(
            artifacts,
            files.iter().filter(|file| !file.is_mod).count(),
            &script,
        )?;
        if env::var_os("FAUX_CHECK_TYPED_VM").is_some() {
            fast = Some(fast_check(&loaded.program, frames));
        }
        let mut snapshots = Vec::new();
        loaded.run(&script, |frame| snapshots.push(frame))?;
        Ok(snapshots)
    })();
    match pipeline {
        Ok(actual) => json!({"reference":reference,"pipeline":actual,"fast":fast}),
        Err(error) => json!({"reference":reference,"error":error}),
    }
}

fn fault(value: &Value) -> Value {
    if value.is_null() {
        return Value::Null;
    }
    let site = value.get("semanticSite").expect("故障缺少语义位点");
    json!([
        &value.as_object().unwrap()["kind"],
        &value.as_object().unwrap()["frame"],
        &value.as_object().unwrap()["segment"],
        site
    ])
}
fn normalized(mut value: Value) -> Value {
    for frame in value.as_array_mut().unwrap() {
        frame["fault"] = fault(&frame.as_object().unwrap()["fault"]);
        frame["viewErrors"] = json!(
            frame["viewErrors"]
                .as_array()
                .unwrap()
                .iter()
                .map(fault)
                .collect::<Vec<_>>()
        );
    }
    value
}
fn decimal(value: &serde_json::Number) -> (String, i64) {
    let text = value.to_string();
    let (mantissa, exponent) = text
        .split_once(['e', 'E'])
        .map_or((text.as_str(), 0), |(digits, power)| {
            (digits, power.parse::<i64>().unwrap())
        });
    let scale = mantissa
        .split_once('.')
        .map_or(0, |(_, fraction)| fraction.len() as i64);
    let digits = mantissa.trim_start_matches('-').replace('.', "");
    let digits = digits.trim_start_matches('0');
    if digits.is_empty() {
        return ("0".into(), 0);
    }
    let trimmed = digits.trim_end_matches('0');
    (
        format!(
            "{}{trimmed}",
            if mantissa.starts_with('-') { "-" } else { "" }
        ),
        exponent - scale + (digits.len() - trimmed.len()) as i64,
    )
}
fn same(left: &Value, right: &Value) -> bool {
    if left == right {
        return true;
    }
    match (left, right) {
        (Value::Number(left), Value::Number(right)) => decimal(left) == decimal(right),
        (Value::Array(left), Value::Array(right)) => {
            left.len() == right.len()
                && left
                    .iter()
                    .zip(right)
                    .all(|(left, right)| same(left, right))
        }
        (Value::Object(left), Value::Object(right)) => {
            left.len() == right.len()
                && left
                    .iter()
                    .all(|(key, value)| right.get(key).is_some_and(|other| same(value, other)))
        }
        _ => false,
    }
}
fn classify(result: &Value) -> String {
    if result.get("reject").is_some() {
        return "reject".into();
    }
    if let Some(error) = result.get("error") {
        return format!("load:{error}");
    }
    let left = normalized(result["reference"].clone());
    let right = normalized(result["pipeline"].clone());
    if same(&left, &right) {
        return "equal".into();
    }
    for (before, after) in left
        .as_array()
        .unwrap()
        .iter()
        .zip(right.as_array().unwrap())
    {
        if !same(before, after) {
            let keys = before
                .as_object()
                .unwrap()
                .keys()
                .chain(after.as_object().unwrap().keys())
                .filter(|key| match (before.get(key), after.get(key)) {
                    (Some(left), Some(right)) => !same(left, right),
                    _ => true,
                })
                .collect::<std::collections::BTreeSet<_>>();
            return format!("diff:{keys:?}");
        }
    }
    "diff:帧数".into()
}
fn main() {
    let args: Vec<_> = env::args().skip(1).collect();
    let dir = Path::new(&args[0]);
    fs::create_dir_all(dir).unwrap();
    if args[1] == "replay" {
        let files: Vec<_> = args[2..]
            .iter()
            .enumerate()
            .map(|(index, path)| SourceFile {
                path: path.clone(),
                text: fs::read_to_string(path).unwrap(),
                is_mod: index != 0,
            })
            .collect();
        println!("{}", observe(&files, dir, 3));
        return;
    }
    let start: u64 = args[1].parse().unwrap();
    let end = args[2].parse().unwrap();
    #[cfg(any(feature = "jit", feature = "aot"))]
    if env::var_os("FAUX_NATIVE_BATCH").is_some() {
        jit::batch(dir, start, end);
        return;
    }
    if let Some(binary) = env::var_os("FAUX_FRONT_ONLY") {
        let mut child = Command::new(binary)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        let mut output = BufReader::new(child.stdout.take().unwrap());
        let mut counts = BTreeMap::new();
        for seed in start..end {
            let files = generate(seed);
            let rust = build(&files).is_ok();
            let mut args = vec!["check".to_owned()];
            for file in &files {
                let path = dir.join(&file.path);
                fs::write(&path, &file.text).unwrap();
                if file.is_mod {
                    args.push("--mod".into());
                }
                args.push(path.display().to_string());
            }
            writeln!(input, "{}", args.join("\t")).unwrap();
            input.flush().unwrap();
            let mut status = None;
            loop {
                let mut line = String::new();
                assert_ne!(output.read_line(&mut line).unwrap(), 0, "前端提前退出");
                let line = line.trim_end();
                if line == "END" {
                    break;
                }
                if let Some(number) = line.strip_prefix("STATUS ") {
                    status = Some(number.parse::<u32>().unwrap());
                }
            }
            let lean = status.expect("前端未给出状态");
            *counts.entry(format!("{rust}:{lean}")).or_insert(0u64) += 1;
            if rust != (lean == 0) {
                println!("{}", json!({"seed":seed,"rust":rust,"lean":lean}));
            }
        }
        drop(input);
        assert!(child.wait().unwrap().success(), "前端批处理失败");
        println!("{}", json!({"start":start,"end":end,"counts":counts}));
        return;
    }
    let mut counts = BTreeMap::new();
    let mut hashes = env::var_os("FAUX_ARCH_HASH")
        .map(|path| std::io::BufWriter::new(fs::File::create(path).unwrap()));
    let mut core = env::var_os("FAUX_CORE_BATCH").map(|path| {
        let mut child = Command::new(path)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let input = child.stdin.take().unwrap();
        let output = BufReader::new(child.stdout.take().unwrap());
        fs::write(
            dir.join("script.json"),
            r#"{"frames":3,"inputs":[],"budget":10000000,"fuel":5000000,"depth":1024}"#,
        )
        .unwrap();
        (child, input, output)
    });
    for seed in start..end {
        let files = generate(seed);
        let mut result = observe(&files, dir, 3);
        if let Some(output) = hashes.as_mut() {
            let mut row = vec![seed.to_string()];
            for engine in ["reference", "pipeline"] {
                let frames = normalized(result.as_object().unwrap()[engine].clone());
                let bytes = serde_json::to_vec(&frames).unwrap();
                row.push(format!("{:x}", Sha256::digest(bytes)));
            }
            writeln!(output, "{}", row.join(" ")).unwrap();
        }
        let mut key = classify(&result);
        if let Some((_, input, output)) = &mut core
            && result.get("pipeline").is_some()
        {
            let paths = std::iter::once(dir.join("script.json")).chain(
                files
                    .iter()
                    .map(|source| dir.join(&source.path).with_extension("json")),
            );
            writeln!(
                input,
                "{}",
                paths
                    .map(|path| path.display().to_string())
                    .collect::<Vec<_>>()
                    .join("\t")
            )
            .unwrap();
            input.flush().unwrap();
            let mut frames = Vec::new();
            let mut error = None;
            loop {
                let mut line = String::new();
                assert_ne!(output.read_line(&mut line).unwrap(), 0, "Lean 提前退出");
                if line.trim_end() == "END" {
                    break;
                }
                let frame: Value = serde_json::from_str(&line).unwrap();
                if let Some(message) = frame.get("error") {
                    error = Some(message.clone());
                } else {
                    frames.push(frame);
                }
            }
            if let Some(message) = error {
                key = format!("{key}|lean:{message}");
                result["leanError"] = message;
            } else {
                let actual = normalized(json!(frames));
                let reference = same(&normalized(result["reference"].clone()), &actual);
                let pipeline = same(&normalized(result["pipeline"].clone()), &actual);
                if !reference || !pipeline {
                    key = format!("{key}|lean:{reference}/{pipeline}");
                    result["lean"] = json!(frames);
                }
            }
        }
        if let Some(error) = result["fast"].get("Err") {
            key = format!(
                "{key}|vm:{}",
                error.as_str().unwrap().split('：').next().unwrap()
            );
        }
        let count = counts.entry(format!("{}:{key}", seed % 12)).or_insert(0u64);
        if *count == 0 && (key != "equal" || end - start == 1) {
            println!(
                "{}",
                json!({"seed":seed,"class":key,"sources":files.iter().map(|source| [&source.path,&source.text]).collect::<Vec<_>>(),"outputs":result})
            );
        }
        *count += 1;
    }
    if let Some((mut child, input, _)) = core {
        drop(input);
        assert!(child.wait().unwrap().success(), "Lean 批处理失败");
    }
    if let Some(output) = hashes.as_mut() {
        output.flush().unwrap();
    }
    println!("{}", json!({"start":start,"end":end,"counts":counts}));
}
