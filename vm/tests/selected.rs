use faux_vm::compile_text;
use serde_json::{Value, json};

#[cfg(feature = "portable")]
#[test]
fn whole_fixed_trig_matches_exec_and_meter_exits() {
    use faux_exec::reference::FrameMeter;
    let template = r#"
{"session":"trig","entry":"main","layouts":{"i32":"I32","bool":"Bool","fix":{"Number":"Fix"}},"resources":{"turns":["fix",TURNS]},"components":{},"installed":[],"before_resume":null,"budget":20,"fuel":20}
region main {"signature":{"params":[],"result":"fix"},"slots":{"pos":{"Inout":"fix"},"angle":{"Value":"fix"},"out":{"Value":"fix"}},"owner":null,"lower":null}
main:0 - Resource ["pos","turns"]
load:0 ! Read ["angle","pos"]
call:0 ! Call ["out","leaf",{"angle":"angle"}]
store:0 ! Write ["pos","out"]
main:1 - Return "out"
region leaf {"signature":{"params":[["angle",{"Value":"fix"}]],"result":"fix"},"slots":{"out":{"Value":"fix"}},"owner":"test","lower":null}
trig:0 ! Builtin ["out","TRIG",["angle"],true]
done:0 - Return "out"
"#;
    for turns in [0, 1 << 30, -(1 << 31), i64::MAX, i64::MIN] {
        for builtin in ["SinTurns", "CosTurns"] {
            let source = template.replace("TURNS", &turns.to_string()).replace("TRIG", builtin)
                .parse::<faux_exec::ir::Program>().unwrap();
            let code = faux_vm::compile(&source).unwrap();
            let mut entered = false;
            for budget in 0..=8 {
                for fuel in 0..=3 {
                    let mut fast = code.simulation();
                    let mut safe = faux_exec::reference::Session::new(&source).unwrap();
                    let meter = || FrameMeter { budget, fuel };
                    let actual = fast.root::<true>("main", meter()).unwrap()
                        .map_err(|fault| (fault.kind, fault.frame, fault.segment, fault.site));
                    let expected = safe.root("main", 0, false, meter()).unwrap()
                        .map_err(|fault| (fault.kind, fault.frame, fault.segment, fault.site));
                    assert_eq!(actual, expected,
                        "{builtin}({turns})，预算 {budget}，燃料 {fuel}");
                    let place = faux_exec::model::Place {
                        root: faux_exec::model::Root::Resource("turns".into()), path: vec![],
                    };
                    assert_eq!(fast.resources()["turns"], safe.world.read(&place).unwrap());
                    entered |= actual.is_ok() && fast.whole_entries() > 0;
                }
            }
            assert!(entered);
        }
    }
}

#[cfg(feature = "portable")]
#[test]
fn whole_numeric_builtin_matches_exec_and_rolls_back() {
    use faux_exec::{model::{Place, Root}, reference::{FrameMeter, Session}};
    let template = r#"
{"session":"numeric","entry":"main","layouts":{"i32":"I32","bool":"Bool","n":{"Number":{"Integer":{"bits":16,"signed":true,"overflow":"POLICY"}}}},"resources":{"value":["n",INPUT],"zero":["n",0]},"components":{},"installed":[],"before_resume":null,"budget":20,"fuel":20}
region main {"signature":{"params":[],"result":"n"},"slots":{"pos":{"Inout":"n"},"input":{"Value":"n"},"out":{"Value":"n"}} ,"owner":"test","lower":null}
value:0 - Resource ["pos","value"]
load:0 ! Read ["input","pos"]
zero:0 - Resource ["pos","zero"]
clear:0 ! Read ["out","pos"]
again:0 - Resource ["pos","value"]
save:0 ! Write ["pos","out"]
absolute:0 ! Builtin ["out","Abs",["input"],true]
clamp:0 ! Builtin ["out","Clamp",["out","input","input"],true]
done:0 - Return "out"
"#;
    for (policy, input) in [("Check", -32768), ("Wrap", -32768), ("Saturate", -32768), ("Check", -27)] {
        let source = template.replace("POLICY", policy).replace("INPUT", &input.to_string())
            .parse::<faux_exec::ir::Program>().unwrap();
        let code = faux_vm::compile(&source).unwrap();
        let place = Place { root: Root::Resource("value".into()), path: vec![] };
        for (budget, fuel) in [(20, 20), (20, 1), (5, 20)] {
            let mut fast = code.simulation();
            let mut safe = Session::new(&source).unwrap();
            let meter = || FrameMeter { budget, fuel };
            let actual = fast.root::<true>("main", meter()).unwrap()
                .map_err(|fault| (fault.kind, fault.frame, fault.segment, fault.site));
            let expected = safe.root("main", 0, false, meter()).unwrap()
                .map_err(|fault| (fault.kind, fault.frame, fault.segment, fault.site));
            assert_eq!(fast.whole_entries(), 1);
            assert_eq!(actual, expected, "{policy}({input})，预算 {budget}，燃料 {fuel}");
            assert_eq!(fast.resources()["value"], safe.world.read(&place).unwrap());
        }
    }
}

#[cfg(feature = "portable")]
#[test]
fn whole_word_record_argument_returns_to_rust_frame() {
    let text = r#"
{"session":"words","entry":"main","layouts":{"i32":"I32","bool":"Bool","pair":{"Record":{"a":"i32","b":"i32"}}},"resources":{},"components":{},"installed":[],"before_resume":null,"budget":20,"fuel":20}
region main {"signature":{"params":[],"result":"i32"},"slots":{"left":{"Value":"i32"},"right":{"Value":"i32"},"arg":{"Value":"pair"},"out":{"Value":"i32"}},"owner":null,"lower":null}
main.0:0 - Int ["left",-21]
main.1:0 - Const ["right",4]
main.2:0 - PackRecord ["arg",{"a":"left","b":"right"}]
main.3:0 ! Call ["out","leaf",{"value":"arg"}]
main.4:0 ! Builtin ["out","Min",["out","right"],true]
main.5:0 - Return "out"
region leaf {"signature":{"params":[["value",{"Value":"pair"}]],"result":"i32"},"slots":{"record":{"Inout":"pair"},"field":{"Inout":"i32"},"out":{"Value":"i32"},"rhs":{"Value":"i32"}},"owner":null,"lower":null}
leaf.0:0 - Local ["record","value"]
leaf.1:0 ! Field ["field","record","a"]
leaf.2:0 ! Read ["out","field"]
leaf.3:0 ! Field ["field","record","b"]
leaf.4:0 ! Read ["rhs","field"]
leaf.5:0 ! Add ["out","out","rhs"]
leaf.6:0 - Jump "leaf.7:0"
leaf.7:0 - Return "out"
"#;
    let code = compile_text(text).unwrap();
    let mut fast = code.simulation();
    let mut safe = code.simulation();
    for budget in 0..=20 {
        let meter = || faux_exec::reference::FrameMeter { budget, fuel: 20 };
        assert_eq!(fast.root::<true>("main", meter()), safe.root::<false>("main", meter()));
    }
    assert!(fast.whole_entries() > 0);
    assert_eq!(code.batch::<true>(1).unwrap().1, -17);
}

#[test]
fn rejects_before_session_binding() {
    let code = compile_text(include_str!("../loads/fields.exec")).unwrap();
    for (pc, op) in [
        (7, json!({"Less":[0,99999,0]})),
        (9, json!({"Jump":9})),
        (8, json!({"Jump":99999})),
        (1, json!({"Return":0})),
    ] {
        let mut image: Value = serde_json::from_slice(&code.bytes()).unwrap();
        let function = image["funcs"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|func| func["name"] == "tick")
            .unwrap();
        function["ops"][pc] = op;
        assert!(
            code.check_cache(&serde_json::to_vec(&image).unwrap())
                .is_err()
        )
    }
    let mut image: Value = serde_json::from_slice(&code.bytes()).unwrap();
    let func = image["funcs"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|func| func["name"] == "tick")
        .unwrap();
    func["direct"][9] = json!(999);
    assert!(
        code.check_cache(&serde_json::to_vec(&image).unwrap())
            .is_err()
    );
}

#[test]
fn load_all() {
    for entry in std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/loads")).unwrap() {
        let text = std::fs::read_to_string(entry.unwrap().path()).unwrap();
        let code = compile_text(&text).unwrap();
        code.check_cache(&code.bytes()).unwrap()
    }
}

#[test]
fn rejects_changed_register_layout() {
    let code = compile_text(include_str!("../loads/fields.exec")).unwrap();
    let mut image: Value = serde_json::from_slice(&code.bytes()).unwrap();
    let function = image["funcs"].as_array_mut().unwrap().iter_mut()
        .find(|func| func["name"] == "tick").unwrap();
    function["registers"]["words"] = json!(0);
    assert!(code.check_cache(&serde_json::to_vec(&image).unwrap()).is_err());
}

#[test]
fn fused_exits() {
    for (name, source, before, after, expected) in [
        (
            "字段",
            include_str!("../loads/fields.exec"),
            "Int [\"one\", 1]\ntick.1",
            "Int [\"one\", 2147483647]\ntick.1",
            "tick.14:0",
        ),
        (
            "数组",
            include_str!("../loads/array.exec"),
            "MulImm [\"a\", \"a\", 3]",
            "MulImm [\"a\", \"a\", 2147483647]",
            "tick.25:0",
        ),
        (
            "调用",
            include_str!("../loads/calls.exec"),
            "Int [\"three\", 3]",
            "Int [\"three\", 2147483647]",
            "mix.2:0",
        ),
        (
            "定点混合",
            include_str!("../loads/math.exec"),
            "MulImm [\"start\", \"start\", 17]",
            "MulImm [\"start\", \"start\", 2147483647]",
            "tick.10:0",
        ),
    ] {
        assert!(source.contains(before));
        let code = compile_text(&source.replace(before, after)).unwrap();
        let fast = code.batch::<true>(1).unwrap_err();
        assert_eq!(fast, code.batch::<false>(1).unwrap_err());
        assert_eq!(fast.site.to_string(), expected, "{name}")
    }
}

#[test]
fn fused_fields_keep_signed_remainder_for_large_divisor() {
    let text = include_str!("../loads/fields.exec")
        .replace("! Call [\"start\", \"seed\", {}]", "- Int [\"start\", -2147483648]")
        .replace(", 1009]", ", 2147483647]")
        .replace("\"limiti\", 512]", "\"limiti\", 1]");
    let code = compile_text(&text).unwrap();
    assert_eq!(code.batch::<true>(1).unwrap().1, code.batch::<false>(1).unwrap().1);
}

#[test]
fn fused_loops_keep_their_dispatch_counts() {
    for (source, limit) in [
        (include_str!("../loads/math.exec"), 1100),
        (include_str!("../loads/calls.exec"), 550),
    ] {
        let code = compile_text(source).unwrap();
        let (_, fast, counts) = code.batch::<true>(1).unwrap();
        let (_, safe, _) = code.batch::<false>(1).unwrap();
        assert_eq!(fast, safe);
        assert!(counts[0] < limit, "分派次数：{}", counts[0]);
    }
}

#[test]
fn fused_loop_and_pair_charge_sites() {
    for source in [
        include_str!("../loads/math.exec"),
        include_str!("../loads/calls.exec"),
        include_str!("../loads/patch0.exec"),
    ] {
        let (header, body) = source.split_once('\n').unwrap();
        let mut config: Value = serde_json::from_str(header).unwrap();
        for budget in 0..9 {
            config["budget"] = json!(budget);
            let code = compile_text(&format!("{config}\n{body}")).unwrap();
            assert_eq!(
                code.batch::<true>(1).unwrap_err(),
                code.batch::<false>(1).unwrap_err()
            );
        }
    }
}

#[test]
fn fused_field_and_array_fault_sites() {
    let fields = include_str!("../loads/fields.exec");
    let array = include_str!("../loads/array.exec");
    for source in [fields, array] {
        let (header, body) = source.split_once('\n').unwrap();
        let mut config: Value = serde_json::from_str(header).unwrap();
        let metered = body.replacen("\"owner\": null, \"lower\": null}\ntick.0", "\"owner\": \"test\", \"lower\": null}\ntick.0", 1);
        assert_ne!(metered, body);
        for (budget, fuel) in [(4, 100_000), (100_000, 4), (70, 100_000), (100_000, 70)] {
            config["budget"] = json!(budget);
            config["fuel"] = json!(fuel);
            let code = compile_text(&format!("{config}\n{metered}")).unwrap();
            assert_eq!(code.batch::<true>(1).unwrap_err(), code.batch::<false>(1).unwrap_err());
        }
    }
    let large_stride = fields.replace("\"one\", 1]\ntick.1", "\"one\", 2147483647]\ntick.1");
    for (text, site) in [
        (large_stride.clone(), "tick.14"),
        (fields.replace("\"limiti\", 512]", "\"limiti\", 2147483647]")
            .replace("\"i\", 0]", "\"i\", 2147483646]"), "tick.20"),
        (large_stride.replace("\"right\": \"one\"", "\"right\": \"start\"")
            .replace("\"i\", 0]", "\"i\", 1]"), "tick.23"),
        (array.replace("\"limiti\", 64]\ntick.20", "\"limiti\", 65]\ntick.20"), "tick.22"),
        (array.replace("\"a\", 3]", "\"a\", 2147483647]"), "tick.25"),
    ] {
        let code = compile_text(&text).unwrap();
        let failure = code.batch::<true>(1).unwrap_err();
        assert_eq!(failure.site.node, site);
        assert_eq!(failure, code.batch::<false>(1).unwrap_err());
    }
}

#[test]
fn fused_query_charge_sites() {
    let (header, body) = include_str!("../loads/query.exec").split_once('\n').unwrap();
    let mut config: Value = serde_json::from_str(header).unwrap();
    let code = compile_text(&format!("{config}\n{body}")).unwrap();
    let (_, total, metrics, _, payload) = code.batch_meter_detail::<true>(1, || 0).unwrap();
    assert_eq!(total, code.batch::<false>(1).unwrap().1);
    assert_eq!(metrics[3], payload.slots + payload.install + payload.world);
    assert_eq!(payload.install, 1024);
    assert_eq!(payload.flat_undo, 0);
    assert!(payload.query_bound_roots >= 64);
    for budget in [0, 1, 2, 63, 127, 128, 129, 193, 647, 648] {
        config["budget"] = json!(budget);
        let code = compile_text(&format!("{config}\n{body}")).unwrap();
        assert_eq!(
            code.batch::<true>(1).unwrap_err(),
            code.batch::<false>(1).unwrap_err(),
            "预算 {budget}"
        );
    }
}

#[test]
fn cached_leaf_charge_exits() {
    let text = r#"
{"session":"memo","entry":"main","layouts":{"i32":"I32","bool":"Bool"},"resources":{},"components":{},"installed":[],"before_resume":null,"budget":20,"fuel":20}
region main {"signature":{"params":[],"result":"i32"},"slots":{"arg":{"Value":"i32"},"result":{"Value":"i32"}},"owner":null,"lower":null}
main:0 - Int ["arg",-8]
first:0 ! Call ["result","leaf",{"value":"arg"}]
second:0 ! Call ["result","leaf",{"value":"arg"}]
main:3 - Return "result"
region leaf {"signature":{"params":[["value",{"Value":"i32"}]],"result":"i32"},"slots":{"copy":{"Value":"i32"}},"owner":"test","lower":null}
leaf:0 - Copy ["copy","value"]
absolute:0 ! Builtin ["copy","Abs",["copy"],true]
leaf:2 ! Add ["copy","copy","value"]
again:0 ! Builtin ["copy","Abs",["copy"],true]
leaf:4 ! Add ["copy","copy","value"]
leaf:6 ! Add ["copy","copy","value"]
leaf:7 ! Add ["copy","copy","value"]
leaf:5 - Return "copy"
"#;
    let mut warm = compile_text(text).unwrap();
    warm.set_leaf_cache(true);
    let mut sim = warm.simulation();
    sim.root::<true>("main", faux_exec::reference::FrameMeter {budget:20,fuel:20}).unwrap().unwrap();
    let (probes,hits,_) = sim.leaf_cache_stats();
    assert_eq!((probes,hits),(2,1));
    let changed = text.replace("\"resources\":{}", "\"resources\":{\"visits\":[\"i32\",0]}")
        .replace("\"slots\":{\"copy\"", "\"slots\":{\"visits\":{\"Inout\":\"i32\"},\"count\":{\"Value\":\"i32\"},\"one\":{\"Value\":\"i32\"},\"copy\"")
        .replace("leaf:5 - Return", "visit:0 - Resource [\"visits\",\"visits\"]\nload:0 ! Read [\"count\",\"visits\"]\none:0 - Int [\"one\",1]\ninc:0 ! Add [\"count\",\"count\",\"one\"]\nsave:0 ! Write [\"visits\",\"count\"]\nleaf:5 - Return");
    let mut relinked = compile_text(&changed).unwrap();
    relinked.set_leaf_cache(true);
    let mut sim = relinked.simulation();
    sim.root::<true>("main", faux_exec::reference::FrameMeter { budget: 20, fuel: 20 }).unwrap().unwrap();
    assert_eq!(sim.leaf_cache_stats(), (0, 0, 0));
    assert_eq!(sim.resources()["visits"],json!(2));
    for budget in 0..=6 {
        for fuel in 0..=4 {
            let mut code = compile_text(&text.replace("\"budget\":20", &format!("\"budget\":{budget}"))
                .replace("\"fuel\":20", &format!("\"fuel\":{fuel}"))).unwrap();
            code.set_leaf_cache(true);
            assert_eq!(code.batch::<true>(1).map(|run|run.1), code.batch::<false>(1).map(|run|run.1));
        }
    }
}

#[test]
fn layer_metering() {
    let text = include_str!("../loads/patch3.exec");
    let (header, body) = text.split_once('\n').unwrap();
    let mut config: Value = serde_json::from_str(header).unwrap();
    for budget in 0..16 {
        for fuel in 0..5 {
            config["budget"] = json!(budget);
            config["fuel"] = json!(fuel);
            let code = compile_text(&format!("{config}\n{body}")).unwrap();
            assert_eq!(
                code.batch::<true>(1).unwrap_err(),
                code.batch::<false>(1).unwrap_err()
            )
        }
    }
}

/// 成员声明顺序与字段名顺序相反的双字段记录：构造、传参、返回和字段读取在快慢两条路径与 exec 上一致。
#[test]
fn two_field_records_follow_declaration_order() {
    for word in ["i32", "i64"] {
        let add = if word == "i32" { "Add" } else { "Add64" };
        let text = format!(
            r#"
{{"session":"order","entry":"main","layouts":{{"i32":"I32","i64":"I64","bool":"Bool","pair":{{"Record":{{"y":"{word}","x":"{word}"}}}}}},"resources":{{}},"components":{{}},"installed":[],"before_resume":null,"budget":40,"fuel":40}}
region main {{"signature":{{"params":[],"result":"{word}"}},"slots":{{"left":{{"Value":"{word}"}},"right":{{"Value":"{word}"}},"arg":{{"Value":"pair"}},"back":{{"Value":"pair"}},"place":{{"Inout":"pair"}},"field":{{"Inout":"{word}"}},"out":{{"Value":"{word}"}},"scaled":{{"Value":"{word}"}},"ten":{{"Value":"{word}"}}}},"owner":null,"lower":null}}
main.0:0 - Const ["left",3]
main.1:0 - Const ["right",4]
main.2:0 - PackRecord ["arg",{{"x":"right","y":"left"}}]
main.3:0 ! Call ["back","swap",{{"value":"arg"}}]
main.4:0 ! Call ["out","weigh",{{"value":"back"}}]
main.5:0 - Return "out"
region swap {{"signature":{{"params":[["value",{{"Value":"pair"}}]],"result":"pair"}},"slots":{{"record":{{"Inout":"pair"}},"field":{{"Inout":"{word}"}},"first":{{"Value":"{word}"}},"second":{{"Value":"{word}"}},"out":{{"Value":"pair"}}}},"owner":null,"lower":null}}
swap.0:0 - Local ["record","value"]
swap.1:0 ! Field ["field","record","y"]
swap.2:0 ! Read ["first","field"]
swap.3:0 ! Field ["field","record","x"]
swap.4:0 ! Read ["second","field"]
swap.5:0 - PackRecord ["out",{{"x":"first","y":"second"}}]
swap.6:0 - Return "out"
region weigh {{"signature":{{"params":[["value",{{"Value":"pair"}}]],"result":"{word}"}},"slots":{{"record":{{"Inout":"pair"}},"field":{{"Inout":"{word}"}},"out":{{"Value":"{word}"}},"rhs":{{"Value":"{word}"}},"ten":{{"Value":"{word}"}}}},"owner":null,"lower":null}}
weigh.0:0 - Local ["record","value"]
weigh.1:0 ! Field ["field","record","y"]
weigh.2:0 ! Read ["out","field"]
weigh.3:0 ! {add} ["out","out","out"]
weigh.4:0 ! {add} ["out","out","out"]
weigh.5:0 ! Field ["field","record","x"]
weigh.6:0 ! Read ["rhs","field"]
weigh.7:0 ! {add} ["out","out","rhs"]
weigh.8:0 - Return "out"
"#
        );
        let source: faux_exec::ir::Program = text.parse().unwrap();
        let code = compile_text(&text).unwrap();
        let fast = code.run_fast();
        let safe = code.run_safe();
        assert_eq!((&fast.trace, &fast.status), (&safe.trace, &safe.status), "{word}");
        assert_eq!((safe.trace, safe.status), source.run().unwrap(), "{word}");
    }
}
