use faux::{SourceFile, code::Value};
use faux_pipeline::release::Release;
use serde_json::json;

const HOST: &str = "module jobs : sim
fn apply(n:own i32)->i32 { n+1 }
fn run(n:i32)->i32 { let x=n; #charge apply(move x) }";

fn sources(texts: &[&str]) -> Vec<SourceFile> {
    texts
        .iter()
        .enumerate()
        .map(|(i, s)| SourceFile {
            text: s.to_string(),
            path: format!("{i}.fox"),
            is_mod: i > 0,
        })
        .collect()
}

fn compare(texts: &[&str], expected: i32) {
    let files = sources(texts);
    let mut source = faux::run::Session::new(faux::build(&files).unwrap().code, &[]).unwrap();
    assert_eq!(
        source.call("jobs.run", vec![Value::Int(1)]).unwrap(),
        Value::Int(expected.into())
    );
    let compiled = Release::compile(&files).unwrap();
    let restored = Release::decode(&compiled.encode().unwrap()).unwrap();
    let mut instance = restored.instantiate().unwrap();
    assert_eq!(instance.invoke("jobs::run", &[json!(1)]).unwrap(), expected);
}

#[test]
fn replacements_can_transfer_fresh_expressions_or_local_values_without_moving_the_input() {
    let host = format!(
        "{HOST}
        fn charge(f:fn(own i32)->i32)->i32 {{ #direct f(move 5) }}"
    );
    let host = host.replace(
        "#charge apply(move x)",
        "#charge apply(move x)+100*charge(fn(i:own i32){i+4})",
    );
    for target in ["jobs.apply", "jobs.run at #charge"] {
        let patch = format!(
            "module price : sim
            fn inc(n:i32)->i32 {{ n+1 }}
            patch adjust on {target} {{ around(x) {{
                let value=inc(x)
                next(move value)+next(move 7)+x
            }} }}"
        );
        compare(&[&host, &patch], 912);
        let second="module finance : sim
            patch second on jobs.charge at #direct { around(incoming){next(move (incoming+1))+incoming} }";
        compare(&[&host, &patch, second], 1512);
    }
}

const FORWARD: &str = "module fees : sim
fn inc(n:i32)->i32 { n+1 }
patch adjust on jobs.apply { around(item){ #pass next(move item) } }";

fn reject(texts: &[&str]) {
    let files = sources(texts);
    for message in [
        faux::build(&files).err().unwrap_or_default().join("\n"),
        Release::compile(&files).err().unwrap_or_default(),
    ] {
        assert!(message.contains("移交"), "{texts:?} {message}");
    }
}

#[test]
fn an_open_notice_cannot_repeat_a_downstream_transfer_or_observe_it_afterwards() {
    for site in ["", "at body", "at #pass"] {
        for code in [
            "next()+next()",
            "let prior=next(); prior+host.item",
            "loop { next() }; 0",
        ] {
            let child = format!(
                "module more : sim
              patch twice on fees.adjust {site} {{ around {{ {code} }} }}"
            );
            reject(&[HOST, FORWARD, &child]);
        }
        let child = format!(
            "module more : sim
              patch twice on fees.adjust {site} {{ around {{ let copy=host.item; next()+copy }} }}"
        );
        compare(&[HOST, FORWARD, &child], 3);
    }
    reject(&[
        HOST,
        &FORWARD.replace("next(move item)", "next(move item)+host.n"),
    ]);
    let tail = FORWARD.replace("next(move item)", "next(move item)+#late inc(1)");
    reject(&[
        HOST,
        &tail,
        "module more : sim
            patch read on fees.adjust at #late { around(value){ next(value)+host.item } }",
    ]);
    let once = "module more : sim
           patch forward on fees.adjust at #pass { around { #inner next()+1 } }";
    let third = "module last : sim
           patch repeat on more.forward at #inner { around { next()+next() } }";
    reject(&[HOST, FORWARD, once, third]);
    compare(
        &[
            HOST,
            FORWARD,
            once,
            &third.replace("repeat on", "repeat when false on"),
        ],
        3,
    );
}

#[test]
fn call_arguments_are_moved_before_the_call_window_but_not_before_the_expression() {
    reject(&[
        HOST,
        "module more : sim
        patch change on jobs.run at #charge { around(value){ next(move value)+host.x } }",
    ]);
    reject(&[
        HOST,
        "module more : sim
        patch change on jobs.run at expr #charge { around { next()+next() } }",
    ]);
    compare(
        &[
            HOST,
            "module more : sim
        patch change on jobs.run at expr #charge { around { host.x+next() } }",
        ],
        3,
    );
    compare(
        &[
            HOST,
            "module more : sim
        patch change on jobs.run at #charge { around(value){ next(move value)+next(move 3) } }",
        ],
        6,
    );
}

#[test]
fn independent_edits_and_their_explicit_order_recheck_the_final_ownership_flow() {
    let once = "module more : sim
           patch forward on fees.adjust at #pass { around { #inner next()+1 } }";
    let layer = "module later : sim
           patch repeat on more.forward at #inner { around { next()+next() } }";
    let fixed = FORWARD.replace("next(move item)", "next(move 4)");
    compare(&[HOST, &fixed, once, layer], 11);
    let mut parts = faux::emit_artifacts(&sources(&[HOST, FORWARD, once])).unwrap();
    parts.push(
        faux::emit_artifacts(&sources(&[HOST, &fixed, once, layer]))
            .unwrap()
            .pop()
            .unwrap(),
    );
    let error = faux_pipeline::link::link(parts, None).err().unwrap();
    assert!(error.contains("移交"), "{error}");
    let base = Release::compile(&sources(&[HOST, &fixed, once, layer])).unwrap();
    let error = base
        .edit(&json!([{"revise":"fees::adjust","body":"{ #pass next(move item) }"}]))
        .err()
        .unwrap();
    assert!(error.contains("移交"), "{error}");
    assert_eq!(
        base.instantiate()
            .unwrap()
            .invoke("jobs::run", &[json!(1)])
            .unwrap(),
        11
    );
    let replacement = "module ignore : sim
        patch no on fees.adjust { replace { 7 } }";
    let repeat = "module call : sim
        patch twice on fees.adjust { around { next()+next() } }";
    compare(&[HOST, FORWARD, repeat, replacement], 14);
    let ordered = replacement.replace("replace", "order before call.twice\n replace");
    compare(&[HOST, FORWARD, repeat, &ordered], 7);
}

#[test]
fn aliases_and_added_match_arms_cannot_recover_an_already_moved_slot() {
    let alias = FORWARD.replace(
        "#pass next(move item)",
        "alias prior=item; #pass next(move item)",
    );
    reject(&[
        HOST,
        &alias,
        "module more : sim
        patch peek on fees.adjust at #pass { around { next()+host.prior } }",
    ]);
    compare(
        &[
            HOST,
            &alias,
            "module more : sim
        patch peek on fees.adjust at #pass { around { host.prior+next() } }",
        ],
        3,
    );
    let jobs = "module jobs : sim
        enum Price { Free, Paid(i32) }
        fn apply(n:own i32)->Price { Price.Paid(n) }
        fn run(n:i32)->i32 {
            let x=n
            match apply(move x) { Price.Free=>0, Price.Paid(value)=>value }
        }";
    let add = "module more : sim
        use jobs.*
        extend Price { Other else Price.Free }
        patch fee on jobs.run at match Price { case Price.Other { host.x } }";
    reject(&[jobs, add]);
    compare(&[jobs, &add.replace("host.x", "host.n")], 1);
}

#[test]
fn ordinary_inputs_can_be_moved_into_an_owned_slot_but_positions_cannot() {
    let jobs = "module jobs : sim
        fn pair(n:i32,v:own i32)->i32 { n+10*v }
        fn run(n:i32)->i32 { let v=n+2; #charge pair(n,move v) }";
    let edit = "module fees : sim
        patch adjust on jobs.run at #charge { around(n,v) { next(v,move n) } }";
    compare(&[jobs, edit], 13);
    compare(
        &[jobs, &edit.replace("jobs.run at #charge", "jobs.pair")],
        13,
    );
    let invalid = edit.replace("next(v,move n)", "next(v,move n)+n");
    let files = sources(&[jobs, &invalid]);
    assert!(faux::build(&files).is_err());
    assert!(Release::compile(&files).is_err());

    let borrowed = jobs
        .replace("pair(n:i32", "pair(n:ref i32")
        .replace("pair(n,move", "pair(&n,move");
    let pass = edit.replace("next(v,move n)", "next(&n,move v)");
    compare(&[&borrowed, &pass], 31);
    let bad = pass.replace("move v", "move n");
    assert!(Release::compile(&sources(&[&borrowed, &bad])).is_err());
    let mut graph = faux::emit_artifacts(&sources(&[&borrowed, &pass])).unwrap();
    let nodes = &mut graph[1].patches[0].body.as_mut().unwrap().nodes;
    for node in nodes {
        if let faux::core::Op::LocalPos { slot } = &mut node.op
            && slot == "v"
        {
            *slot = "n".into();
        }
    }
    let message = faux_pipeline::link::link(graph, None).err().unwrap();
    assert!(message.contains("消耗整个拥有槽"), "{message}");
}

#[test]
fn frozen_and_runtime_calls_consume_owned_arguments_at_the_same_point() {
    let jobs = format!(
        "{HOST}
        const frozen:i32=run(1)
        fn total()->i32 {{100*frozen+run(1)}}"
    );
    let patch = "module fee : sim
        patch adjust on jobs.apply { around(input) {
            let n=input+1
            next(move n)+next(move 7)+input
        } }";
    let indirect = jobs.replace("apply(move x)", "invoke(move x)").replace(
        "fn run(n",
        "fn invoke(x:own i32)->i32 { let f:fn(own i32)->i32=apply; f(move x) }\nfn run(n",
    );
    for host in [&jobs, &indirect] {
        let base = Release::compile(&sources(&[host])).unwrap();
        let edited = base.edit(&json!([{"add":patch}])).unwrap();
        let restored = Release::decode(&edited.encode().unwrap()).unwrap();
        for (program, texts, expected) in [
            (&base, vec![host.as_str()], 202),
            (&restored, vec![host.as_str(), patch], 1212),
        ] {
            let mut source =
                faux::run::Session::new(faux::build(&sources(&texts)).unwrap().code, &[]).unwrap();
            assert_eq!(
                source.call("jobs.total", vec![]).unwrap(),
                Value::Int(expected.into())
            );
            assert_eq!(
                program
                    .instantiate()
                    .unwrap()
                    .invoke("jobs::total", &[])
                    .unwrap(),
                expected
            );
        }
    }
}

#[test]
fn a_staged_slot_with_a_null_payload_can_only_be_transferred_once() {
    let text = "module jobs : sim
fn empty(n:own i32?)->i32 { n ?? 2 }
fn run(n:i32)->i32 { let x:i32?=none; let y:i32?=none; empty(move x)+empty(move y) }
const frozen:i32=run(1)
fn total()->i32 { frozen }";
    let mut modules = faux::emit_artifacts(&sources(&[text])).unwrap();
    let good = Release::compile(&sources(&[text])).unwrap();
    assert_eq!(
        good.instantiate()
            .unwrap()
            .invoke("jobs::total", &[])
            .unwrap(),
        4
    );
    let run = modules[0]
        .decls
        .iter_mut()
        .find(|d| d.id.name == "run")
        .unwrap();
    let mut slots = run
        .body
        .as_mut()
        .unwrap()
        .nodes
        .iter_mut()
        .filter_map(|n| match &mut n.op {
            faux::core::Op::LocalPos { slot } => Some(slot),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(slots.len(), 2);
    *slots[1] = slots[0].clone();
    // 早期链接允许依赖尚未冻结的登记表，最后求值发生在完整装载时。
    let script = serde_json::from_value(json!({"frames":0})).unwrap();
    let why = faux_pipeline::load(modules, &script).err().unwrap();
    assert!(why.contains("移交"), "{why}");
}
