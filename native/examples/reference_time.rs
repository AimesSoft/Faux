#[path = "../../compiler/web/src/tidegarden.rs"]
mod tidegarden;

use faux::{SourceFile, build, run::Session};
use std::{fs, time::Instant};

fn main() {
    let mut args = std::env::args().skip(1);
    let mut sources = Vec::new();
    while let Some(arg) = args.next() {
        let is_mod = arg == "--mod";
        let path = if is_mod {
            args.next().expect("缺少模组文件")
        } else {
            arg
        };
        sources.push(SourceFile {
            text: fs::read_to_string(&path).unwrap(),
            path,
            is_mod,
        });
    }
    let warmup = 20;
    let timed =
        std::env::var("N6_TIMED").map_or(100, |value| value.parse().expect("计时帧数不合法"));
    let repeats = std::env::var("N6_REPEATS").map_or(5, |value| value.parse().expect("轮数不合法"));
    assert!(timed > 0 && repeats > 0, "计时帧数和轮数必须为正");
    let mut rounds = Vec::new();
    for _ in 0..repeats {
        let built = build(&sources).unwrap();
        let mut session = Session::new(built.code, tidegarden::NATIVES).unwrap();
        session.call("tidegarden.setup.new_game", vec![]).unwrap();
        for _ in 0..warmup {
            assert!(session.step(vec![]), "预热帧未提交");
        }
        let start = Instant::now();
        for _ in 0..timed {
            assert!(session.step(vec![]), "计时帧未提交");
        }
        rounds.push(start.elapsed().as_nanos());
    }
    println!(
        "{}",
        serde_json::json!({"warmup":warmup,"timed":timed,"reference_ns":rounds})
    );
}
