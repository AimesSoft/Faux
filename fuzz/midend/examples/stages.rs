//! 逐遍跑全速版管线，指出哪一遍之后第一次校验不过，并打印那时的优化形。
use faux_mid::{build, checks, fold, inline, memory, meter, narrow, promote, verify, version};

fn main() {
    let text = std::fs::read_to_string(std::env::args().nth(1).unwrap()).unwrap();
    let program: faux_exec::ir::Program = text.parse().unwrap();
    let look = |name: &str, module: &faux_mid::ir::Module| {
        if let Err(errors) = verify::verify(module) {
            println!("{name} 之后不成立：{errors:?}\n{module}");
            std::process::exit(1);
        }
    };
    // 第二个参数给遍掩码（内联、提升、折叠、检查、读合并）时走解释器装载管线的次序。
    if let Some(mask) = std::env::args().nth(2).map(|mask| mask.parse::<u32>().unwrap()) {
        let on = |bit: u32| mask & (1 << bit) != 0;
        let mut module = build::module(&program).unwrap();
        if on(0) {
            module = inline::step(&module, inline::Options::interpreter()).unwrap().module;
            look("内联", &module);
        }
        if on(1) {
            module = promote::step(&module).unwrap().module;
            look("局部提升", &module);
        }
        if on(2) {
            module = fold::step(&module, &Default::default(), fold::Options::closed()).unwrap();
            look("折叠", &module);
        }
        if on(3) {
            checks::eliminate(&mut module);
            look("检查消除", &module);
        }
        if on(4) {
            narrow::run(&mut module);
            memory::eliminate(&mut module);
            look("读合并", &module);
        }
        println!("掩码 {mask} 成立");
        return;
    }
    let mut module = build::module(&program).unwrap();
    look("构形", &module);
    module = inline::step(&module, inline::Options::capped(4000)).unwrap().module;
    look("内联", &module);
    module = promote::step(&module).unwrap().module;
    look("局部提升", &module);
    module = fold::step(&module, &Default::default(), fold::Options::closed()).unwrap();
    look("折叠", &module);
    narrow::run(&mut module);
    memory::eliminate(&mut module);
    look("读合并", &module);
    checks::eliminate(&mut module);
    look("检查消除", &module);
    meter::localize(&mut module);
    look("余额局部化", &module);
    let changed = version::run(&mut module);
    look("循环版本化", &module);
    checks::eliminate_in(&mut module, &changed);
    look("再次检查消除", &module);
    println!("全部成立");
}
