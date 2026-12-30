use faux::{SourceFile, code::Value as Product};
use faux_pipeline::release::Release;
use serde_json::json;

fn files(texts: &[&str]) -> Vec<SourceFile> {
    texts
        .iter()
        .enumerate()
        .map(|(i, text)| SourceFile {
            path: format!("absent/{i}.fox"),
            text: text.to_string(),
            is_mod: i > 0,
        })
        .collect()
}
fn check(texts: &[&str], n: i32, expected: i32) {
    let input = files(texts);
    let mut source = faux::run::Session::new(faux::build(&input).unwrap().code, &[]).unwrap();
    assert_eq!(
        source
            .call("callbacks::read", vec![Product::Int(n.into())])
            .unwrap(),
        Product::Int(expected.into())
    );
    let release = Release::compile(&input).unwrap();
    let release = Release::decode(&release.encode().unwrap()).unwrap();
    assert_eq!(
        release
            .instantiate()
            .unwrap()
            .invoke("callbacks::read", &[json!(n)])
            .unwrap(),
        expected
    );
}
const HOST: &str = "module callbacks : sim
var seen:i32=0
fn touch(n:i32)->i32 { seen+=1; n }
fn run(f:fn(i32)->i32,n:i32)->i32 { #spot f(touch(n)) }
fn read(n:i32)->i32 { seen=0; let v=run(fn(x:i32){ x*2+n },n); 100*v+seen }";
#[test]
fn replacing_indirect_apply_preserves_argument_evaluation() {
    check(&[HOST], 3, 901);
    check(
        &[
            HOST,
            "module updates : sim
patch adjust on callbacks.run at #spot { replace(x) { 7 } }",
        ],
        3,
        701,
    );
}
#[test]
fn replacing_the_whole_indirect_expression_skips_argument_evaluation() {
    check(
        &[
            HOST,
            "module updates : sim
patch adjust on callbacks.run at expr #spot { replace { 7 } }",
        ],
        3,
        700,
    );
}
#[test]
fn repeated_next_preserves_the_target_and_only_rebinds_arguments() {
    check(
        &[
            HOST,
            "module updates : sim
patch adjust on callbacks.run at #spot { around(x){ next(x+1)+next(x) } }",
        ],
        3,
        2001,
    );
}

#[test]
fn a_release_can_replace_either_stage_and_republish_with_a_typed_window() {
    let base = Release::compile(&files(&[HOST])).unwrap();
    for (key, expected) in [("spot", 701), ("spot$expr", 700)] {
        let edited=base.edit(&json!([{"patch":"more::apply","target":"callbacks::run","key":key,"op":"replace","value":7}])).unwrap();
        let current = Release::decode(&edited.encode().unwrap()).unwrap();
        assert_eq!(
            current
                .instantiate()
                .unwrap()
                .invoke("callbacks::read", &[json!(3)])
                .unwrap(),
            expected
        );
        let mut graph = current.modules().to_vec();
        let params = &mut graph[1].patches[0].api.params;
        if key == "spot" {
            assert_eq!(params.len(), 1);
            assert_eq!(params[0].key, "arg0");
            params[0].mode = faux::core::Mode::Inout;
            let script = serde_json::from_value(json!({"frames":0})).unwrap();
            assert!(faux_pipeline::load(graph, &script).is_err());
        } else {
            assert!(params.is_empty());
        }
    }
}

const FROZEN: &str = "module callbacks : sim
fn choose(count:inout i32,bias:i32)->escaping fn(i32)->i32 {
    count+=10
    fn(x:i32){ x+bias }
}
fn mark(count:inout i32,n:i32)->i32 { count+=1; n }
fn run(n:i32)->i32 {
    var count=0
    let v=#spot choose(&count,n)(mark(&count,n))
    100*v+count
}
const stored:i32=run(3)
fn read(n:i32)->i32 { run(n) }
fn frozen()->i32 { stored }";

#[test]
fn once_only_callee_arguments_and_captures_agree_before_and_after_freezing() {
    for (change, expected) in [
        ("at #spot { replace(x){7} }", 711),
        ("at expr #spot { replace {7} }", 700),
        ("at #spot { around(x){ next(x+1)+next(x) } }", 1311),
        ("at expr #spot { around { next()+next() } }", 1222),
    ] {
        let edit = format!("module sale : sim\npatch change on callbacks.run {change}");
        check(&[FROZEN, &edit], 3, expected);
        let release = Release::compile(&files(&[FROZEN, &edit])).unwrap();
        assert_eq!(
            release
                .instantiate()
                .unwrap()
                .invoke("callbacks::frozen", &[])
                .unwrap(),
            expected
        );
    }
}

const BORROWED: &str = "module callbacks : sim
fn bump(first:inout i32,second:inout i32)->i32 { first+=1; second+=2; first+second }
fn run(i:i32)->i32 {
    var items=[3,7]
    let f:fn(inout i32,inout i32)->i32=bump
    let v=#spot f(&items[0],&items[i])
    100*v+10*items[0]+items[1]
}
const stored:i32=run(1)
fn read(n:i32)->i32 { run(n) }
fn frozen()->i32 { stored }";

#[test]
fn indirect_next_preserves_locations_and_rechecks_aliases() {
    let around = "module sale : sim
patch change on callbacks.run at #spot { around(a,b) { next(&b,&a) } }";
    check(&[BORROWED, around], 1, 1358);
    let release = Release::compile(&files(&[BORROWED, around])).unwrap();
    assert_eq!(
        release
            .instantiate()
            .unwrap()
            .invoke("callbacks::frozen", &[])
            .unwrap(),
        1358
    );
    for bad in [
        "next(&a,&a)",
        "next(&host.items[1],&host.items[host.i])",
        "next(&a,1)",
        "next(&a)",
    ] {
        let edit = around.replace("next(&b,&a)", bad);
        assert!(
            Release::compile(&files(&[BORROWED, &edit])).is_err(),
            "{edit}"
        );
    }
    let replace = "module sale : sim
patch change on callbacks.run at #spot { replace(a,b) { 17 } }";
    check(&[BORROWED, replace], 1, 1737);
    assert!(Release::compile(&files(&[&BORROWED.replace("=run(1)", "=run(0)"), replace])).is_err());
}

#[test]
fn readonly_next_can_borrow_a_mutable_host_slot() {
    let host = "module callbacks : sim
fn run(f:fn(ref i32)->i32,n:i32)->i32 {
    var alternate=n+1
    #spot f(&n)
}
fn read(n:i32)->i32 { run(fn(x:ref i32){x*2}, n) }";
    let patch = "module sale : sim
patch adjust on callbacks.run at #spot { around(x){ next(&host.alternate)+next(&x) } }";
    check(&[host, patch], 3, 14);
}
#[test]
fn wrapped_indirect_sites_preserve_synchronous_claims() {
    let host = HOST.replace("n:i32)->i32 { #spot", "n:i32)->i32 nosuspend { #spot");
    let patch = "module sale : sim
patch delayed on callbacks.run at #spot { around(x){ yield; next(x) } }";
    assert!(Release::compile(&files(&[&host, patch])).is_err());
}
#[test]
fn forwarding_world_positions_through_next_invalidates_purity() {
    let host = "module callbacks : sim
var world:i32=1
fn run(f:fn(inout i32)->i32,n:i32)->i32 pure { var local=n+1; #spot f(&local) }
fn use_local(n:i32)->i32 { run(fn(x:inout i32){x+=1;x},n) }
fn read(n:i32)->i32 { let call:fn(i32)->i32=use_local; call(n) }";
    let patch = "module sale : sim
patch adjust on callbacks.run at #spot { around(x){ next(&x) } }";
    check(&[host, patch], 3, 5);
    let bad = patch.replace("next(&x)", "next(&callbacks.world)");
    assert!(
        Release::compile(&files(&[host, &bad]))
            .err()
            .unwrap()
            .contains("效果上限")
    );
    let mut modules = faux::emit_artifacts(&files(&[host])).unwrap();
    let neutral = host.replace("let call:fn(i32)->i32=use_local; call(n)", "use_local(n)");
    let separate = faux::emit_artifacts(&files(&[&neutral, &bad]))
        .unwrap()
        .remove(1);
    modules.push(separate);
    assert!(
        faux_pipeline::link::link(modules, None)
            .err()
            .unwrap()
            .contains("效果上限")
    );
}
#[test]
fn renumbered_call_sites_are_compatible_when_the_function_type_matches() {
    use faux::lineage::publish;
    use faux_pipeline::compat::report_modules;
    let layer = "module sale : sim
patch adjust on callbacks.run at #spot { around(x){ next(x)+host.n } }";
    let mut graph = faux::emit_artifacts(&files(&[HOST, layer])).unwrap();
    let layer = graph.pop().unwrap();
    let old = publish(graph.remove(0), "1".into(), None, vec![]).unwrap();
    let now = HOST.replace("fn run", "fn more()->i32 { 10 }\nfn run");
    let host = faux::emit_artifacts(&files(&[&now])).unwrap().remove(0);
    let new = publish(host, "2".into(), Some(old.clone()), vec![]).unwrap();
    let report = report_modules(&[old], &[new], layer);
    assert!(
        report.shape.is_empty(),
        "{}",
        serde_json::to_string(&report).unwrap()
    );
    report.composition.unwrap().unwrap();
}
#[test]
fn take_over_a_moved_value_only_once() {
    let host = "module callbacks : sim
fn run(f:fn(own i32)->i32,n:i32)->i32 { let v=n; #spot f(move v) }
fn read(n:i32)->i32 { run(fn(x:own i32){x+1},n) }";
    let patch = "module sale : sim
patch adjust on callbacks.run at #spot { around(x){ next(move x)+1 } }";
    check(&[host, patch], 3, 5);
    for bad in ["next(move x)+next(move x)", "next(move host.v)"] {
        let source = patch.replace("next(move x)+1", bad);
        assert!(Release::compile(&files(&[host, &source])).is_err(), "{bad}");
    }
}

#[test]
fn local_value_parameters_can_be_borrowed_by_the_wrapper() {
    let patch = "module sale : sim
fn read(v:ref i32)->i32 { v+1 }
patch adjust on callbacks.run at #spot { around(x){ next(read(&x)) } }";
    check(&[HOST, patch], 3, 1101);
}

#[test]
fn raw_unlabelled_calls_have_distinct_structured_edit_positions() {
    let host = HOST.replace("#spot ", "");
    let release = Release::compile(&files(&[&host])).unwrap();
    let inspect = release.inspect("callbacks::run").unwrap();
    let key = inspect["sites"]
        .as_array()
        .unwrap()
        .iter()
        .find(|site| site["op"] == "callFn")
        .unwrap()["key"]
        .as_str()
        .unwrap();
    for (site, expected) in [(key.to_owned(), 701), (format!("{key}$expr"), 700)] {
        let patch = json!({"patch":"more::apply","target":"callbacks::run","key":site,"op":"replace","value":7});
        let edited = release.edit(&json!([patch])).unwrap();
        let current = Release::decode(&edited.encode().unwrap()).unwrap();
        assert_eq!(
            current
                .instantiate()
                .unwrap()
                .invoke("callbacks::read", &[json!(3)])
                .unwrap(),
            expected
        );
        assert_eq!(
            current.remove(&["more"]).unwrap().version(),
            release.version()
        );
    }
}

// 按旧格式手工写回调用处的边和通知签名。不能依赖新版编译器的兼容代码生成预期值。
#[test]
fn prior_single_site_call_graphs_require_an_exact_match_before_conversion() {
    for (change, expected) in [
        ("", 901),
        (
            "module more : sim\npatch adjust on callbacks.run at expr #spot { replace { 7 } }",
            700,
        ),
        (
            "module more : sim\npatch adjust on callbacks.run at #spot { map(x){x+1} }",
            1001,
        ),
    ] {
        let sources = if change.is_empty() {
            files(&[HOST])
        } else {
            files(&[HOST, change])
        };
        let current = Release::compile(&sources).unwrap();
        let mut old: serde_json::Value = serde_json::from_str(&current.encode().unwrap()).unwrap();
        let root = old["modules"][0]["decls"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|d| d["id"]["name"] == "run")
            .unwrap();
        let nodes = root["body"]["nodes"].as_array_mut().unwrap();
        nodes.retain(|n| n["key"] != "spot$expr");
        let block = nodes.last_mut().unwrap();
        assert_eq!(block["edges"][0]["child"], "spot$expr");
        block["edges"][0]["child"] = json!("spot");
        if !change.is_empty() {
            let package = &mut old["modules"][1];
            let patch = &mut package["patches"][0];
            patch["target"]["key"] = json!("spot");
            patch["api"]["params"] = json!([]);
            for import in package["imports"].as_array_mut().unwrap() {
                if import["target"]["name"] == "run" {
                    import["anchor"] = json!("spot");
                    import["api"]["params"] = json!([]);
                }
            }
        }
        let reopened = Release::decode(&old.to_string()).unwrap();
        assert_eq!(reopened.version(), current.version());
        assert_eq!(
            reopened
                .instantiate()
                .unwrap()
                .invoke("callbacks::read", &[json!(3)])
                .unwrap(),
            expected
        );
        let changed = reopened
            .edit(&json!([{"patch":"newer::map","target":"callbacks::run","op":"add","value":1}]))
            .unwrap();
        let fresh = Release::decode(&changed.encode().unwrap()).unwrap();
        assert_eq!(
            fresh
                .instantiate()
                .unwrap()
                .invoke("callbacks::read", &[json!(3)])
                .unwrap(),
            expected + 100
        );
        let root = old["modules"][0]["decls"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|d| d["id"]["name"] == "run")
            .unwrap();
        let nodes = root["body"]["nodes"].as_array_mut().unwrap();
        let call = nodes.iter_mut().find(|n| n["key"] == "spot").unwrap();
        call["edges"][1]["child"] = json!("e0");
        assert!(Release::decode(&old.to_string()).is_err());
    }
}

#[test]
fn changing_the_function_value_requires_explicit_rebinding_but_arguments_may_change() {
    let host = "module callbacks : sim
fn run(f:fn(i32)->i32,g:fn(i32)->i32,n:i32)->i32 { #spot f(n) }
fn read(n:i32)->i32 { run(fn(x:i32){x*2},fn(y:i32){y+10},n) }";
    let release = Release::compile(&files(&[host])).unwrap();
    for (site, expected) in [("spot", 14), ("spot$expr", 14)] {
        let patch = json!({"patch":"more::adjust","target":"callbacks::run","key":site,"op":"add","value":1});
        let layer = release.edit(&json!([patch])).unwrap();
        let changed = layer
            .edit(&json!([{"revise":"callbacks::run","body":"{ #spot f(n+1) }"}]))
            .unwrap();
        assert_eq!(
            changed
                .instantiate()
                .unwrap()
                .invoke("callbacks::read", &[json!(3)])
                .unwrap(),
            9
        );
        let mut edit = json!([{"revise":"callbacks::run","body":"{ #spot g(n) }"}]);
        let failure = layer.preview_with_conflicts(&edit).err().unwrap();
        assert!(
            failure["error"].as_str().unwrap().contains("对应未确认"),
            "{failure}"
        );
        let proposals = failure["selectors"][0]["candidates"].as_array().unwrap();
        let matched = proposals
            .iter()
            .find(|item| item["key"] == site && item["valid"] == true)
            .unwrap();
        edit[0]["targets"] = matched["targets"].clone();
        let confirmed = layer.edit(&edit).unwrap();
        let current = Release::decode(&confirmed.encode().unwrap()).unwrap();
        assert_eq!(
            current
                .instantiate()
                .unwrap()
                .invoke("callbacks::read", &[json!(3)])
                .unwrap(),
            expected
        );
    }
}
