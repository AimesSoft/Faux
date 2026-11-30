use faux_exec::{
    ir::Program,
    model::Fault,
    reference::{FrameMeter, Operand, State, Status},
};
use faux_native::program::run::Library;
use faux_pipeline::resume::{Saved, digest, region_schema};
use serde_json::json;
use std::{ffi::c_void, fs, path::PathBuf, process::Command};

type Park = unsafe extern "C" fn(*mut i32) -> *mut c_void;
type Resume = unsafe extern "C" fn(*mut c_void);
const PROBE_LOWERING: &str = "n6-mixed.1";

fn schema(program: &Program, lowering: &str) -> String {
    digest(&serde_json::to_vec(&(lowering, region_schema(&program.regions["child"]))).unwrap())
}

fn restore(
    saved: &[u8],
    expected: &str,
    program: &Program,
    lowering: &str,
) -> Result<faux_exec::reference::Task, String> {
    if schema(program, lowering) != expected {
        return Err("原生续体的逻辑恢复格式不符".into());
    }
    Saved::decode(saved)?.restore(program)
}

#[test]
fn native_child_interpreted_parent_rollback() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let output = root.join("generated/program/mixed");
    fs::create_dir_all(&output).unwrap();
    let image = output.join(format!("probe.{}", std::env::consts::DLL_EXTENSION));
    let clang_bin = faux_native::aot::find_clang().unwrap();
    let version_out = Command::new(&clang_bin)
        .arg("--version")
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    let coro_end_void = version_out
        .split_whitespace()
        .skip_while(|t| *t != "version")
        .nth(1)
        .and_then(|v| v.split('.').next())
        .and_then(|m| m.parse::<u32>().ok())
        .is_some_and(|major| !version_out.contains("Apple clang") && major >= 21);
    let mut probe_ll = fs::read_to_string(root.join("probe/mixed.ll")).unwrap();
    if coro_end_void {
        probe_ll = probe_ll
            .replace(
                "declare i1 @llvm.coro.end(ptr, i1, token)",
                "declare void @llvm.coro.end(ptr, i1, token)",
            )
            .replace(
                "%end = call i1 @llvm.coro.end(ptr null, i1 false, token none)",
                "call void @llvm.coro.end(ptr null, i1 false, token none)",
            );
    }
    let ll_path = output.join("mixed.ll");
    fs::write(&ll_path, probe_ll).unwrap();
    let mut clang = Command::new(&clang_bin);
    clang.args([
        "-O2",
        if cfg!(target_vendor = "apple") { "-dynamiclib" } else { "-shared" },
        "-Wno-override-module",
    ]);
    if cfg!(windows) {
        clang.args(["-Xlinker", "/EXPORT:mixed_park", "-Xlinker", "/EXPORT:mixed_resume"]);
    } else {
        clang.arg("-fPIC");
    }
    assert!(
        clang
            .arg(&ll_path)
            .arg("-o")
            .arg(&image)
            .status()
            .unwrap()
            .success()
    );
    let library = unsafe { Library::open(&image) }.unwrap();
    let park: Park = unsafe { std::mem::transmute(library.symbol("mixed_park").unwrap()) };
    let resume: Resume = unsafe { std::mem::transmute(library.symbol("mixed_resume").unwrap()) };

    let program: Program = include_str!("../probe/mixed.exec").parse().unwrap();
    let mut state = program.start().unwrap();
    assert_eq!(
        state.advance(&program, &mut vec![]).unwrap(),
        Status::Suspended
    );
    let [parent, child] = state.task.segments.as_slice() else {
        panic!("探针缺混合栈")
    };
    assert_eq!((&*parent.region, &*child.region), ("parent", "child"));
    assert_eq!(child.point.to_string(), "child.read:0");
    let Operand::Place(place) = child.slots["place"].clone() else {
        panic!("续体缺活位置")
    };
    let saved = serde_json::to_vec(&Saved::capture(&state.task, &program).unwrap()).unwrap();
    let native_schema = schema(&program, PROBE_LOWERING);
    fs::write(output.join("logical.json"), serde_json::to_vec(&json!({
        "native_schema":native_schema,"logical":serde_json::from_slice::<serde_json::Value>(&saved).unwrap()
    })).unwrap()).unwrap();
    let checkpoint = state.clone();
    let attempt = |state: &mut State, budget| {
        let checkpoint = state.clone();
        let child = state.task.segments.last().unwrap();
        let Operand::Place(place) = child.slots["place"].clone() else {
            panic!("续体缺活位置")
        };
        let mut exchange = [0i32, -1];
        let frame = unsafe { park(exchange.as_mut_ptr()) };
        assert_eq!(exchange[1], -1, "原生帧未挂起");
        exchange[0] = state.world.read(&place).unwrap().as_i64().unwrap() as i32;
        unsafe { resume(frame) };
        assert_eq!(exchange[1], 0);
        let value = json!(exchange[0]);
        state
            .world
            .write(&place, "i32", &value, &program.config)
            .unwrap();
        let child = state.task.segments.pop().unwrap();
        state.world.leave(child.activation);
        state
            .task
            .segments
            .last_mut()
            .unwrap()
            .slots
            .insert(child.result.unwrap(), Operand::Data(value));
        let mut meter = FrameMeter { budget, fuel: 4 };
        match state
            .advance_metered(&program, &mut vec![], &mut meter, 2)
            .unwrap()
        {
            Ok(status) => Ok(status),
            Err(fault) => {
                *state = checkpoint;
                Err(fault)
            }
        }
    };
    let fault = attempt(&mut state, 0).unwrap_err();
    assert_eq!(
        (
            fault.kind,
            fault.frame,
            fault.segment,
            fault.site.to_string()
        ),
        (Fault::Abandoned, 1, 2, "parent.check:1".into())
    );
    assert_eq!(state, checkpoint);
    assert_eq!(state.world.read(&place).unwrap(), json!(8));
    let modified: Program = include_str!("../probe/mixed.exec")
        .replace("Int [\"one\",1]", "Int [\"one\",2]")
        .parse()
        .unwrap();
    assert!(restore(&saved, &native_schema, &modified, PROBE_LOWERING).is_err());
    assert!(restore(&saved, &native_schema, &program, "n6-mixed.2").is_err());
    state.task = restore(&saved, &native_schema, &program, PROBE_LOWERING).unwrap();
    assert_eq!(attempt(&mut state, 20).unwrap(), Status::Done(json!(42)));
    assert_eq!(state.world.read(&place).unwrap(), json!(9));
    let reference = program.run().unwrap().1;
    assert_eq!(reference, Status::Done(json!(42)));
}
