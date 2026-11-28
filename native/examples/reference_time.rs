#[path = "../../compiler/web/src/tidegarden.rs"]
mod tidegarden;

use faux::{SourceFile, build, run::Session};
use std::{fs, time::Instant};

fn main() {
    let sources = std::env::args()
        .skip(1)
        .map(|path| SourceFile {
            text: fs::read_to_string(&path).unwrap(),
            path,
            is_mod: false,
        })
        .collect::<Vec<_>>();
    let mut rounds = Vec::new();
    for _ in 0..5 {
        let built = build(&sources).unwrap();
        let mut session = Session::new(built.code, tidegarden::NATIVES).unwrap();
        session.call("tidegarden.setup.new_game", vec![]).unwrap();
        for _ in 0..20 {
            assert!(session.step(vec![]), "预热帧未提交");
        }
        let start = Instant::now();
        for _ in 0..100 {
            assert!(session.step(vec![]), "计时帧未提交");
        }
        rounds.push(start.elapsed().as_nanos());
    }
    println!(
        "{}",
        serde_json::json!({"warmup":20,"timed":100,"reference_ns":rounds})
    );
}
