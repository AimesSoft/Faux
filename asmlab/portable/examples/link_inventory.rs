use faux_exec::ir::Program;
use faux_portable::Image;

fn main() -> Result<(), String> {
    let mut args = std::env::args().skip(1);
    let path = args.next().ok_or("缺执行形路径")?;
    let program: Program = std::fs::read_to_string(path).map_err(|error| error.to_string())?.parse()?;
    for name in args {
        let status = Image::link_with_places(&program, &name).map_or_else(|error| error.0, |_| "已链接".into());
        println!("{name}\t{status}");
    }
    Ok(())
}
