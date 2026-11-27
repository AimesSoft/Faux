use faux_exec::ir::Program;
use faux_vm::{compile, verify};
use std::{fs, path::PathBuf};
#[test]
fn samples() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../exec/samples");
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().unwrap() != "exec" {
            continue;
        }
        let source = fs::read_to_string(&path)
            .unwrap()
            .parse::<Program>()
            .unwrap();
        let code = compile(&source).unwrap();
        let run = verify(&source, &code.bytes()).unwrap().run_safe();
        assert_eq!(
            run.trace.join("\n") + "\n",
            fs::read_to_string(path.with_extension("trace")).unwrap(),
            "{path:?}"
        );
        assert_eq!((run.trace, run.status), source.run().unwrap());
    }
}
