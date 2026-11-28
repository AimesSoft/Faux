use faux_exec::{ir::Program, model::{Place, Root}, reference::{FrameMeter, Session}};
use serde_json::json;
use std::{fs, time::Instant};

fn main() {
    let args: Vec<_> = std::env::args().collect();
    let mut program: Program = fs::read_to_string(&args[1]).unwrap().parse().unwrap();
    let count: u64 = args[2].parse().unwrap();
    let entry = program.config.entry.clone();
    if args.len() == 5 {
        program.config.budget = args[3].parse().unwrap();
        program.config.fuel = args[4].parse().unwrap();
        let mut state = program.start().unwrap();
        let mut meter = FrameMeter { budget: program.config.budget, fuel: program.config.fuel };
        let mut trace = Vec::new();
        let result = state.advance_metered(&program, &mut trace, &mut meter, 0).unwrap();
        println!("{}", json!([format!("{result:?}"), meter.budget, meter.fuel]));
        return;
    }
    let mut session = Session::new(&program).unwrap();
    let start = Instant::now();
    for _ in 0..count {
        session.step(std::slice::from_ref(&entry), Vec::new(), FrameMeter { budget: program.config.budget, fuel: program.config.fuel }).unwrap().unwrap();
    }
    eprintln!("C32_NS {}", start.elapsed().as_nanos());
    let resources = program.config.resources.keys().map(|key| (key.clone(), session.world.read(&Place { root: Root::Resource(key.clone()), path: vec![] }).unwrap())).collect::<serde_json::Map<_, _>>();
    println!("{}", json!({"frame":session.frame,"state":resources}));
}
