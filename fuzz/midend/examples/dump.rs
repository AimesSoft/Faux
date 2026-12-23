fn main() {
    let text = std::fs::read_to_string(std::env::args().nth(1).unwrap()).unwrap();
    let program: faux_exec::ir::Program = text.parse().unwrap();
    println!("{}", faux_native::program::optimized_module(&program, false).unwrap());
    let roots = ["main".to_owned()];
    let image = faux_native::program::lower_all_native_hosted(&program, &roots, &roots).unwrap();
    println!("=====C\n{}", image.hosted_source().unwrap().1);
}
