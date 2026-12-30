use faux::{SourceFile, build, run::Session};
mod live;
mod syntax;

struct Random(u64);

impl Random {
    fn pick(&mut self, limit: u64) -> u64 {
        self.0 = self.0.wrapping_add(0x9e3779b97f4a7c15);
        let mut bits = self.0;
        bits = (bits ^ (bits >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        bits = (bits ^ (bits >> 27)).wrapping_mul(0x94d049bb133111eb);
        (bits ^ (bits >> 31)) % limit
    }

    fn number(&mut self, depth: usize) -> String {
        if depth == 0 || self.pick(4) == 0 {
            return self.pick(256).to_string();
        }
        let left = self.number(depth - 1);
        let right = self.number(depth - 1);
        let op = ["+", "-", "*", "/", "%"][self.pick(5) as usize];
        format!("({left} {op} {right})")
    }
}

fn source(path: &str, text: String, is_mod: bool) -> SourceFile {
    SourceFile {
        path: path.into(),
        text,
        is_mod,
    }
}

fn generate(seed: u64) -> (Vec<SourceFile>, bool) {
    let mut random = Random(seed);
    let value = random.number(3);
    let offset = random.pick(1_000_000);
    let mut body = format!(
        "module sample : sim; use std.game.*\nphase tick\nstruct Signal {{ value: i32 }}\nstruct CounterState {{ value: i32 }}; var counter: CounterState = default\nfn adjust(arg: i32) -> i32 {{ #amount (arg + {offset}) }}\nsystem advance in tick {{\nfor signal in inputs::<Signal>() {{ counter.value += signal.value }}\ncounter.value += adjust({value})\n}}\n"
    );
    let mut extras = Vec::new();
    if random.pick(3) == 0 {
        body.push_str("enum Mode { Idle, Busy }\nstruct Item { value: i32 }; impl Component for Item {}\ntask later() { yield\ncounter.value += 1 }\nsystem queue in tick after advance { start later()\nfor (_, item) in query1::<Item>() { counter.value += item.value } }\n");
        extras.push(source("addon.fox", format!("module addon : sim\nuse sample.*\nextend Mode {{ Pause else Mode.Idle }}\npatch change on adjust at expr #amount {{ add {} }}\n", random.pick(12)), true));
    }
    if random.pick(6) == 0 {
        extras.push(source(
            "data.fox",
            include_str!("../../bench/stream/base/data.fox")
                .replace("value: 8", &format!("value: {}", random.pick(200))),
            false,
        ));
    }
    if random.pick(6) == 0 {
        let block = include_str!("../../docs/src/tour/values-and-variables.md")
            .split_once("```fx\n")
            .unwrap()
            .1
            .split_once("```")
            .unwrap()
            .0;
        extras.push(source(
            "core.fox",
            include_str!("../../std/core.fox").into(),
            false,
        ));
        extras.push(source(
            "values.fox",
            block.replace("= 100", &format!("= {}", random.pick(200))),
            false,
        ));
    }
    let mutation = random.pick(32);
    body = match mutation {
        0 => body.replacen("phase tick", "phase", 1),
        1 => body.replacen("arg: i32", "arg: bool", 1),
        2 => body.replacen("signal.value", "unknown.value", 1),
        3 => body.replacen("phase tick", "phase phase tick", 1),
        4 => body.replacen("phase tick", "tick phase", 1),
        5 => body.replacen("arg: i32", "arg: inout i32", 1),
        6 => body.replacen("struct Signal { value: i32 }", "", 1),
        7 => {
            extras.push(source(
                "mistarget.fox",
                "module mistarget : sim\nuse sample.*\npatch boost on nowhere { add 1 }".into(),
                true,
            ));
            body
        }
        _ => body,
    };
    extras.insert(0, source("sample.fox", body, false));
    (extras, mutation < 8)
}

fn state(snapshot: &str) -> (&str, &str) {
    let (frame, rest) = snapshot.split_once(",\"fault\":").unwrap();
    (frame, rest.split_once(",\"resources\":").unwrap().1)
}

fn check(seed: u64) -> Result<(bool, usize, bool), String> {
    let (files, invalid) = generate(seed);
    let compile = || build(&files);
    let code = match compile() {
        Ok(_) if invalid => return Err("错例未被拒绝".into()),
        Ok(built) => built.code,
        Err(errors) if invalid => {
            for error in &errors {
                let parts: Vec<_> = error.splitn(4, ':').collect();
                if parts.len() != 4
                    || !files.iter().any(|file| file.path == parts[0])
                    || !parts[1..3]
                        .iter()
                        .all(|part| part.parse::<usize>().is_ok_and(|n| n > 0))
                    || parts[3].trim().is_empty()
                {
                    return Err(error.clone());
                }
            }
            if errors.is_empty() {
                return Err("缺少诊断".into());
            }
            return Ok((false, 0, false));
        }
        Err(errors) => return Err(errors.join("\n")),
    };
    let mut left = Session::new(code, &[]).map_err(|error| error.message)?;
    let mut right = Session::new(compile().map_err(|errors| errors.join("\n"))?.code, &[])
        .map_err(|error| error.message)?;
    let mut before = left.snapshot();
    if before != right.snapshot() {
        return Err("装载快照不同".into());
    }
    let frames = 40 + (seed % 89) as usize;
    for frame in 1..=frames {
        let json = format!("{{\"value\":{}}}", (seed % 64) + frame as u64);
        let advance = |session: &mut Session| -> Result<bool, String> {
            let input = session.input("Signal", &json)?;
            Ok(session.step(vec![input]))
        };
        let ok = advance(&mut left)?;
        let second = advance(&mut right)?;
        let after = left.snapshot();
        if ok != second || after != right.snapshot() {
            return Err(format!("第 {frame} 帧重放不一致"));
        }
        if !ok {
            if left.fault().is_none() || state(&before) != state(&after) {
                return Err(format!("第 {frame} 帧回滚不一致"));
            }
            if left.retry() || left.snapshot() != after {
                return Err(format!("第 {frame} 帧重试不一致"));
            }
            return Ok((true, frame - 1, true));
        }
        if left.frame() != frame as u64 {
            return Err("帧号未推进".into());
        }
        before = after;
    }
    Ok((true, frames, false))
}

fn main() {
    let mut args = std::env::args().skip(1);
    if std::env::args().nth(1).as_deref() == Some("live-diff") {
        args.next();
        let start: u64 = args.next().expect("需要起始种子").parse().expect("种子应为整数");
        let count: u64 = args.next().expect("需要样本数").parse().expect("样本数应为整数");
        let mut frames = 0;
        for seed in start..start + count {
            frames += live::differential(seed).unwrap_or_else(|error| panic!("种子 {seed}：{error}"));
        }
        println!("{count} 个程序，{frames} 帧一致");
        return;
    }
    if std::env::args().nth(1).as_deref() == Some("syntax") {
        use std::io::Read;
        args.next();
        let seed = args.next().expect("需要种子").parse().expect("种子应为整数");
        let mut totals = [0; 10];
        if args.next().as_deref() == Some("generated") {
            for file in generate(seed).0 { syntax::check(&file.text, seed, &mut totals); }
        } else {
            let mut text = String::new();
            std::io::stdin().read_to_string(&mut text).unwrap();
            syntax::check(&text, seed, &mut totals);
        }
        println!("{totals:?}");
        return;
    }
    if std::env::args().nth(1).as_deref() == Some("live") {
        args.next();
        let seed = args.next().expect("seed").parse().expect("numeric seed");
        println!(
            "{}",
            live::run(seed).unwrap_or_else(|error| panic!("seed {seed}: {error}"))
        );
        return;
    }
    if std::env::args().nth(1).as_deref() == Some("parse") {
        use std::io::Read;
        let mut text = String::new();
        std::io::stdin().read_to_string(&mut text).unwrap();
        let accepted =
            faux::lexer::lex(&text).is_ok_and(|tokens| faux::parser::parse(tokens).is_ok());
        println!("{accepted}");
        return;
    }
    let start: u64 = args
        .next()
        .unwrap_or_else(|| "0".into())
        .parse()
        .expect("起始种子应为整数");
    let count: u64 = args
        .next()
        .unwrap_or_else(|| "1".into())
        .parse()
        .expect("数量应为整数");
    let (mut valid, mut frames, mut faults) = (0, 0, 0);
    for index in 0..count {
        let seed = start.wrapping_add(index);
        let (accepted, advanced, fault) =
            check(seed).unwrap_or_else(|error| panic!("种子 {seed}：{error}"));
        valid += u64::from(accepted);
        frames += advanced;
        faults += usize::from(fault);
    }
    println!(
        "起点 {start}，输入 {count}，通过编译 {valid}，按预期拒绝 {}，成功帧 {frames}，回滚及重试 {faults}",
        count - valid
    );
}
