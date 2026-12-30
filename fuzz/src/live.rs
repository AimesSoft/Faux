use super::{Random, source};
use faux::{SourceFile, build, run::Session};

fn load(files: &[SourceFile], active: &[usize]) -> Result<Session, String> {
    let selected = files
        .iter()
        .filter(|file| !file.is_mod)
        .chain(active.iter().map(|index| &files[*index]))
        .map(|file| source(&file.path, file.text.clone(), file.is_mod))
        .collect::<Vec<_>>();
    let built = build(&selected).map_err(|errors| errors.join("\n"))?;
    Session::new(built.code, &[]).map_err(|error| error.message)
}

fn scenario(seed: u64) -> (Vec<SourceFile>, [usize; 3], usize) {
    let mut random = Random(seed);
    let batch = (0..2 + random.pick(5))
        .map(|index| format!("let initial{index} = spawn(Item {{ n:{index} }})"))
        .collect::<Vec<_>>()
        .join("; ");
    let body = include_str!("live.fox")
        .replace("OFFSET", &random.pick(12).to_string())
        .replace("LIMIT", &(6 + random.pick(9)).to_string())
        .replace("BATCH", &batch);
    let mut files = vec![source("sample.fox", body, false)];
    for (name, change) in [
        ("alpha", "add 1"),
        ("beta", "scale 2"),
        ("gamma", "at_most 28"),
    ] {
        files.push(source(&format!("{name}.fox"), format!("module {name} : sim\nuse sample.*\npatch effect on adjust at expr #amount {{ {change} }}"), true));
    }
    files.push(source("silent.fox", "module silent : sim\nuse sample.*\npatch nop when false on adjust { replace(value) { 900 } }".into(), true));
    files.push(source("layers.fox", include_str!("layers.fox").into(), true));
    files.push(source("outer.fox", "module outer : sim\nuse sample.*\npatch wrapper on score { around(value) { next(value) + next(value + 1) } }".into(), true));
    let mut order = [1, 5, 6];
    for index in (1..order.len()).rev() { order.swap(index, random.pick((index + 1) as u64) as usize); }
    (files, order, 40 + random.pick(89) as usize)
}

pub fn differential(seed: u64) -> Result<usize, String> {
    let (files, order, frames) = scenario(seed);
    let active = match seed % 3 { 0 => &[][..], 1 => &[1, 2, 3], _ => &order[..] };
    let selected = std::iter::once(&files[0]).chain(active.iter().map(|index| &files[*index]))
        .map(|file| source(&file.path, file.text.clone(), file.is_mod)).collect::<Vec<_>>();
    let mut reference = load(&files, active)?;
    let dir = std::env::temp_dir().join(format!("faux-live-{}-{seed}", std::process::id()));
    std::fs::create_dir(&dir).map_err(|error| error.to_string())?;
    let modules = faux::emit::write(&selected, &dir).and_then(|()| selected.iter().map(|file| {
        let path = std::path::Path::new(&file.path).with_extension("json");
        faux::core::decode(&std::fs::read_to_string(dir.join(path)).map_err(|error| error.to_string())?)
    }).collect());
    std::fs::remove_dir_all(dir).map_err(|error| error.to_string())?;
    let script = serde_json::from_value(serde_json::json!({"frames":frames})).unwrap();
    let mut loaded = faux_pipeline::load(modules?, &script)?;
    let mut observed = 0;
    let mut first_difference = None;
    loaded.run(&script, |actual| {
        observed += 1;
        reference.step(vec![]);
        let expected: serde_json::Value = serde_json::from_str(&reference.snapshot()).unwrap();
        if first_difference.is_none() && expected != actual {
            first_difference = Some(format!("第 {observed} 帧：参考 {expected}，管线 {actual}"));
        }
    })?;
    if let Some(error) = first_difference { return Err(error); }
    if observed != frames { return Err(format!("只核对了 {observed}/{frames} 帧")); }
    Ok(frames)
}

pub fn run(seed: u64) -> Result<usize, String> {
    let (files, order, frames) = scenario(seed);
    let mut base = vec![
        load(&files[..1], &[])?,
        load(&files, &[])?,
        load(&files, &[4])?,
    ];
    let orders = [
        [1, 2, 3],
        [1, 3, 2],
        [2, 1, 3],
        [2, 3, 1],
        [3, 1, 2],
        [3, 2, 1],
    ];
    let mut permutations = orders
        .iter()
        .map(|order| load(&files, order))
        .collect::<Result<Vec<_>, _>>()?;
    let mut layered = vec![load(&files, &order)?, load(&files, &order)?];
    for frame in 0..=frames {
        for (label, sessions) in [
            ("base/empty/false", &mut base),
            ("order", &mut permutations),
            ("layered replay", &mut layered),
        ] {
            let mut reference = None;
            for (index, session) in sessions.iter_mut().enumerate() {
                if frame > 0 && !session.step(vec![]) {
                    return Err(format!(
                        "unexpected fault: {label}/{index} frame {frame}: {:?}",
                        session.snapshot()
                    ));
                }
                let snapshot = session.snapshot();
                let state = snapshot
                    .rsplit_once(",\"mods\":[")
                    .expect("snapshot mod list")
                    .0
                    .to_owned();
                if reference
                    .as_ref()
                    .is_some_and(|expected| expected != &state)
                {
                    return Err(format!("{label}/{index} frame {frame}"));
                }
                if reference.is_none() {
                    reference = Some(state);
                }
            }
        }
    }
    Ok(frames)
}
