use faux::{SourceFile, build, run::Session};
use std::{fs, path::Path, time::Instant};

#[path = "../../../../compiler/web/src/tidegarden.rs"]
mod tidegarden;

fn measure(mods: &[&str]) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../out/FauxSources");
    let game = ["data", "model", "currents", "production", "weather", "rays", "commands", "render", "setup"];
    let paths = ["std/core".to_owned(), "std/shell".to_owned()].into_iter()
        .chain(game.iter().map(|name| format!("game/{name}")))
        .chain(mods.iter().map(|name| format!("mods/{name}")));
    let files = paths.map(|stem| {
        let path = format!("{stem}.fx");
        SourceFile { text: fs::read_to_string(root.join(&path)).unwrap(), is_mod: stem.starts_with("mods/"), path }
    }).collect::<Vec<_>>();
    let code = build(&files).unwrap().code;
    let mut session = Session::new(code, tidegarden::NATIVES).unwrap();
    session.call("tidegarden.setup.new_game", vec![]).unwrap();
    for _ in 0..60 { assert!(session.step(vec![])); }
    let mut times = Vec::new();
    for _ in 0..600 {
        let start = Instant::now();
        let advanced = session.step(vec![]);
        times.push(start.elapsed().as_secs_f64() * 1000.0);
        assert!(advanced);
    }
    times.sort_by(f64::total_cmp);
    println!("模组 {mods:?}：平均 {:.3} 毫秒，中位 {:.3} 毫秒，P95 {:.3} 毫秒", times.iter().sum::<f64>() / 600.0, (times[299] + times[300]) / 2.0, times[569]);
}

fn main() {
    measure(&[]);
    measure(&["deepcurrent", "symbiosis"]);
}
