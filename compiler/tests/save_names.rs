//! 早期存档只写类型的短名。程序后来在别的模块里新增同名类型，不能使这些存档失效。
use faux::{
    SourceFile, build,
    code::Value,
    run::Session,
    save::{EncodedValue, SaveData},
};

const GAME: &str = "module game : sim
use std.game.*
struct Kind { n:i32 }
enum Mode { Slow, Fast(Kind) }
struct Pos { x:i32, kind:Kind }
impl Component for Pos {}
var kept:Kind = Kind { n:4 }
var modes:[Mode?] = [Mode.Fast(Kind { n:5 }), none]
var by:Map<i32,(Kind,Mode)> = Map()
phase tick
system step in tick {
    if kept.n == 4 {
        let id = spawn()
        components<Pos>[id] = Pos { x:3, kind:Kind { n:6 } }
        by[1] = (Kind { n:7 }, Mode.Slow)
        kept.n = 8
    }
}
";

fn session(extra: &[&str]) -> Session {
    build_session(&[&[GAME], extra].concat())
}

fn build_session(modules: &[&str]) -> Session {
    let library = [
        include_str!("../../std/core.fox"),
        include_str!("../../std/shell.fox"),
        include_str!("../../std/game.fox"),
    ];
    let texts = library.iter().chain(modules);
    let files = texts
        .enumerate()
        .map(|(at, text)| SourceFile {
            path: format!("{at}.fox"),
            text: text.to_string(),
            is_mod: false,
        })
        .collect::<Vec<_>>();
    let built = build(&files).unwrap_or_else(|errors| panic!("{}", errors.join("\n")));
    Session::new(built.code, &[]).unwrap()
}

// 早期写法，类型和组件只留短名。
fn shorten(save: &SaveData) -> SaveData {
    fn short(name: &mut String) {
        if let Some((_, last)) = name.rsplit_once('.') {
            *name = last.to_owned();
        }
    }
    fn visit(value: &mut EncodedValue) {
        match value {
            EncodedValue::Record { name, fields } => {
                short(name);
                fields.iter_mut().for_each(|(_, value)| visit(value));
            }
            EncodedValue::Variant {
                enum_name, args, ..
            } => {
                short(enum_name);
                args.iter_mut().for_each(visit);
            }
            EncodedValue::Array { items, .. } => {
                items.iter_mut().for_each(|(_, value)| visit(value));
            }
            EncodedValue::Tuple(items) => items.iter_mut().for_each(visit),
            EncodedValue::Optional(Some(value)) => visit(value),
            EncodedValue::Map { entries, .. } => {
                for (key, value) in entries {
                    visit(key);
                    visit(value);
                }
            }
            EncodedValue::Function { captures, .. } => captures.iter_mut().for_each(visit),
            _ => {}
        }
    }
    let mut save = save.clone();
    save.resources.iter_mut().for_each(|item| visit(&mut item.value));
    let components = save.entities.iter_mut();
    for item in components.flat_map(|entity| &mut entity.components) {
        short(&mut item.name);
        visit(&mut item.value);
    }
    save
}

#[test]
fn short_type_names_are_read_by_the_declared_type_of_each_value() {
    let mut first = session(&[]);
    assert!(first.step(vec![]));
    assert_eq!(first.entity_count("Pos"), 1);
    let save = first.export_save().unwrap();
    let legacy = shorten(&save);
    assert_ne!(save, legacy);
    // 同名的普通结构和枚举分布在两个模块里，不影响旧存档。
    let mut later = session(&[
        "module other : sim\nstruct Pos { x:i32 }\nstruct Kind { n:i32 }\nstruct Mode { n:i32 }\n",
        "module third : sim\nenum Kind { One }\nenum Mode { Slow }\n",
    ]);
    for saved in [&save, &legacy] {
        later.import_save(saved).unwrap();
        assert_eq!(later.export_save().unwrap(), save);
        assert_eq!(later.entity_count("Pos"), 1);
    }
    // 两个组件同名时仍不能替作者选择。
    let mut twice = session(&[
        "module other : sim\nuse std.game.*\nstruct Pos { x:i32 }\nimpl Component for Pos {}\n",
    ]);
    let error = twice.import_save(&legacy).unwrap_err();
    assert!(error.contains("Pos") && error.contains("歧义"), "{error}");
    twice.import_save(&save).unwrap();
}

#[test]
fn a_withdrawn_component_is_skipped_even_if_its_short_name_is_taken() {
    let mut first = session(&[]);
    assert!(first.step(vec![]));
    let save = first.export_save().unwrap();
    let mut plain = GAME.replace("impl Component for Pos {}\n", "");
    plain = plain.replace("components<Pos>[id] = Pos { x:3, kind:Kind { n:6 } }", "destroy(id)");
    let mut later = build_session(&[&plain]);
    // 全名仍指这条声明，它不再是组件。短名则不改选普通结构。
    assert!(later.import_save(&save).unwrap_err().contains("不是组件类型"));
    let report = later.import_save(&shorten(&save)).unwrap();
    assert!(report.warnings.iter().any(|text| text.contains("Pos")), "{report:?}");
    assert_eq!(later.entity_count("Pos"), 0);
}

#[test]
fn a_saved_specialization_decides_how_short_names_in_its_arguments_are_read() {
    let jobs = "module jobs : sim
struct Request { n:i32 }
interface Cost { fn cost(self)->i32 }
impl Cost for Request { fn cost(self)->i32 { self.n } }
impl Cost for bool { fn cost(self)->i32 { 100 } }
var total:i32 = 0
action charge<T: Cost>(tag:T) { total += tag.cost() }
fn queue() { schedule(charge(Request { n:3 }), frames:2); schedule(charge(true), frames:2) }
";
    let run = |extra: &[&str], legacy: bool| {
        let mut first = build_session(&[jobs]);
        first.call("jobs.queue", vec![]).unwrap();
        let mut save = first.export_save().unwrap();
        assert_eq!(save.timers.len(), 2);
        for timer in &mut save.timers {
            for arg in &mut timer.args {
                if let EncodedValue::Record { name, .. } = arg {
                    assert_eq!(name, "jobs.Request");
                    *name = "Request".into();
                }
            }
            if legacy {
                timer.func = timer.func.split('#').next().unwrap().to_owned();
            }
        }
        let mut later = build_session(&[&[jobs], extra].concat());
        later.import_save(&save).unwrap();
        for _ in 0..3 {
            assert!(later.step(vec![]), "{:?}", later.fault());
        }
        later.resource("jobs.total").cloned()
    };
    let total = Some(Value::Int(103));
    for legacy in [false, true] {
        assert_eq!(run(&[], legacy), total);
        let other = "module other : sim\nstruct Request { n:i32 }\n";
        assert_eq!(run(&[other], legacy), total);
    }
}

#[test]
fn values_captured_by_a_saved_function_use_the_types_of_its_captures() {
    let game = "module game : sim
struct Kind { n:i32 }
enum Mode { Slow, Fast(Kind) }
var kept:[escaping sim fn()->i32] = []
fn seed() {
    let k = Kind { n:7 }
    let m = Mode.Fast(Kind { n:20 })
    let inner:escaping sim fn()->i32 = fn() { k.n }
    kept = [fn() { inner() + match m { Mode.Slow => 0, Mode.Fast(f) => f.n } }]
}
fn read()->i32 { kept[0]() }
";
    let mut first = build_session(&[game]);
    first.call("game.seed", vec![]).unwrap();
    let mut save = first.export_save().unwrap();
    // 早期源码存档的函数值没有程序来源。
    fn unmarked(value: &mut EncodedValue) {
        match value {
            EncodedValue::Array { items, .. } => {
                items.iter_mut().for_each(|(_, value)| unmarked(value));
            }
            EncodedValue::Function { origin, captures, .. } => {
                *origin = None;
                captures.iter_mut().for_each(unmarked);
            }
            _ => {}
        }
    }
    save.resources.iter_mut().for_each(|item| unmarked(&mut item.value));
    let legacy = shorten(&save);
    assert_ne!(save, legacy);
    let other = "module other : sim\nstruct Kind { n:i32 }\nenum Mode { Slow }\n";
    for extra in [&[][..], &[other]] {
        for saved in [&save, &legacy] {
            let mut later = build_session(&[&[game], extra].concat());
            later.import_save(saved).unwrap();
            assert_eq!(later.call("game.read", vec![]).unwrap(), Value::Int(27));
        }
    }
}
