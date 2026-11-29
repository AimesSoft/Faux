use faux_native::program::lower_static;
use serde_json::{Value, json};
use std::{env, fs, path::Path};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = env::args().skip(1).collect();
    let [input, output, variant] = args.as_slice() else {
        return Err("需要静态描述、输出目录及版本".into());
    };
    let mut spec: Value = serde_json::from_slice(&fs::read(input)?)?;
    let roots = ["systems", "views"]
        .into_iter()
        .flat_map(|key| spec[key].as_array().unwrap())
        .filter_map(Value::as_str)
        .chain(spec["kickoff"].as_str())
        .map(str::to_owned)
        .collect::<Vec<_>>();
    let alternate = match variant.as_str() {
        "base" => false,
        "alt" => true,
        _ => return Err("未知静态版本".into()),
    };
    let image = lower_static(
        &spec["program"].as_str().unwrap().parse()?,
        &roots,
        alternate,
    )?;
    spec["sites"] = json!(image.sites);
    spec["symbols"] = json!(image.symbols);
    spec["runtime_ids"] = json!(faux_native::program::numbered_ids(image.direct_ids().unwrap()));
    let dir = Path::new(output);
    fs::create_dir_all(dir)?;
    fs::write(dir.join("program.ll"), image.ll)?;
    fs::write(dir.join("linked.json"), serde_json::to_vec(&spec)?)?;
    Ok(())
}
