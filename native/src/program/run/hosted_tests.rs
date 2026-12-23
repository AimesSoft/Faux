use super::*;
use crate::aot::compile_image;

#[test]
fn array_access_is_linked_from_emitted_operations() {
    let program: Program = r#"{"session":"array.access","entry":"get","layouts":{"bool":"Bool","i32":"I32","items":{"Array":"i32"},"unit":{"Record":{}}},"resources":{"data":["items",[1]]},"components":{},"installed":[],"before_resume":null,"budget":16,"fuel":16}
region get {"signature":{"params":[],"result":"i32"},"slots":{"a":{"Inout":"items"},"i":{"Value":"i32"},"p":{"Inout":"i32"},"n":{"Value":"i32"}},"owner":null,"lower":null}
get:0 - Resource ["a","data"]
get:1 - Int ["i",0]
get:2 ! Index ["p","a","i"]
get:3 ! Read ["n","p"]
get:4 - Return "n"
region set {"signature":{"params":[],"result":"i32"},"slots":{"a":{"Inout":"items"},"i":{"Value":"i32"},"p":{"Inout":"i32"}},"owner":null,"lower":null}
set:0 - Resource ["a","data"]
set:1 - Int ["i",0]
set:2 ! Index ["p","a","i"]
set:3 ! Write ["p","i"]
set:4 - Return "i"
region append {"signature":{"params":[],"result":"unit"},"slots":{"a":{"Inout":"items"},"n":{"Value":"i32"},"u":{"Value":"unit"}},"owner":null,"lower":null}
append:0 - Resource ["a","data"]
append:1 - Int ["n",3]
append:2 ! Builtin ["u","ArrayPush",["a","n"],true]
append:5 - Return "u"
"#.parse().unwrap();
    let roots = ["get".into(), "set".into(), "append".into()];
    let image = lower_shared_hosted(&program, &roots, true).unwrap();
    let ids = runtime_ids(&program);
    for name in &roots {
        let legacy = hosted::Lowering::compile(&program, &ids, name, 0, false, false, &mut Default::default()).unwrap();
        let generated = image.hosted.iter().filter(|entry| entry.target == *name);
        assert!(generated.clone().next().is_some());
        for entry in generated.chain([&legacy]) {
            assert_eq!(entry.reads_arrays_only, name == "get", "{name}");
        }
    }
}

#[test]
fn hosted_entries_share_text_sites_and_array_handles() {
    let base: Program = r#"{"session":"shared","entry":"left","layouts":{"array":{"Array":"i32"},"bool":"Bool","i32":"I32","text":"Text"},"resources":{"first":["array",[1]],"second":["array",[2]],"left_text":["text",""],"right_text":["text",""]},"components":{},"installed":[],"before_resume":null,"budget":8,"fuel":4}
region left {"signature":{"params":[],"result":"text"},"slots":{"a":{"Inout":"array"},"e":{"Inout":"i32"},"p":{"Inout":"text"},"arr":{"Value":"array"},"n":{"Value":"i32"},"i":{"Value":"i32"},"text":{"Value":"text"}},"owner":null,"lower":null}
left:0 ! Charge {"node":"left","ordinal":0}
left:1 - Resource ["p","left_text"]
left:2 - Const ["text","shared"]
left:3 ! Write ["p","text"]
left:4 - Const ["arr",[3,4]]
left:5 - Resource ["a","first"]
left:6 - Int ["i",0]
left:7 ! Index ["e","a","i"]
left:8 ! Read ["n","e"]
left:9 - Return "text"
region right {"signature":{"params":[],"result":"text"},"slots":{"a":{"Inout":"array"},"e":{"Inout":"i32"},"p":{"Inout":"text"},"n":{"Value":"i32"},"i":{"Value":"i32"},"text":{"Value":"text"}},"owner":null,"lower":null}
right:0 ! Charge {"node":"right","ordinal":0}
right:1 - Resource ["p","right_text"]
right:2 - Const ["text","base"]
right:3 ! Write ["p","text"]
right:4 - Resource ["a","second"]
right:5 - Int ["i",0]
right:6 ! Index ["e","a","i"]
right:7 ! Read ["n","e"]
right:8 - Resource ["a","first"]
right:9 ! Index ["e","a","i"]
right:10 ! Read ["n","e"]
right:11 - Const ["text","shared"]
right:12 - Return "text"
"#.parse().unwrap();
    let roots = ["left".into(), "right".into()];
    let image = lower_shared_hosted(&base, &roots, true).unwrap();
    let mut program = base.clone();
    program.regions.get_mut("right").unwrap().steps[2].op = Op::Const("text".into(), json!("added"));
    let ids = runtime_ids(&program);
    let codec = Codec { layouts: &program.config.layouts, ids: &ids };
    let mut world = rt::Fast::default();
    for (name, (layout, value)) in &program.config.resources {
        let id = ids.resources.resolve(name).unwrap();
        world.declare(rt::Kind::Resource(id), &rt::Declaration { base: codec.shape(layout), extensions: vec![] });
        world.resource(id, &codec.to_value(layout, value));
    }

    let out = std::env::temp_dir().join(format!("faux-hosted-shared-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&out);
    let exports: Vec<_> = image.symbols.values().copied().collect();
    let artifact = compile_image(&image, &out, &exports, false).unwrap();
    let indices = [("left", false), ("right", true)].map(|(name, tabled)|
        image.hosted.iter().position(|entry| entry.target == name && entry.tabled == tabled).unwrap());
    let hosted = HostedSession::link(&world, &image, indices, &artifact.library, &program, &ids).unwrap();
    assert_eq!(&hosted.data.strings[..image.hosted_data.strings.len()], &image.hosted_data.strings);
    assert_eq!(hosted.data.strings.last().unwrap(), "added");
    let left = hosted.entries[0].arrays[0].index;
    assert_eq!(left, hosted.entries[1].arrays[1].index);
    assert_ne!(left, hosted.entries[1].arrays[0].index);

    let mut structure = SealedStructure {
        codec: &Codec { layouts: codec.layouts, ids: ids.clone() },
        births: &Births(vec![]), entities: &mut BTreeMap::new(), extern_handler: None, host_requests: &mut vec![],
    };
    let handles = [(0, "left"), (1, "right")].map(|(index, name)| {
        // 两个入口的首条操作和节点内序号相同，故障仍须保留各自的节点。
        let mut frame = hosted.frame(index);
        assert_eq!(frame.invoke(&mut world, &mut structure, &mut [8, 0], false),
            Err((Fault::FuelExhausted, Site { node: name.into(), ordinal: 0 })));
        drop(frame);
        let mut frame = hosted.frame(index);
        frame.invoke(&mut world, &mut structure, &mut [8, 4], false).unwrap();
        frame.scratch.as_deref().unwrap().result[0]
    });
    assert_eq!(handles[0], handles[1]);
    assert_eq!(hosted.data.strings[handles[0] as usize], "shared");
    for (name, expected) in [("left_text", "shared"), ("right_text", "added")] {
        let id = ids.resources.resolve(name).unwrap();
        let place = rt::Place { root: rt::Root::Resource(id), path: vec![] };
        assert_eq!(world.read(&place).unwrap(), rt::Value::Text(expected.into()));
    }

    // 同一入口同时借出两组缓冲，内层归还后外层的数据和长度仍有效。
    let mut outer = hosted.frame(0);
    assert_eq!(outer.scratch.as_deref().unwrap().buffers[0].len, 0);
    outer.invoke(&mut world, &mut structure, &mut [8, 4], false).unwrap();
    let addr = outer.scratch.as_deref().unwrap().buffers[0].words;
    {
        let mut inner = hosted.frame(0);
        inner.invoke(&mut world, &mut structure, &mut [8, 4], false).unwrap();
        assert_ne!(inner.scratch.as_deref().unwrap().buffers[0].words, addr);
    }
    let scratch = outer.scratch.as_deref().unwrap();
    assert_eq!(scratch.buffers[0].len, 2);
    assert_eq!(&scratch.storage[0][0][..2], &[3, 4]);
    drop(outer);
    let reused = hosted.frame(0);
    let scratch = reused.scratch.as_deref().unwrap();
    assert_eq!(scratch.buffers[0].words, addr);
    assert_eq!(scratch.buffers[0].len, 0);

    drop(artifact);
    std::fs::remove_dir_all(out).unwrap();
}

#[test]
fn hosted_host_ops_and_fault_pool_reuse_use_initiator_descriptors() {
    let program: Program = r#"{"session":"hosted.dispatch","entry":"main","layouts":{"bool":"Bool","i32":"I32","fix":{"Number":"Fix"},"entity":"Entity","text":"Text","unit":{"Record":{}},"pair":{"Record":{"x":"i32","y":"i32"}},"arr_i32":{"Array":"i32"},"arr_pair":{"Array":"pair"},"arr_text":{"Array":"text"},"tag_a":{"Record":{"v":"i32"}},"tag_b":{"Record":{"w":"i32"}},"opt_text":{"Sum":{"none":"unit","some":"text"}}},"resources":{"left_texts":["arr_text",[]],"right_texts":["arr_text",[]],"left_out":["text",""],"right_out":["text",""]},"components":{"tag_a":"tag_a","tag_b":"tag_b"},"installed":[[1,"tag_a",{"v":10}],[2,"tag_b",{"w":25}]],"before_resume":null,"budget":64,"fuel":64}
region main {"signature":{"params":[],"result":"unit"},"slots":{"u":{"Value":"unit"}},"owner":null,"lower":null}
m:0 - Const ["u",{}]
m:1 - Return "u"
region left {"signature":{"params":[["fail",{"Value":"bool"}]],"result":"text"},"slots":{"buf":{"Inout":"arr_i32"},"arr":{"Value":"arr_i32"},"q":{"QueryCursor":[[["tag_a","Read"]],false]},"ent":{"Value":"entity"},"ca":{"ReadOnly":"tag_a"},"fa":{"ReadOnly":"i32"},"va":{"Value":"i32"},"fx":{"Value":"fix"},"zero":{"Value":"i32"},"txt":{"Value":"text"},"new_e":{"Value":"entity"},"ca_val":{"Value":"tag_a"},"ex":{"Value":"i32"},"tp":{"Inout":"arr_text"},"outp":{"Inout":"text"},"u":{"Value":"unit"}},"owner":null,"lower":null}
left:0 - Int ["va",0]
left:1 - Const ["arr",[1,2,3,4,5]]
left:2 - Local ["buf","arr"]
left:3 - OpenQuery ["q",[["tag_a","Read"]],false]
left:4 - Mark
left:5 - AdvanceQuery ["q",["ent","ca"],"left:8"]
left:6 ! Field ["fa","ca","v"]
left:7 ! Read ["va","fa"]
left:8 - Const ["fx",4294967296]
left:9 - Int ["zero",0]
left:10 ! Builtin ["txt","Format",["fx","zero"],false]
left:11 - Branch ["fail","left:12","left:13"]
left:12 ! Charge {"node":"left","ordinal":12}
left:13 - Int ["va",99]
left:14 - PackRecord ["ca_val",{"v":"va"}]
left:15 ! Spawn "new_e"
left:17 ! Attach ["new_e","tag_a","ca_val"]
left:18 - Resource ["tp","left_texts"]
left:19 ! Builtin ["u","ArrayPush",["tp","txt"],false]
left:20 ! ExternCall ["ex","ext.left",["va"],false]
left:21 - Resource ["outp","left_out"]
left:22 ! Write ["outp","txt"]
left:23 - Return "txt"
region right {"signature":{"params":[["fail",{"Value":"bool"}],["arg",{"Value":"i32"}]],"result":"text"},"slots":{"buf":{"Inout":"arr_pair"},"arr":{"Value":"arr_pair"},"pr":{"Value":"pair"},"x":{"Value":"i32"},"y":{"Value":"i32"},"q":{"QueryCursor":[[["tag_b","Read"]],false]},"ent":{"Value":"entity"},"cb":{"ReadOnly":"tag_b"},"fb":{"ReadOnly":"i32"},"wb":{"Value":"i32"},"zero":{"Value":"i32"},"txt":{"Value":"text"},"ex":{"Value":"i32"},"new_e":{"Value":"entity"},"cb_val":{"Value":"tag_b"},"tp":{"Inout":"arr_text"},"popped":{"Value":"opt_text"},"outp":{"Inout":"text"},"u":{"Value":"unit"}},"owner":null,"lower":null}
right:0 - Int ["wb",0]
right:1 - Const ["arr",[]]
right:2 - Local ["buf","arr"]
right:3 - Int ["x",7]
right:4 - Int ["y",8]
right:5 - PackRecord ["pr",{"x":"x","y":"y"}]
right:6 ! Builtin ["u","ArrayPush",["buf","pr"],false]
right:7 - OpenQuery ["q",[["tag_b","Read"]],false]
right:8 - Mark
right:9 - AdvanceQuery ["q",["ent","cb"],"right:12"]
right:10 ! Field ["fb","cb","w"]
right:11 ! Read ["wb","fb"]
right:12 ! Charge {"node":"right","ordinal":12}
right:13 - Branch ["fail","right:14","right:15"]
right:14 ! Charge {"node":"right","ordinal":14}
right:15 - Int ["zero",0]
right:16 ! Builtin ["txt","Format",["wb","zero"],false]
right:17 ! ExternCall ["ex","ext.right",["arg"],false]
right:18 - PackRecord ["cb_val",{"w":"ex"}]
right:19 ! Spawn "new_e"
right:21 ! Attach ["new_e","tag_b","cb_val"]
right:22 - Resource ["tp","right_texts"]
right:23 ! Builtin ["u","ArrayPush",["tp","txt"],false]
right:24 ! Builtin ["popped","ArrayPop",["tp"],false]
right:25 ! Builtin ["u","ArrayPush",["tp","txt"],false]
right:26 - Resource ["outp","right_out"]
right:27 ! Write ["outp","txt"]
right:28 - Return "txt"
"#.parse().unwrap();

    let roots = ["main".into()];
    let targets = ["left".into(), "right".into()];
    let image = lower_all_native_hosted(&program, &roots, &targets).unwrap();
    let ids = runtime_ids(&program);
    let codec = Codec { layouts: &program.config.layouts, ids: &ids };
    let mut world = rt::Fast::default();
    for (name, (layout, value)) in &program.config.resources {
        let id = ids.resources.resolve(name).unwrap();
        world.declare(rt::Kind::Resource(id), &rt::Declaration { base: codec.shape(layout), extensions: vec![] });
        world.resource(id, &codec.to_value(layout, value));
    }
    for (name, layout) in &program.config.components {
        let id = ids.components.resolve(name).unwrap();
        world.declare(rt::Kind::Component(id), &rt::Declaration { base: codec.shape(layout), extensions: vec![] });
    }
    let mut entities = BTreeMap::<u64, BTreeSet<String>>::new();
    for (born, comp, _) in &program.config.installed {
        entities.entry(*born).or_default().insert(comp.clone());
    }
    let births = Births(entities.keys().copied().collect());
    for &born in &births.0 {
        let row = world.spawn();
        assert_eq!(births.logical(row), Ok(born));
    }
    for (born, comp, val) in &program.config.installed {
        let row = births.row(*born).unwrap();
        let id = ids.components.resolve(comp).unwrap();
        world.install(row, id, &codec.to_value(comp, val)).unwrap();
    }

    let out = std::env::temp_dir().join(format!("faux-hosted-dispatch-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&out);
    let exports: Vec<_> = image.symbols.values().copied().collect();
    let artifact = compile_image(&image, &out, &exports, false).unwrap();
    let hosted = HostedSession::link(&world, &image, 0..image.hosted.len(), &artifact.library, &program, &ids).unwrap();

    let extern_calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::<(String, Vec<u64>)>::new()));
    let recorded = extern_calls.clone();
    let handler: faux_vm::ExternHandler = std::sync::Arc::new(move |name, args| {
        let words = args.iter().map(|val| match val {
            rt::Value::Word(word) => *word,
            other => panic!("预期标量参数，实际为：{other:?}"),
        }).collect();
        recorded.lock().unwrap().push((name.to_owned(), words));
        match name {
            "ext.left" => Some(Ok(rt::Value::Word(111))),
            "ext.right" => Some(Ok(rt::Value::Word(123))),
            _ => None,
        }
    });
    let mut structure = SealedStructure {
        codec: &Codec { layouts: codec.layouts, ids: ids.clone() },
        births: &births,
        entities: &mut entities,
        extern_handler: Some(&handler),
        host_requests: &mut vec![],
    };

    // 1) left 在分配缓冲、打开查询并写入动态文本后于私有位点下标 12（ordinal 12）故障；
    //    归还的缓冲组须清空动态文本与游标，且保留存储容量给后续入口复用。
    let mut faulted = hosted.frame(0);
    faulted.params().0.push(1);
    assert_eq!(
        faulted.invoke(&mut world, &mut structure, &mut [0, 8], false),
        Err((Fault::Abandoned, Site { node: "left".into(), ordinal: 12 }))
    );
    let pooled_ptr = faulted.scratch.as_deref().unwrap().storage[0][0].as_ptr();
    assert!(faulted.scratch.as_deref().unwrap().storage[0][0].len() >= 5);
    assert_eq!(faulted.scratch.as_deref().unwrap().dynamic_texts, vec!["1".to_owned()]);
    drop(faulted);

    // 2) right（入口 1）复用同一缓冲组：不同元素宽度（width=2）从 len=0 起步，且全部宿主表
    //    （queries/installs/formats/externs/array_ops/paths）都按 entry->id=1 读到 right 自己的描述符。
    let mut right_ok = hosted.frame(1);
    {
        let scratch = right_ok.scratch.as_deref().unwrap();
        assert_eq!(scratch.storage[0][0].as_ptr(), pooled_ptr);
        assert_eq!(scratch.buffers[0].len, 0);
        assert_eq!(scratch.buffers[1].len, 0);
        assert!(scratch.buffers[1].cap >= 2);
        assert!(scratch.dynamic_texts.is_empty());
    }
    right_ok.params().0.extend_from_slice(&[0, 77]);
    right_ok.invoke(&mut world, &mut structure, &mut [8, 8], false).unwrap();
    {
        let scratch = right_ok.scratch.as_deref().unwrap();
        assert_eq!(scratch.buffers[0].len, 0);
        assert_eq!(scratch.buffers[1].len, 1);
        assert_eq!(&scratch.storage[0][1][..2], &[7, 8]);
        assert_eq!(scratch.result[0] as usize, hosted.data.strings.len());
    }
    assert_eq!(right_ok.result(&codec), rt::Value::Text("25".into()));
    drop(right_ok);

    assert_eq!(
        *extern_calls.lock().unwrap(),
        vec![("ext.right".to_owned(), vec![77])]
    );
    for (res, expected) in [
        ("right_out", rt::Value::Text("25".into())),
        ("right_texts", rt::Value::Array(vec![rt::Value::Text("25".into())])),
        ("left_out", rt::Value::Text(String::new())),
        ("left_texts", rt::Value::Array(vec![])),
    ] {
        let place = rt::Place { root: rt::Root::Resource(ids.resources.resolve(res).unwrap()), path: vec![] };
        assert_eq!(world.read(&place).unwrap(), expected, "{res}");
    }
    assert_eq!(structure.entities.get(&3).map(|set| set.contains("tag_b")), Some(true));
    let tag_b = ids.components.resolve("tag_b").unwrap();
    let row3 = births.row(3).unwrap();
    let root3 = world.component(row3, tag_b).unwrap();
    let w_place = world.project(&rt::Place { root: root3, path: vec![] }, rt::Step::Field(ids.fields.resolve("w").unwrap())).unwrap();
    assert_eq!(world.read(&w_place).unwrap(), rt::Value::Word(123));

    // 3) right 在同一私有位点下标 12（ordinal 12）故障，仍精确报告 right:12 而非 left:12。
    let mut right_fault = hosted.frame(1);
    right_fault.params().0.extend_from_slice(&[0, 0]);
    assert_eq!(
        right_fault.invoke(&mut world, &mut structure, &mut [0, 8], false),
        Err((Fault::Abandoned, Site { node: "right".into(), ordinal: 12 }))
    );
    drop(right_fault);

    drop(artifact);
    std::fs::remove_dir_all(out).unwrap();
}
