use faux_native::program::lower;
use faux_native::program::run::{Library, Session};
use faux_pipeline::{Script, load_modules};
use serde_json::json;
use std::time::Instant;
use std::{env, fs, path::Path};

fn main() {
    let args: Vec<_> = env::args().skip(1).collect();
    let directory = Path::new(&args[0]);
    let output = Path::new(&args[1]);
    let roots = &args[2..];
    let mut paths: Vec<_> = fs::read_dir(directory)
        .unwrap()
        .map(|item| item.unwrap().path())
        .collect();
    paths.sort();
    let modules: Vec<_> = paths
        .iter()
        .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
        .map(|path| serde_json::from_slice::<serde_json::Value>(&fs::read(path).unwrap()).unwrap())
        .filter(|value| value.get("decls").is_some())
        .map(|value| serde_json::from_value(value).unwrap())
        .collect();
    let script: Script = serde_json::from_value(json!({"frames":1})).unwrap();
    let mut loaded = load_modules(modules.clone(), modules.len(), &script).unwrap();
    if let Ok(count) = env::var("REGIONLAB_COUNT") {
        let settings = &mut loaded
            .program
            .config
            .resources
            .get_mut("lab::settings")
            .unwrap()
            .1;
        settings["count"] = json!(count.parse::<i32>().unwrap());
        settings["kind"] = json!(env::var("REGIONLAB_KIND").unwrap().parse::<i32>().unwrap());
    }
    let image = lower(&loaded.program, roots).unwrap();
    if let Ok(variants) = env::var("REGIONLAB_VARIANTS") {
        assert_eq!(
            fs::read_to_string(output.join("image.ll")).unwrap(),
            image.ll,
            "降级结果已改变"
        );
        let target = env::var("REGIONLAB_ROOT").unwrap();
        let reps: usize = env::var("REGIONLAB_REPS").unwrap().parse().unwrap();
        let budget = env::var("REGIONLAB_BUDGET")
            .map(|v| v.parse().unwrap())
            .unwrap_or(2000000000);
        for mode in env::var("REGIONLAB_ORDER").unwrap().split(',') {
            let library =
                unsafe { Library::open(&Path::new(&variants).join(format!("{mode}.dylib"))) }
                    .unwrap();
            let mut session = unsafe { Session::new(&loaded.program, &image, &library) }.unwrap();
            let mut samples = vec![];
            let clock = env::var_os("REGIONLAB_CLOCK").map(|_| {
                (
                    library.symbol("duration").unwrap().cast::<u64>(),
                    library.symbol("visits").unwrap().cast::<u64>(),
                )
            });
            let mut fault = None;
            for _ in 0..=reps {
                if env::var_os("REGIONLAB_COUNT").is_some() {
                    session = unsafe { Session::new(&loaded.program, &image, &library) }.unwrap();
                    session
                        .root("lab::prepare", 2000000000, 2000000000)
                        .unwrap();
                }
                let before = clock.map(|(_, visits)| unsafe { visits.read() });
                let start = Instant::now();
                let result = session.root(&target, budget, 2000000000);
                samples.push(match clock {
                    Some((duration, visits)) => unsafe {
                        assert_eq!(visits.read(), before.unwrap() + 1, "被测函数调用次数不符");
                        duration.read()
                    },
                    None => start.elapsed().as_nanos() as u64,
                });
                if let Err(failure) = result {
                    fault = Some(json!([
                        failure.kind,
                        failure.frame,
                        failure.segment,
                        failure.site
                    ]));
                    break;
                }
            }
            let state = if target == "kernel::tick" {
                session.resource("bench::out")
            } else {
                let mut state = json!([
                    session.entities(),
                    session.resource("tidegarden.model::economy"),
                    session.resource("tidegarden.model::tide"),
                    session.resource("tidegarden.model::flow_field"),
                    session.resource("tidegarden.model::rng")
                ]);
                if env::var_os("REGIONLAB_COUNT").is_some() {
                    state
                        .as_array_mut()
                        .unwrap()
                        .push(session.resource("lab::settings"));
                }
                state
            };
            println!(
                "{}",
                json!({"mode":mode,"ns":samples,"state":state,"fault":fault})
            );
        }
        return;
    }
    fs::create_dir_all(output).unwrap();
    fs::write(output.join("image.ll"), image.ll).unwrap();
    let mut map = serde_json::Map::new();
    for (name, index) in image.symbols {
        let steps: Vec<_> = loaded.program.regions[&name]
            .steps
            .iter()
            .map(|step| json!([step.site, step.op]))
            .collect();
        map.insert(name, json!([index, steps]));
    }
    fs::write(output.join("map.json"), serde_json::to_vec(&map).unwrap()).unwrap();
}
