//! 同一局部可同时作为 ref 和 inout 传给改过的函数。返回值同时编码调用者
//! 读回的值、被调者经只读别名看到的值，以及存在副本时副本的值。
use faux::SourceFile;
use faux_exec::ir::Op;
use faux_native::delivery::{Executable, Instance, Profile};
use faux_pipeline::release::Release;
use faux_vm::count::{self, Direction};
use serde_json::json;

const SOURCE: &str = "module local : sim
struct Wrapper { data:i32 }
struct Pair { n:i32, w:Wrapper }
fn bump(x:inout i32,y:ref i32)->i32 { x+=1; y }
fn read_first(y:ref i32,x:inout i32)->i32 { x+=1; y }
fn pair(x:inout Pair,y:ref i32)->i32 { x.w.data+=1; y }
fn field(y:ref Pair,x:inout i32)->i32 { x+=1; y.w.data }
fn wrapper(y:ref i32,x:inout Wrapper)->i32 { x.data+=1; y }

fn scalar(n:i32)->i32 { var a=n; let r=bump(&a,&a); a*10+r }
fn reversed(n:i32)->i32 { var a=n; let r=read_first(&a,&a); a*10+r }
fn write_record(n:i32)->i32 { var a=Pair{n:2,w:Wrapper{data:n}}; let r=pair(&a,&a.w.data); a.w.data*10+r }
fn write_field(n:i32)->i32 { var a=Pair{n:2,w:Wrapper{data:n}}; let r=field(&a,&a.w.data); a.w.data*10+r }
fn same_width(n:i32)->i32 { var a=Wrapper{data:n}; let r=wrapper(&a.data,&a); a.data*10+r }
fn element(n:i32)->i32 { var a=[1,2]; let r=read_first(&a[n],&a[1]); a[1]*10+r }
fn copy(n:i32)->i32 { var a=[1,2]; let b=a.clone(); let r=read_first(&a[n],&a[1]); a[1]*100+r*10+b[1] }
fn split(n:i32)->i32 { var a=[1,2]; let b=a.clone(); let r=read_first(&b[n],&a[1]); a[1]*100+r*10+b[1] }
";

fn check_call(live: &mut Instance, entry: &str, n: i32, expected: i32, delta: Option<Profile>) {
    let caller = format!("local::{entry}");
    let report = live.executable().report();
    assert!(report.aot.contains(&caller), "{caller}");
    if delta.is_none() {
        assert!(
            report.compiled.is_empty()
                && report.reused_jit.is_empty()
                && report.bytecode.is_empty()
        );
    }
    count::start();
    let value = live.invoke(&caller, &[json!(n)]).unwrap();
    let stats = count::take();
    assert_eq!(value, expected, "{delta:?} {caller}({n})");
    if !count::ENABLED {
        return;
    }
    assert_eq!((stats.vm_to_native, stats.jit_to_aot), (0, 0));
    let Some(profile) = delta else {
        assert!(stats.bridges.is_empty() && stats.jit_regions.is_empty());
        assert_eq!((stats.ops, stats.native_to_vm, stats.aot_to_jit), (0, 0, 0));
        return;
    };
    let (callee, mut site) = live.loaded().program.regions[&caller]
        .steps
        .iter()
        .find_map(|step| match &step.op {
            Op::Call(_, target, _) => Some((target, step.site.clone())),
            _ => None,
        })
        .unwrap();
    site.ordinal += 2; // 互斥检查、计费之后才进入被调者。
    let [edge] = stats.bridges.as_slice() else {
        panic!("{caller}: {stats:?}")
    };
    assert_eq!(edge.calls, 1);
    assert_eq!(edge.key.caller, caller);
    assert_eq!(&edge.key.target, callee);
    assert_eq!(edge.key.site.as_ref(), Some(&site));
    match profile {
        Profile::Interpreter => {
            assert_eq!(edge.key.direction, Direction::NativeToVm);
            assert_eq!((stats.native_to_vm, stats.aot_to_jit), (1, 0));
            assert!(stats.ops > 0 && stats.jit_regions.is_empty());
            assert_eq!(stats.regions[callee], stats.ops);
        }
        Profile::Jit => {
            assert_eq!(edge.key.direction, Direction::AotToJit);
            assert_eq!((stats.native_to_vm, stats.aot_to_jit), (0, 1));
            assert_eq!(stats.ops, 0);
            assert_eq!(stats.jit_regions[callee].calls, 1);
        }
    }
}

#[test]
fn local_aliases_survive_a_change_of_callee_and_array_copy_on_write() {
    let dir = std::env::temp_dir().join(format!("faux-local-aliases-{}", std::process::id()));
    let base = Release::compile(&[SourceFile {
        path: "local.fox".into(),
        text: SOURCE.into(),
        is_mod: false,
    }])
    .unwrap();
    // 改变函数体形状，保证只改被调者时确实进入新的实现。
    let next = base
        .edit(&json!([
            {"revise":"local::bump","body":"{ x+=1; x+=2; y }"},
            {"revise":"local::read_first","body":"{ x+=1; x+=2; y }"},
            {"revise":"local::pair","body":"{ x.w.data+=1; x.w.data+=2; y }"},
            {"revise":"local::field","body":"{ x+=1; x+=2; y.w.data }"},
            {"revise":"local::wrapper","body":"{ x.data+=1; x.data+=2; y }"}
        ]))
        .unwrap();
    let cases = [
        ("scalar", 1, 22, 44),
        ("reversed", 1, 22, 44),
        ("write_record", 1, 22, 44),
        ("write_field", 1, 22, 44),
        ("same_width", 1, 22, 44),
        ("element", 0, 31, 51),
        ("element", 1, 33, 55),
        ("copy", 0, 312, 512),
        ("copy", 1, 332, 552),
        ("split", 0, 312, 512),
        ("split", 1, 322, 522),
    ];
    let build = |release: &Release, profile| {
        let executable =
            Executable::build_program(release.clone(), Default::default(), &dir, profile).unwrap();
        Instance::new(executable).unwrap()
    };
    let mut before = base.instantiate().unwrap();
    let mut after = next.instantiate().unwrap();
    let mut full = build(&next, Profile::Jit);
    for (entry, n, old, new) in cases {
        let caller = format!("local::{entry}");
        assert_eq!(
            before.invoke(&caller, &[json!(n)]).unwrap(),
            old,
            "{entry}({n})"
        );
        assert_eq!(
            after.invoke(&caller, &[json!(n)]).unwrap(),
            new,
            "{entry}({n})"
        );
        check_call(&mut full, entry, n, new, None);
    }
    for profile in [Profile::Interpreter, Profile::Jit] {
        let mut live = build(&base, profile);
        for (entry, n, old, _) in cases {
            check_call(&mut live, entry, n, old, None);
        }
        let plan = live.prepare(next.clone(), Default::default()).unwrap();
        live.adopt(plan).unwrap();
        for (entry, n, _, new) in cases {
            check_call(&mut live, entry, n, new, Some(profile));
        }
    }
    std::fs::remove_dir_all(dir).unwrap();
}
