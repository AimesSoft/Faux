//! 保存时刻的编号只在一次执行段内有含义。
use faux::{SourceFile, build, emit_artifacts, emit_release, parse_sources};

fn module(defs: &str) -> SourceFile {
    SourceFile {
        path: "shell.fox".into(),
        is_mod: false,
        text: format!(
            r#"module std.shell : sim
extern struct SaveSlot
extern unique struct SaveTicket
extern struct WorldSnapshot
extern fn SaveSlot.custom(path:Text)->SaveSlot
extern fn snapshot()->WorldSnapshot
extern fn save_ticket(slot:SaveSlot)->SaveTicket
extern fn write_save(ticket:own SaveTicket, slot:SaveSlot, state:WorldSnapshot)
fn write(old:WorldSnapshot) {{
    let slot=SaveSlot.custom("early")
    with t=save_ticket(slot) {{ write_save(move t,slot,old) }}
}}
{defs}"#
        ),
    }
}

fn check(files: &[SourceFile], reason: Option<&str>) {
    for (path, outcome) in [
        ("build", build(files).map(drop)),
        ("emit_artifacts", emit_artifacts(files).map(drop)),
        (
            "emit_release",
            parse_sources(files).and_then(emit_release).map(drop),
        ),
    ] {
        match reason {
            Some(reason) => {
                let error = outcome
                    .expect_err(&format!("{path} 意外接受 {:?}", files[0].text))
                    .join("\n");
                assert!(
                    error.contains("WorldSnapshot") && error.contains(reason),
                    "{path} 错误原因不符 {error}"
                );
            }
            None => outcome.unwrap_or_else(|e| panic!("{path}: {e:?}")),
        }
    }
}

#[test]
fn queue_cannot_keep_a_snapshot_directly_or_inside_an_argument() {
    for source in [
        "action later(old:WorldSnapshot) {}
         fn queue() { schedule(later(snapshot()),frames:2) }",
        "struct Item { old:WorldSnapshot }
         enum Work { Ready(Item), Idle }
         task later(job:Work) {}
         fn queue() { start later(Work.Ready(Item {old:snapshot()})) }",
        "action later()->WorldSnapshot { snapshot() }
         fn queue() { schedule(later(),frames:2) }",
        "task later()->WorldSnapshot { snapshot() }
         fn queue() { start later() }",
        "task later<T>(x:T) {}
         fn forward<U>(item:U) { start later(item) }
         fn queue() { forward((1,snapshot())) }",
        "action later<T>(x:T) {}
         fn forward<U>(item:U) { schedule(later(item),frames:2) }
         fn queue() { forward(snapshot()) }",
    ] {
        check(&[module(source)], Some("排队"));
    }
}

#[test]
fn a_closure_cannot_hide_a_snapshot_in_its_environment() {
    for source in [
        "task run(cb:escaping fn()->WorldSnapshot) {}
         fn queue() { let old=snapshot(); start run(fn(){ old }) }",
        "task run(cb:fn()->WorldSnapshot) {}
         fn queue() { let old=snapshot(); start run(fn(){ old }) }",
        "fn delay(cb:fn()->WorldSnapshot) { yield; write(cb()) }
         fn run() { let old=snapshot(); delay(fn(){ old }) }",
        "task run<T>(cb:escaping fn()->T) {}
         fn forward<T>(item:T) { start run(fn(){ item }) }
         fn queue() { forward(snapshot()) }",
    ] {
        check(&[module(source)], Some("捕获"));
    }
}

#[test]
fn state_and_registries_cannot_retain_even_optional_or_generic_snapshots() {
    for source in [
        "var cache:[WorldSnapshot]=[]",
        "struct Item { old:WorldSnapshot? }
         transient var cache:Item=default",
        "enum Job { Idle, Ready((i32, WorldSnapshot)) }
         struct Item { pending:Job }
         registry Items:Item",
        "var cache<T>:[T]=[]
         fn remember<T>(item:T) { let list=cache<T> }
         fn root() { remember(snapshot()) }",
    ] {
        check(&[module(source)], Some("存储"));
    }
}

#[test]
fn old_values_cannot_be_read_after_yield_or_a_suspending_call() {
    for source in [
        "task run(){ let old=snapshot(); yield; let fresh=snapshot(); write(old) }",
        "fn pause(){ yield }
         task run(){ let old=snapshot(); pause(); write(old) }",
        "task run(){ let old=snapshot(); defer { write(old) }; yield }",
        "task run(){ loop { let old=snapshot(); defer { write(old) }; yield; break } }",
        "task run(){ let jobs=[snapshot()]; for item in jobs { write(item); yield } }",
        "task run(){ var old=snapshot(); alias x=old; yield; write(x) }",
        "task run(){ let pair=(1,snapshot()); yield; let (n,old)=pair; write(old) }",
        "fn wait()->i32 { yield; 1 }
         fn pair(old:WorldSnapshot,n:i32) { write(old) }
         task run(){ pair(snapshot(),wait()) }",
        "task run(){ let old=snapshot(); loop { write(old); yield } }",
        "fn pause<T>(old:T)->T { yield; old }
         task run(){ write(pause(snapshot())) }",
        "fn hook() {}
         task run(){ let old=snapshot(); hook(); write(old) }
         patch delay on hook { before { yield } }",
    ] {
        check(&[module(source)], Some("挂起"));
    }
}

#[test]
fn defaults_and_advice_cannot_extend_a_snapshot_lifetime() {
    for source in [
        "fn wait()->i32 { yield; 1 }
         fn wrap(old:WorldSnapshot,n:i32=wait()) { write(old) }
         task run() { wrap(snapshot()) }",
        "fn wait()->i32 { yield; 1 }
         fn wrap(n:i32=wait()) {}
         task run() { let old=snapshot(); wrap(); write(old) }",
        "fn wrap(old:WorldSnapshot) { write(old) }
         patch stall on wrap { before { yield } }
         task run() { wrap(snapshot()) }",
        "fn wrap(old:WorldSnapshot) { write(old) }
         patch stall on wrap { around(item) { yield; next(item) } }
         task run() { wrap(snapshot()) }",
        "fn wrap(old:WorldSnapshot) { write(old) }
         task run() { wrap(snapshot()) }
         patch stall on run at call wrap { before { yield } }",
        "fn hook() {}
         task run() { let old=snapshot(); yield; hook() }
         patch log on run at call hook { before { write(host.old) } }",
        "fn hook() { yield }
         task run() { let old=snapshot(); hook() }
         patch log on run at call hook { after { write(host.old) } }",
        "task run() { let old=snapshot(); #point: write(old) }
         patch stall on run at #point { before { yield } }",
    ] {
        check(&[module(source)], Some("挂起"));
    }
}

#[test]
fn nested_clauses_keep_only_values_consumed_in_the_same_segment() {
    for source in [
        "task run() { let old=snapshot(); #point: write(old) }
         patch mark on run at #point { before {} }
         patch stall on mark { before { yield } }",
        "task run() { let old=snapshot(); #point: write(old) }
         patch mark on run at #point { before { #inner: {} } }
         patch stall on mark at #inner { before { yield } }",
        "fn wrap(old:WorldSnapshot) { write(old) }
         task run() { wrap(snapshot()) }
         patch mark on run at call wrap { before {} }
         patch stall on mark { before { yield } }",
        "fn wrap(old:WorldSnapshot) { write(old) }
         patch mark on wrap { before {} }
         patch stall on mark { before { yield } }
         task run() { wrap(snapshot()) }",
        "fn wrap(old:WorldSnapshot,n:i32=#spot 1) { write(old) }
         patch mark on wrap at #spot { before {} }
         patch stall on mark { before { yield } }
         task run() { wrap(snapshot()) }",
    ] {
        check(&[module(source)], Some("挂起"));
    }
    let stacked = "fn wrap(old:WorldSnapshot) { write(old) }
        patch mark on wrap { around(item) { next(INPUT) } }
        patch stall on mark { around { BODY } }
        task run() { wrap(snapshot()) }";
    for (input, body, reason) in [
        ("item", "yield; next()", Some("挂起")),
        ("item", "next(); yield; next()", Some("挂起")),
        ("item", "next(); yield", None),
        ("snapshot()", "yield; next()", None),
    ] {
        check(
            &[module(
                &stacked.replace("INPUT", input).replace("BODY", body),
            )],
            reason,
        );
    }
}

#[test]
fn a_repeated_next_cannot_reuse_an_input_consumed_before_a_pause() {
    let program = "fn wrap(old:WorldSnapshot) { write(old); MAIN }
        patch mark on wrap { around(item) { BASE } }
        patch again on mark { around { BODY } }
        LAST
        task run() { wrap(snapshot()) }";
    for (main, base, body, last, reason) in [
        ("yield", "next(item)", "next();next()", "", Some("挂起")),
        ("", "next(item);yield", "next();next()", "", Some("挂起")),
        ("yield", "next(snapshot())", "next();next()", "", None),
        ("", "next(item)", "next();next();yield", "", None),
        (
            "",
            "next(item)",
            "next()",
            "patch late on again {after{yield}}",
            None,
        ),
        (
            "",
            "next(item)",
            "next()",
            "patch late on again {around{yield;next()}}",
            Some("挂起"),
        ),
        (
            "",
            "next(item)",
            "#pass next()",
            "patch late on again at #pass {after{yield}}",
            None,
        ),
        (
            "",
            "next(item)",
            "#pass next()",
            "patch late on again at #pass {before{yield}}",
            Some("挂起"),
        ),
    ] {
        let source = program
            .replace("MAIN", main)
            .replace("BASE", base)
            .replace("BODY", body)
            .replace("LAST", last);
        check(&[module(&source)], reason);
    }
}

#[test]
fn indirect_clauses_inherit_suspension_only_from_used_defaults() {
    let program = "fn hook() {}
        task run() { let old=snapshot(); hook(); write(old) }
        patch mark on run at call hook { before {} }
        patch stall on mark { before { wait(ARG) } }";
    for definitions in [
        "fn wait(n:i32=later()) {}\nfn later()->i32 { yield; 1 }",
        "fn wait(n:i32=#spot 1) {}\npatch delay on wait at #spot {before{yield}}",
    ] {
        let app = format!("{program}\n{definitions}");
        check(&[module(&app.replace("ARG", ""))], Some("挂起"));
        check(&[module(&app.replace("ARG", "3"))], None);
    }
}

#[test]
fn forwarding_a_borrowed_closure_does_not_make_it_safe_to_queue() {
    let files = [module(
        "task run(cb:fn()->WorldSnapshot) {}
        fn forward(cb:fn()->WorldSnapshot) { start run(cb) }
        fn queue() { let old=snapshot(); forward(fn(){ old }) }",
    )];
    for outcome in [build(&files).map(drop), emit_artifacts(&files).map(drop)] {
        let error = outcome.unwrap_err().join("\n");
        assert!(
            error.contains("不逃逸") && error.contains("排队"),
            "{error}"
        );
    }
}

#[test]
fn fresh_values_and_nonescaping_synchronous_callbacks_stay_legal() {
    for source in [
        "fn apply(cb:fn()->WorldSnapshot) { write(cb()) }
         fn run(){ let old=snapshot(); apply(fn(){ old }) }",
        "fn wait()->i32 { yield; 1 }
         fn wrap(old:WorldSnapshot,n:i32=wait()) { write(old) }
         task run() { wrap(snapshot(),1) }",
        "fn wrap(old:WorldSnapshot) { write(old) }
         patch stall on wrap { around(item) { yield; next(snapshot()) } }
         task run() { wrap(snapshot()) }",
        "task run(){ var old=snapshot(); write(old); yield; old=snapshot(); write(old) }",
        "task run(flag:bool){ let old=snapshot(); if flag { yield; return }; write(old) }",
        "task run(){ loop { let fresh=snapshot(); write(fresh); yield } }",
        "fn make()->WorldSnapshot { yield; snapshot() }
         task run() { write(make()) }",
        "task later(cb:escaping fn(WorldSnapshot)->WorldSnapshot) {}
         fn run(){ start later(fn(old:WorldSnapshot){ old }) }",
    ] {
        check(&[module(source)], None);
    }
}

#[test]
fn synchronous_parameters_and_return_values_remain_usable_in_each_segment() {
    check(
        &[module(
            "struct Item { old:WorldSnapshot }
         fn identity<T>(x:T)->T { x }
         fn pass(old:WorldSnapshot)->Item { Item { old:identity(old) } }
         fn sync(old:WorldSnapshot) { write(pass(old).old) }
         fn save() { sync(snapshot()) }
         task started(n:i32) { save(); yield; save() }
         fn queue() { start started(1) }
         task run() {
            let early=snapshot()
            sync(early)
            yield
            let late=snapshot()
            sync(late)
         }",
        )],
        None,
    );
}

#[test]
fn a_same_named_ordinary_record_is_not_a_save_handle() {
    for package in ["std.shell", "other"] {
        let file = SourceFile {
            path: "ordinary.fox".into(),
            is_mod: false,
            text: format!(
                "module {package} : sim
                struct WorldSnapshot {{}}
                var cache:WorldSnapshot=default
                action later(x:WorldSnapshot) {{}}
                fn queue() {{ schedule(later(cache),frames:1) }}"
            ),
        };
        check(&[file], None);
    }
}

#[test]
fn source_session_keeps_snapshot_calls_inside_the_running_segment() {
    use faux::{code::Value, run::Session};
    let file = module(
        "var n:i32=0
        enum Envelope { Recorded(WorldSnapshot), Skip }
        fn early()->WorldSnapshot { n+=1; snapshot() }
        fn pack()->Envelope { Envelope.Recorded(early()) }
        fn consume(e:Envelope) { n+=10 }
        fn run()->i32 { consume(pack()); n }",
    );
    let mut session = Session::new(build(&[file]).unwrap().code, &[]).unwrap();
    for name in ["std.shell.early", "std.shell.pack"] {
        assert!(session.call(name, vec![]).is_err());
        assert!(session.call_json(name, &[]).is_err());
    }
    assert!(
        session
            .call("std.shell.consume", vec![Value::Unit])
            .is_err()
    );
    assert_eq!(
        session.call("std.shell.run", vec![]).unwrap(),
        Value::Int(11)
    );
}

#[test]
fn a_stored_closure_cannot_hide_a_snapshot_in_a_generic_or_nested_environment() {
    for source in [
        "var retained:[fn()->WorldSnapshot]=[]
         fn entry(){ let old=snapshot(); retained=[fn(){old}] }",
        "var retained:[sim fn()]=[]
         fn capture<T>(context:[T],x:T)->[T] { [x] }
         fn entry(){ let old=snapshot(); retained=capture(retained,fn(){write(old)}) }",
        "var retained:[fn()->WorldSnapshot]=[]
         fn remember<T>(old:T)->[fn()->T] { [fn(){old}] }
         fn entry(){ retained=remember(snapshot()) }",
        "struct Holder { items:[fn()->WorldSnapshot] }
         var retained:[sim fn()]=[]
         fn entry(){ let old=snapshot(); let h=Holder{items:[fn(){old}]}; retained=[fn(){write(h.items[0]())}] }",
    ] {
        check(&[module(source)], Some("存储"));
    }
}

#[test]
fn snapshot_callbacks_can_use_a_local_slot_but_cannot_outlive_the_segment() {
    for source in [
        "task entry(){ let old=snapshot(); let cb:fn()->WorldSnapshot=fn(){old}; yield; write(cb()) }",
        "task entry(){ let old=snapshot(); let arr:[fn()->WorldSnapshot]=[fn(){old}]; yield; write(arr[0]()) }",
    ] {
        check(&[module(source)], Some("挂起"));
    }
    check(
        &[module(
            "task later(arr:[fn()->WorldSnapshot]){ write(arr[0]()) }
             fn entry(){ let old=snapshot(); start later([fn(){old}]) }",
        )],
        Some("排队"),
    );
    for source in [
        "fn entry(){ let old=snapshot(); let cb:fn()->WorldSnapshot=fn(){old}; write(cb()) }",
        "var retained:[sim fn()->WorldSnapshot]=[]
         fn entry(){ retained=[fn(){snapshot()}] }
         fn later(){ write(retained[0]()) }",
        "var retained:[fn(WorldSnapshot)->WorldSnapshot]=[]
         fn entry(){ retained=[fn(old:WorldSnapshot){old}] }",
    ] {
        check(&[module(source)], None);
    }
}

#[test]
fn a_closure_containing_a_snapshot_cannot_leave_through_a_host_result() {
    let files = [module(
        "fn read()->[fn()->WorldSnapshot] { let old=snapshot(); [fn(){old}] }
         fn sync(){ write(read()[0]()) }",
    )];
    let mut session = faux::run::Session::new(build(&files).unwrap().code, &[]).unwrap();
    let error = session.call("std.shell.read", vec![]).unwrap_err();
    assert_eq!(error.kind, "UnknownFunction");
    session.call("std.shell.sync", vec![]).unwrap();
}
