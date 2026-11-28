use faux_exec::{ir::Program, reference::Event};

#[derive(serde::Deserialize)]
struct Script {
    program: String,
    inputs: Vec<Vec<(String, serde_json::Value)>>,
}

pub fn load(path: &str, frames: usize, scripted: bool) -> Result<(Program, Vec<Vec<Event>>, usize), String> {
    let input = std::fs::read_to_string(path).map_err(|error| format!("读取执行形失败：{error}"))?;
    if !scripted {
        return Ok((input.parse()?, vec![Vec::new(); frames], 60));
    }
    let script: Script = serde_json::from_str(&input).map_err(|error| error.to_string())?;
    if script.inputs.len() != frames {
        return Err("脚本输入帧数不符".into());
    }
    let inputs = script.inputs.into_iter().map(|events| {
        events.into_iter().map(|(layout, value)| Event { layout, value }).collect()
    }).collect();
    Ok((script.program.parse()?, inputs, 20))
}
