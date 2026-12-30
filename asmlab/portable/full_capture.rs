use super::*;
use std::{cell::RefCell, collections::BTreeSet, fs::{self, File}, io::{BufReader, BufWriter, Write}, path::{Path, PathBuf}};

#[derive(Serialize, Deserialize)]
struct Entry {
    region: Id,
    state: State,
    segment: u64,
    budget: u64,
    fuel: u64,
    visible: Vec<Event>,
    inputs: Vec<Event>,
    outbox: Outbox,
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct Exit {
    result: Result<Status, ExecutionFault>,
    state: State,
    budget: u64,
    fuel: u64,
    outbox: Outbox,
}

struct Active { depth: usize, slot: usize }

struct Capture {
    dir: PathBuf,
    targets: Names<usize>,
    seen: BTreeSet<usize>,
    active: Vec<Active>,
}

thread_local! {
    static CAPTURE: RefCell<Option<Capture>> = RefCell::new(std::env::var_os("C34_CAPTURE").map(|dir| {
        let dir = PathBuf::from(dir);
        let regions: Vec<Id> = serde_json::from_reader(BufReader::new(File::open(dir.join("regions.json")).unwrap())).unwrap();
        let targets = regions.into_iter().enumerate().map(|(index,region)| (region,index)).collect();
        Capture { dir, targets, seen:BTreeSet::new(), active:Vec::new() }
    }));
}

fn section(state: &State, depth: usize) -> State {
    State { world:state.world.clone(), task:Task {
        session:state.task.session.clone(), schema:state.task.schema.clone(),
        segments:state.task.segments[depth..].to_vec(),
    }, frame:state.frame, serial:state.serial }
}

fn write(path: &Path, value: &impl Serialize) {
    let mut out = BufWriter::new(File::create(path).unwrap());
    serde_json::to_writer(&mut out,value).unwrap();
    out.flush().unwrap();
}

pub(super) fn enter(state: &State, driver: &Driver<'_, '_>) {
    CAPTURE.with_borrow_mut(|capture| {
        let Some(capture) = capture else { return; };
        let depth = state.task.segments.len()-1;
        let frame = &state.task.segments[depth];
        let Some(&slot) = capture.targets.get(&frame.region) else { return; };
        if frame.point != driver.program.regions[&frame.region].steps[0].site || !capture.seen.insert(slot) { return; }
        let entry = Entry { region:frame.region.clone(), state:section(state,depth), segment:driver.segment,
            budget:driver.budget, fuel:driver.fuel, visible:driver.visible.to_vec(), inputs:driver.inputs.to_vec(),
            outbox:driver.outbox.clone() };
        write(&capture.dir.join(format!("{slot}.entry.json")),&entry);
        capture.active.push(Active { depth, slot });
    });
}

fn output(capture: &Capture, active: Active, state: &State, driver: &Driver<'_, '_>, result: Result<Status, ExecutionFault>) {
    let exit = Exit { result, state:section(state,active.depth), budget:driver.budget,
        fuel:driver.fuel, outbox:driver.outbox.clone() };
    write(&capture.dir.join(format!("{}.exit.json",active.slot)),&exit);
}

pub(super) fn returned(state: &State, driver: &Driver<'_, '_>, finished: &Segment, value: &Value) {
    CAPTURE.with_borrow_mut(|capture| {
        let Some(capture) = capture else { return; };
        if capture.active.last().is_some_and(|active| active.depth == state.task.segments.len()) {
            let active = capture.active.pop().unwrap();
            assert_eq!(capture.targets[&finished.region],active.slot);
            output(capture,active,state,driver,Ok(Status::Done(value.clone())));
        }
    });
}

pub(super) fn stop(state: &State, driver: &Driver<'_, '_>, result: Result<Status, ExecutionFault>) {
    CAPTURE.with_borrow_mut(|capture| {
        let Some(capture) = capture else { return; };
        while let Some(active) = capture.active.pop() {
            output(capture,active,state,driver,result.clone());
        }
    });
}

pub fn replay(program: &Program, dir: &Path, edge_output: Option<&Path>) {
    assert!(std::env::var_os("C34_CAPTURE").is_none(),"重放时不得再次采样");
    program.check().unwrap();
    let regions: Vec<Id> = serde_json::from_reader(BufReader::new(File::open(dir.join("regions.json")).unwrap())).unwrap();
    let addresses = addresses(program);
    let edge_region = std::env::var("C34_EDGE_REGION").ok();
    for (index,region) in regions.iter().enumerate() {
        let entry_path = dir.join(format!("{index}.entry.json"));
        let exit_path = dir.join(format!("{index}.exit.json"));
        assert!(entry_path.is_file() && exit_path.is_file(),"缺少完整热点样本：{region}");
        let Entry { region:actual_region, mut state, segment, budget, fuel, visible, inputs, outbox } =
            serde_json::from_reader(BufReader::new(File::open(&entry_path).unwrap())).unwrap();
        assert_eq!(&actual_region,region);
        assert_eq!(state.task.session,program.config.session);
        assert_eq!(state.task.segments.len(),1);
        let expected: Exit = serde_json::from_reader(BufReader::new(File::open(exit_path).unwrap())).unwrap();
        let frame = state.frame-1;
        if let Some(output) = edge_output.filter(|_| Some(region) == edge_region.as_ref()) {
            let mut edges = Vec::new();
            for (edge_budget, edge_fuel) in [(0,0),(0,1),(1,0),(1,1),(2,1)] {
                let mut state = state.clone();
                let mut driver = Driver { program, addresses:&addresses, trace:None, budget:edge_budget,
                    fuel:edge_fuel, segment, visible:&visible, inputs:&inputs, outbox:outbox.clone() };
                let fault = driver.execute(&mut state).expect_err("账本边界没有故障");
                edges.push(json!({"budget":edge_budget,"fuel":edge_fuel,"fault":fault,
                    "end_budget":driver.budget,"end_fuel":driver.fuel}));
            }
            write(output,&edges);
        }
        let mut driver = Driver { program, addresses:&addresses, trace:None, budget, fuel, segment,
            visible:&visible, inputs:&inputs, outbox };
        let result = driver.execute(&mut state);
        let exit = Exit { result, state, budget:driver.budget, fuel:driver.fuel, outbox:driver.outbox };
        assert!(exit == expected,"重放状态不符：{region} 帧 {frame} 段 {segment}");
        println!("{}",json!({"region":region,"frame":frame,"segment":segment,
            "charged_budget":budget-exit.budget,"charged_fuel":fuel-exit.fuel,
            "result":match exit.result { Ok(Status::Done(_)) => "returned", Ok(Status::Suspended) => "suspended", _ => "fault" },
            "entry_bytes":fs::metadata(entry_path).unwrap().len()}));
    }
}
