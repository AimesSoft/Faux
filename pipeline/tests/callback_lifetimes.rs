//! 装载旧模块时重查回调的使用，不能只依赖生成模块时的检查。
use faux::{SourceFile, core::Artifact, emit_artifacts};
use faux_pipeline::{evolution::Revision, link::link, release::Release};
use serde_json::json;

fn source(text: &str, is_mod: bool) -> SourceFile {
    SourceFile {
        path: format!("{}.fox", text.split_whitespace().nth(1).unwrap()),
        text: text.into(),
        is_mod,
    }
}

const SERVICE: &str = "module service : sim
fn forward(cb:fn()->i32)->i32 { cb() }
fn run(cb:fn()->i32)->i32 { forward(cb) }
fn entry()->i32 { let x=42; run(fn(){x}) }";

const RULE: &str = "module rule : sim
var history:i32=0
fn direct(cb:fn()->i32)->i32 { cb() }
fn pass(n:i32, cb:fn()->i32)->i32 { n + cb() }
fn read()->i32 { history }
task later(cb:fn()->i32){ history=cb() }
action delay(cb:fn()->i32){ history=cb() }
patch watch on service.run { before { BODY } }";

// 先生成允许保留回调的模块，再把契约还原为旧版曾发射的不逃逸形式。
// 导入、声明、捕获和读取仍一致，装载器只能从使用位置发现问题。
fn borrowed(files: &[SourceFile]) -> Vec<Artifact> {
    let modules = emit_artifacts(files).unwrap();
    let encoded = serde_json::to_string(&modules)
        .unwrap()
        .replace("\"escaping\":true", "\"escaping\":false");
    serde_json::from_str(&encoded).unwrap()
}

fn rejected(modules: Vec<Artifact>, reason: &str) {
    for error in [
        link(modules.clone(), None).err(),
        Revision::from_modules(modules, 1)
            .err()
            .map(|e| e.to_string()),
    ] {
        let error = error.expect("旧模块不应保留借来的回调");
        assert!(
            error.contains("不逃逸") && error.contains(reason),
            "{error}"
        );
    }
}

#[test]
fn loaded_module_checks_the_use_of_local_and_captured_callbacks() {
    for (body, reason) in [
        ("let cache=host.cb", "只能调用"),
        ("let cache=[host.cb]", "只能调用"),
        ("start later(host.cb)", "排队"),
        ("schedule(delay(host.cb),frames:1)", "排队"),
    ] {
        let rule = RULE.replace("BODY", body);
        let service = SERVICE.replace("run(cb:fn", "run(cb:escaping fn");
        let modules = borrowed(&[source(&service, false), source(&rule, true)]);
        rejected(modules, reason);
        let direct = rule
            .replace(
                "patch watch on service.run { before",
                "fn run(cb:escaping fn()->i32)",
            )
            .replace("host.cb", "cb");
        let direct = direct.strip_suffix(" }").unwrap();
        rejected(borrowed(&[source(direct, false)]), reason);
    }
}

#[test]
fn a_specialization_does_not_give_value_parameters_a_borrowing_contract() {
    let service = "module service : sim
        var retained:[escaping fn()->i32]=[]
        fn capture<T>(context:[T],x:T)->[T] { [x] }
        fn receive(f:escaping fn()->i32) { retained=capture(retained,f) }";
    let files = [source(service, false)];
    Revision::from_modules(emit_artifacts(&files).unwrap(), 1).unwrap();
    rejected(borrowed(&files), "只能调用");

    for declaration in [
        "fn forward<T>(x:T,cb:fn(T)->T)->T { cb(x) }",
        "interface Visit { fn run(self,cb:fn(Self)->Self)->Self }
         impl Visit for i32 { fn run(self,cb:fn(i32)->i32)->i32 { cb(self) } }
         fn forward<T:Visit>(x:T,cb:fn(T)->T)->T { x.run(cb) }",
    ] {
        let explicit = format!(
            "module service : sim
             {declaration}
             fn receive(f:fn(i32)->i32)->i32 {{ forward(15,f) }}
             fn entry()->i32 {{ let x=12; receive(fn(n:i32){{x+n}}) }}"
        );
        let mut app = Release::compile(&[source(&explicit, false)])
            .unwrap()
            .instantiate()
            .unwrap();
        assert_eq!(app.invoke("service::entry", &[]).unwrap(), 27);
    }
}

#[test]
fn generic_next_preserves_ready_values_but_cannot_store_a_borrow() {
    let service = "module service : sim
        var retained:[escaping fn()->i32]=[]
        fn capture<T>(g:escaping fn()->i32,context:[T],x:T,y:T)->[T] { [x] }
        fn seven()->i32 {7}
        fn nine()->i32 {9}
        fn receive(f:escaping fn()->i32) { retained=#here capture(f,retained,seven,nine) }
        fn entry()->i32 { let x=27; receive(fn(){x}); retained[0]() }";
    for (replacement, result) in [
        ("host.f", None),
        ("g", None),
        ("left", Some(7)),
        ("right", Some(9)),
    ] {
        let rule = format!(
            "module rule : sim
            patch log on service.receive at #here {{
                around(g,empty,left,right) {{ next(g,empty,{replacement},left) }}
            }}"
        );
        let modules = borrowed(&[source(service, false), source(&rule, true)]);
        if let Some(expected) = result {
            Revision::from_modules(modules, 1).unwrap();
            let inputs = [
                source(&service.replace("escaping ", ""), false),
                source(&rule, true),
            ];
            let mut app = Release::compile(&inputs).unwrap().instantiate().unwrap();
            assert_eq!(app.invoke("service::entry", &[]).unwrap(), expected);
        } else {
            rejected(modules, "next");
        }
    }
}

#[test]
fn changes_and_revisions_preserve_synchronous_forwarding_only() {
    let base = Release::compile(&[source(SERVICE, false)]).unwrap();
    let rule = RULE.replace("BODY", "history=host.cb()+pass(1,host.cb)");
    let added = base.edit(&json!([{"add":rule}])).unwrap();
    let edit = json!([{"revise":"rule::watch","body":"{ let f=direct; history=f(host.cb) }"}]);
    let revised = added.edit(&edit).unwrap();
    for (version, expected) in [(added, 85), (revised, 42)] {
        let reopened = Release::decode(&version.encode().unwrap()).unwrap();
        for body in [
            "start later(host.cb)",
            "schedule(delay(host.cb),frames:1)",
            "let a=[host.cb]",
        ] {
            for error in [
                base.edit(&json!([{"add":RULE.replace("BODY",body)}])).err(),
                reopened
                    .edit(&json!([{"revise":"rule::watch","body":format!("{{ {body} }}")}]))
                    .err(),
            ] {
                let error = error.unwrap();
                assert!(error.contains("不逃逸"), "{error}");
            }
        }
        let mut app = reopened.instantiate().unwrap();
        assert_eq!(app.invoke("service::entry", &[]).unwrap(), 42);
        assert_eq!(app.invoke("rule::read", &[]).unwrap(), expected);
    }
}

#[test]
fn queued_next_distinguishes_ready_inputs_captures_and_synchronous_entry_advice() {
    for (kind, queue) in [
        ("task", "start later(named)"),
        ("action", "schedule(later(named),frames:1)"),
    ] {
        let service = format!(
            "module queue : sim
            var value:i32=0
            fn read()->i32{{value}}
            fn named()->i32 {{ 7 }}
            {kind} later(cb:fn()->i32) {{ value=cb() }}
            fn submit(cb:escaping fn()->i32) {{ {queue} }}
            fn run() {{ let x=42; submit(fn(){{x}}) }}"
        );
        let ext = "module observer : sim
            patch replace_it on queue.submit at call later { around(ready) { next(host.cb) } }";
        let files = [source(&service, false), source(ext, true)];
        rejected(borrowed(&files), "排队");
        for (src, rule, expected) in [
            (service.clone(), ext.to_owned(), 42),
            (
                service.replace("escaping ", ""),
                ext.replace("host.cb", "ready"),
                7,
            ),
            (
                service.replace("escaping ", ""),
                ext.replace("submit at call later", "later"),
                7,
            ),
        ] {
            let app = Release::compile(&[source(&src, false), source(&rule, true)]).unwrap();
            let mut instance = app.instantiate().unwrap();
            instance.call("queue::run").unwrap();
            assert_eq!(instance.invoke("queue::read", &[]).unwrap(), 0);
            for _ in 0..2 {
                instance.drain_once().unwrap();
            }
            assert_eq!(instance.invoke("queue::read", &[]).unwrap(), expected);
        }
    }
}

#[test]
fn independently_compiled_patch_cannot_extend_a_host_callback_lifetime() {
    let service = "module service : sim
        fn sync() {}
        fn run(cb:escaping fn()->i32) { #trigger sync() }";
    let rule = RULE
        .replace("on service.run", "on service.run at #trigger")
        .replace("BODY", "start later(host.cb)");
    let mut modules = emit_artifacts(&[source(service, false), source(&rule, true)]).unwrap();
    Revision::from_modules(modules.clone(), 1).unwrap();
    let shorter = service.replace("escaping ", "");
    modules[0] = emit_artifacts(&[source(&shorter, false)])
        .unwrap()
        .remove(0);
    rejected(modules, "捕获");
}

#[test]
fn advice_cannot_keep_an_older_call_window_contract() {
    let service = "module service : sim
        fn sync(callback:escaping fn()->i32) {}
        fn run(cb:escaping fn()->i32) { #trigger sync(cb) }";
    let rule = "module rule : sim
        task later(callback:fn()->i32) {}
        patch observe on service.run at #trigger {around(f){start later(f);next(f)} }";
    let mut modules = emit_artifacts(&[source(service, false), source(rule, true)]).unwrap();
    Revision::from_modules(modules.clone(), 1).unwrap();
    let shorter = service.replace("callback:escaping fn", "callback:fn");
    modules[0] = emit_artifacts(&[source(&shorter, false)])
        .unwrap()
        .remove(0);
    rejected(modules, "调用");
}

#[test]
fn captured_local_uses_its_own_contract_even_when_shadowing_a_parameter() {
    let service = "module service : sim
        fn sync()->i32 {13}
        fn run(cb:fn()->i32)->i32 {let old=cb(); let cb=fn(){7};old+#trigger sync()}
        fn entry()->i32 {let x=42;run(fn(){x})}";
    let rule = RULE
        .replace("on service.run", "on service.run at #trigger")
        .replace("BODY", "start later(host.cb)");
    let files = [source(service, false), source(&rule, true)];
    let release = Release::compile(&files).unwrap();
    let mut app = release.instantiate().unwrap();
    assert_eq!(app.invoke("service::entry", &[]).unwrap(), 55);
    app.drain_once().unwrap();
    assert_eq!(app.invoke("rule::read", &[]).unwrap(), 7);
    let mut modules = emit_artifacts(&files).unwrap();
    let shorter = service.replace("let cb=", "let cb:fn()->i32=");
    modules[0] = emit_artifacts(&[source(&shorter, false)])
        .unwrap()
        .remove(0);
    rejected(modules, "捕获");
}

#[test]
fn changing_a_nested_callback_lifetime_rechecks_both_sides_of_a_call() {
    for (service, rule, reason) in [
        ("module service : sim
          fn anchor() {}
          fn run(cb:fn()->i32, f:fn(fn()->i32)->i32) { #here anchor() }",
         "module observer : sim
          var value:i32=0
          patch log on service.run at #here {before{value=host.f(host.cb)}}", "捕获"),
        ("module service : sim
          fn anchor(pass:fn(fn()->i32)->i32) {}
          fn run(cb:fn()->i32, f:fn(fn()->i32)->i32) { #here anchor(f) }",
         "module observer : sim
          var value:i32=0
          patch log on service.run at #here {around(handler){value=handler(host.cb);next(handler)}}", "调用"),
    ] {
        let mut modules = emit_artifacts(&[source(service,false),source(rule,true)]).unwrap();
        Revision::from_modules(modules.clone(),1).unwrap();
        let changed = service.replace(":fn(fn",":fn(escaping fn");
        modules[0]=emit_artifacts(&[source(&changed,false)]).unwrap().remove(0);
        rejected(modules,reason);
    }
}

#[test]
fn a_specialized_lambda_cannot_claim_to_borrow_a_value_parameter() {
    let text = "module callbacks : sim
        fn maker<T>(context:[T])->escaping fn(T)->[T] { fn(x:T){ [x] } }
        var retained:[escaping fn()->i32]=[]
        fn receive(f:escaping fn()->i32) {
            let keep:escaping fn(escaping fn()->i32)->[escaping fn()->i32]=maker(retained)
            retained=keep(f)
        }
        fn entry()->i32 { let x=27; receive(fn(){x}); retained[0]() }";
    let files = [source(text, false)];
    let mut app = Release::compile(&files).unwrap().instantiate().unwrap();
    assert_eq!(app.invoke("callbacks::entry", &[]).unwrap(), 27);
    rejected(borrowed(&files), "特化");
}

#[test]
fn method_calls_and_next_use_the_declared_self_parameter() {
    let service = "module callbacks : sim
        interface Values { fn store(self,x:Self)->[Self] }
        impl<T> Values for T { fn store(self,x:Self)->[Self] { [x] } }
        fn named()->i32 { 7 }
        var retained:[escaping fn()->i32]=[named]
        fn receive(f:escaping fn()->i32) { retained=#here retained[0].store(f) }
        fn entry()->i32 { let x=27; receive(fn(){x}); retained[0]() }";
    rejected(borrowed(&[source(service, false)]), "只能调用");
    let named = service.replace("store(f)", "store(named)");
    let patch = "module observer : sim
        patch log on callbacks.receive at #here { around(first,ready){ next(first,host.f) } }";
    rejected(borrowed(&[source(&named, false), source(patch, true)]), "next");
    let same = patch.replace("host.f", "ready");
    let files = [source(&named.replace("escaping ", ""), false), source(&same, true)];
    let mut app = Release::compile(&files).unwrap().instantiate().unwrap();
    assert_eq!(app.invoke("callbacks::entry", &[]).unwrap(), 7);
}
