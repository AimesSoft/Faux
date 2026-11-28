use faux::{SourceFile, build, run::Session};
use serde_json::{Value, json};
use std::{fs, time::Instant};

fn main() {
    let mut args = std::env::args().skip(1);
    let script: Value = serde_json::from_slice(&fs::read(args.next().unwrap()).unwrap()).unwrap();
    let sources: Vec<_> = args
        .map(|path| SourceFile {
            text: fs::read_to_string(&path).unwrap(),
            path,
            is_mod: false,
        })
        .collect();
    let mut rounds = vec![];
    for _ in 0..5 {
        let built = build(&sources).unwrap();
        let start = Instant::now();
        let mut session = Session::new(built.code, &[]).unwrap();
        session
            .call(script["call"].as_str().unwrap(), vec![])
            .unwrap();
        let setup = start.elapsed().as_nanos();
        let frames: Vec<Vec<_>> = script["inputs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|frame| {
                frame
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|event| {
                        session
                            .input(event["type"].as_str().unwrap(), &event["data"].to_string())
                            .unwrap()
                    })
                    .collect()
            })
            .collect();
        if std::env::var_os("N6_TRACE").is_some() {
            println!("{}", session.snapshot());
            for input in frames {
                assert!(session.step(input), "对照帧未提交");
                println!("{}", session.snapshot());
            }
            return;
        }
        let mut frames = frames.into_iter();
        for input in frames.by_ref().take(20) {
            assert!(session.step(input), "预热帧未提交");
        }
        let count = frames.len();
        assert!(count > 0, "没有计时帧");
        let start = Instant::now();
        for input in frames {
            assert!(session.step(input), "计时帧未提交");
        }
        rounds.push(json!({"setup_ns":setup,"frame_ns":start.elapsed().as_nanos()/count as u128,"frames":count}));
    }
    println!("{}", json!(rounds));
}
