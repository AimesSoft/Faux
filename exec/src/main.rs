#![forbid(unsafe_code)]
use faux_exec::ir::Program;
use std::{env, fs, process::ExitCode};

fn trace() -> Result<(), String> {
    let path = env::args().nth(1).ok_or("用法：faux-exec 样例文件")?;
    let program: Program = fs::read_to_string(&path)
        .map_err(|err| format!("不能读取 {path}：{err}"))?
        .parse()?;
    let (lines, _) = program.run()?;
    for line in lines {
        println!("{line}");
    }
    Ok(())
}
fn main() -> ExitCode {
    match trace() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("{err}");
            ExitCode::FAILURE
        }
    }
}
