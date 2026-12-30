use faux_exec::{
    abi::{Fields, Layout, Names, Signature, Ty},
    ir::{Builtin, Config, Header, Op, Program, Region, Site, Step},
    number::{Number, Overflow},
    reference::FrameMeter,
};
use faux_vm::{
    Code, MixedEffect, MixedNativeOutcome, compile,
    save::{
        EncodedValue, SAVE_FILE_EXTENSION, SAVE_FORMAT_VERSION, SaveData, SaveMeta,
        SavedComponent, SavedResource, SavedTimer, read_save_file,
        resolve_save_path, write_save_file,
    },
};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};

static TEST_DIR_SEQ: AtomicU64 = AtomicU64::new(0);

fn fresh_temp_dir(tag: &str) -> PathBuf {
    let seq = TEST_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "faux_vm_save_test_{}_{}_{}",
        tag,
        std::process::id(),
        seq
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn meter() -> FrameMeter {
    FrameMeter {
        budget: 100_000,
        fuel: 100_000,
    }
}

fn site(node: &str, ordinal: u32) -> Site {
    Site {
        node: node.to_owned(),
        ordinal,
    }
}

fn step(node: &str, ordinal: u32, op: Op) -> Step {
    let failure = op.can_fail();
    Step {
        site: site(node, ordinal),
        failure,
        op,
    }
}

/// 构造包含几乎全部二档布局的程序：
/// - i32 / i64 / i8 / u16 / fix / f32 / f64 / bool / text / entity / unit
/// - Id<game::Item> / array<i32> / fixedArray<i32,2> / map<i32> / registryMap<Id<game::Item>,i32>
/// - set<i32> / set<Id<game::Item>> / tuple<i32,text> / optional<i32>
/// - 纯无参枚举 game::Season ($tag: i32)
/// - 带空/单/多载荷枚举 game::Action
/// - $literal: 常量池伪资源
fn rich_program() -> Program {
    let mut layouts = Names::new();
    layouts.insert("i32".into(), Layout::I32);
    layouts.insert("i64".into(), Layout::I64);
    layouts.insert(
        "i8".into(),
        Layout::Number(Number::integer(8, true, Overflow::Check)),
    );
    layouts.insert(
        "u16".into(),
        Layout::Number(Number::integer(16, false, Overflow::Check)),
    );
    layouts.insert("fix".into(), Layout::Number(Number::Fix));
    layouts.insert("f32".into(), Layout::Number(Number::F32));
    layouts.insert("f64".into(), Layout::Number(Number::F64));
    layouts.insert("bool".into(), Layout::Bool);
    layouts.insert("text".into(), Layout::Text);
    layouts.insert("entity".into(), Layout::Entity);
    layouts.insert("unit".into(), Layout::Record(Fields::new()));
    layouts.insert("std.shell::SaveTicket".into(), Layout::SaveTicket);
    layouts.insert("std.shell::WorldSnapshot".into(), Layout::Snapshot);
    layouts.insert(
        "Id<game::Item>".into(),
        Layout::RegistryId(vec!["apple".into(), "gem".into(), "wood".into()]),
    );
    layouts.insert("array<i32>".into(), Layout::Array("i32".into()));
    layouts.insert("fixedArray<i32,2>".into(), Layout::FixedArray("i32".into(), 2));
    layouts.insert("map<i32>".into(), Layout::Map("i32".into(), "i32".into()));
    layouts.insert(
        "orderedMap<Id<game::Item>,i32>".into(),
        Layout::Map("Id<game::Item>".into(), "i32".into()),
    );
    layouts.insert("set<i32>".into(), Layout::Map("i32".into(), "unit".into()));
    layouts.insert(
        "set<Id<game::Item>>".into(),
        Layout::Map("Id<game::Item>".into(), "unit".into()),
    );
    layouts.insert(
        "tuple<i32,text>".into(),
        Layout::Record(Fields::from([
            ("0".into(), "i32".into()),
            ("1".into(), "text".into()),
        ])),
    );
    layouts.insert(
        "optional<i32>".into(),
        Layout::Sum(Names::from([
            ("some".into(), "i32".into()),
            ("none".into(), "unit".into()),
        ])),
    );
    layouts.insert(
        "game::Season".into(),
        Layout::Record(Fields::from([("$tag".into(), "i32".into())])),
    );
    layouts.insert(
        "tuple<i32,i32>".into(),
        Layout::Record(Fields::from([
            ("0".into(), "i32".into()),
            ("1".into(), "i32".into()),
        ])),
    );
    layouts.insert(
        "game::Action".into(),
        Layout::Sum(Names::from([
            ("Idle".into(), "unit".into()),
            ("Heal".into(), "i32".into()),
            ("Move".into(), "tuple<i32,i32>".into()),
        ])),
    );
    layouts.insert(
        "game::State".into(),
        Layout::Record(Fields::from([
            ("score".into(), "i32".into()),
            ("big".into(), "i64".into()),
            ("tiny".into(), "i8".into()),
            ("port".into(), "u16".into()),
            ("fx".into(), "fix".into()),
            ("ratio".into(), "f32".into()),
            ("precise".into(), "f64".into()),
            ("flag".into(), "bool".into()),
            ("label".into(), "text".into()),
            ("hero".into(), "entity".into()),
            ("item".into(), "Id<game::Item>".into()),
            ("arr".into(), "array<i32>".into()),
            ("pair".into(), "fixedArray<i32,2>".into()),
            ("imap".into(), "map<i32>".into()),
            ("rmap".into(), "orderedMap<Id<game::Item>,i32>".into()),
            ("iset".into(), "set<i32>".into()),
            ("rset".into(), "set<Id<game::Item>>".into()),
            ("tup".into(), "tuple<i32,text>".into()),
            ("opt_some".into(), "optional<i32>".into()),
            ("opt_none".into(), "optional<i32>".into()),
            ("season".into(), "game::Season".into()),
            ("act_idle".into(), "game::Action".into()),
            ("act_heal".into(), "game::Action".into()),
            ("act_move".into(), "game::Action".into()),
            ("u".into(), "unit".into()),
        ])),
    );
    layouts.insert(
        "game::Pos".into(),
        Layout::Record(Fields::from([
            ("x".into(), "i32".into()),
            ("y".into(), "i32".into()),
        ])),
    );
    layouts.insert("game::Marker".into(), Layout::Record(Fields::new()));

    let f32_bits = 1.25f32.to_bits() as u64;
    let f64_bits = std::f64::consts::PI.to_bits();
    let initial_state = json!({
        "score": 42,
        "big": -9000000000_i64,
        "tiny": -12,
        "port": 65500_u64,
        "fx": (3_i64 << 32) + (1_i64 << 31),
        "ratio": f32_bits,
        "precise": f64_bits,
        "flag": true,
        "label": "你好Faux",
        "hero": 0_u64,
        "item": "gem",
        "arr": [10, 20, 30],
        "pair": [7, 8],
        "imap": {"-5": 100, "2": 200},
        "rmap": {"apple": 3, "wood": 9},
        "iset": {"1": {}, "9": {}},
        "rset": {"gem": {}},
        "tup": {"0": 77, "1": "ok"},
        "opt_some": {"some": 123},
        "opt_none": {"none": {}},
        "season": {"$tag": 1},
        "act_idle": {"Idle": {}},
        "act_heal": {"Heal": 55},
        "act_move": {"Move": {"0": -3, "1": 4}},
        "u": {}
    });

    let mut resources = Names::new();
    resources.insert("game::state".into(), ("game::State".into(), initial_state));
    resources.insert("$literal:[\"unit\",{}]".into(), ("unit".into(), json!({})));
    resources.insert(
        "$literal:[\"text\",\"slot_early\"]".into(),
        ("text".into(), json!("slot_early")),
    );
    resources.insert(
        "$literal:[\"text\",\"slot_other\"]".into(),
        ("text".into(), json!("slot_other")),
    );
    resources.insert(
        "$literal:[\"text\",\"../escape\"]".into(),
        ("text".into(), json!("../escape")),
    );

    let mut components = Names::new();
    components.insert("game::Pos".into(), "game::Pos".into());
    components.insert("game::Marker".into(), "game::Marker".into());

    let mut regions = Names::new();

    // 1. game::setup：生成实体 1, 2, 3，挂载组件，销毁实体 2，记录 hero = 3，调度定时器到 2 帧后
    regions.insert(
        "game::setup".into(),
        Region {
            header: Header {
                signature: Signature {
                    params: vec![],
                    result: "unit".into(),
                },
                slots: Names::from([
                    ("e1".into(), Ty::Value("entity".into())),
                    ("e2".into(), Ty::Value("entity".into())),
                    ("e3".into(), Ty::Value("entity".into())),
                    ("x1".into(), Ty::Value("i32".into())),
                    ("y1".into(), Ty::Value("i32".into())),
                    ("p1".into(), Ty::Value("game::Pos".into())),
                    ("x3".into(), Ty::Value("i32".into())),
                    ("y3".into(), Ty::Value("i32".into())),
                    ("p3".into(), Ty::Value("game::Pos".into())),
                    ("mk".into(), Ty::Value("game::Marker".into())),
                    ("st".into(), Ty::Inout("game::State".into())),
                    ("hero_f".into(), Ty::Inout("entity".into())),
                    ("delta".into(), Ty::Value("i32".into())),
                    ("delay".into(), Ty::Value("i32".into())),
                    ("u_res".into(), Ty::Inout("unit".into())),
                    ("u".into(), Ty::Value("unit".into())),
                ]),
                lower: None,
                owner: None,
            },
            steps: vec![
                step("s", 0, Op::Spawn("e1".into())),
                step("s", 2, Op::Spawn("e2".into())),
                step("s", 4, Op::Spawn("e3".into())),
                step("s", 6, Op::Int("x1".into(), 10)),
                step("s", 7, Op::Int("y1".into(), 20)),
                step(
                    "s",
                    8,
                    Op::PackRecord(
                        "p1".into(),
                        Names::from([("x".into(), "x1".into()), ("y".into(), "y1".into())]),
                    ),
                ),
                step("s", 9, Op::Attach("e1".into(), "game::Pos".into(), "p1".into())),
                step("s", 10, Op::Attach("e2".into(), "game::Pos".into(), "p1".into())),
                step("s", 11, Op::Int("x3".into(), 30)),
                step("s", 12, Op::Int("y3".into(), 40)),
                step(
                    "s",
                    13,
                    Op::PackRecord(
                        "p3".into(),
                        Names::from([("x".into(), "x3".into()), ("y".into(), "y3".into())]),
                    ),
                ),
                step("s", 14, Op::Attach("e3".into(), "game::Pos".into(), "p3".into())),
                step("s", 15, Op::PackRecord("mk".into(), Names::new())),
                step("s", 16, Op::Attach("e3".into(), "game::Marker".into(), "mk".into())),
                step("s", 17, Op::Destroy("e2".into())),
                step("s", 18, Op::Resource("st".into(), "game::state".into())),
                step("s", 19, Op::Field("hero_f".into(), "st".into(), "hero".into())),
                step("s", 20, Op::Write("hero_f".into(), "e3".into())),
                step("s", 21, Op::Int("delta".into(), 100)),
                step("s", 22, Op::Int("delay".into(), 2)),
                step(
                    "s",
                    23,
                    Op::Schedule(
                        "game::on_timer".into(),
                        Names::from([("delta".into(), "delta".into())]),
                        "delay".into(),
                    ),
                ),
                step(
                    "s",
                    24,
                    Op::Resource("u_res".into(), "$literal:[\"unit\",{}]".into()),
                ),
                step("s", 25, Op::Read("u".into(), "u_res".into())),
                step("s", 26, Op::Return("u".into())),
            ],
        },
    );

    // 2. game::on_timer(delta: i32)：将 score 增加 delta，顺便验证 $literal 可读
    regions.insert(
        "game::on_timer".into(),
        Region {
            header: Header {
                signature: Signature {
                    params: vec![("delta".into(), Ty::Value("i32".into()))],
                    result: "unit".into(),
                },
                slots: Names::from([
                    ("st".into(), Ty::Inout("game::State".into())),
                    ("sf".into(), Ty::Inout("i32".into())),
                    ("cur".into(), Ty::Value("i32".into())),
                    ("next".into(), Ty::Value("i32".into())),
                    ("u_res".into(), Ty::Inout("unit".into())),
                    ("u".into(), Ty::Value("unit".into())),
                ]),
                lower: None,
                owner: None,
            },
            steps: vec![
                step("t", 0, Op::Resource("st".into(), "game::state".into())),
                step("t", 1, Op::Field("sf".into(), "st".into(), "score".into())),
                step("t", 2, Op::Read("cur".into(), "sf".into())),
                step("t", 3, Op::Add("next".into(), "cur".into(), "delta".into())),
                step("t", 4, Op::Write("sf".into(), "next".into())),
                step(
                    "t",
                    5,
                    Op::Resource("u_res".into(), "$literal:[\"unit\",{}]".into()),
                ),
                step("t", 6, Op::Read("u".into(), "u_res".into())),
                step("t", 7, Op::Return("u".into())),
            ],
        },
    );

    // 3. game::spawn_one：再生成一个实体并把其出生号存进 hero
    regions.insert(
        "game::spawn_one".into(),
        Region {
            header: Header {
                signature: Signature {
                    params: vec![],
                    result: "unit".into(),
                },
                slots: Names::from([
                    ("e".into(), Ty::Value("entity".into())),
                    ("st".into(), Ty::Inout("game::State".into())),
                    ("hf".into(), Ty::Inout("entity".into())),
                    ("u_res".into(), Ty::Inout("unit".into())),
                    ("u".into(), Ty::Value("unit".into())),
                ]),
                lower: None,
                owner: None,
            },
            steps: vec![
                step("sp", 0, Op::Spawn("e".into())),
                step("sp", 2, Op::Resource("st".into(), "game::state".into())),
                step("sp", 3, Op::Field("hf".into(), "st".into(), "hero".into())),
                step("sp", 4, Op::Write("hf".into(), "e".into())),
                step(
                    "sp",
                    5,
                    Op::Resource("u_res".into(), "$literal:[\"unit\",{}]".into()),
                ),
                step("sp", 6, Op::Read("u".into(), "u_res".into())),
                step("sp", 7, Op::Return("u".into())),
            ],
        },
    );

    // 4. game::early_snapshot_save：帧内把 score 改 10 -> Snapshot -> 再改 score 99 -> WriteSave
    regions.insert(
        "game::early_snapshot_save".into(),
        Region {
            header: Header {
                signature: Signature {
                    params: vec![],
                    result: "unit".into(),
                },
                slots: Names::from([
                    ("st".into(), Ty::Inout("game::State".into())),
                    ("sf".into(), Ty::Inout("i32".into())),
                    ("ten".into(), Ty::Value("i32".into())),
                    ("ninety9".into(), Ty::Value("i32".into())),
                    ("snap".into(), Ty::Value("std.shell::WorldSnapshot".into())),
                    ("slot_r".into(), Ty::Inout("text".into())),
                    ("slot".into(), Ty::Value("text".into())),
                    ("ticket".into(), Ty::Value("std.shell::SaveTicket".into())),
                    ("u".into(), Ty::Value("unit".into())),
                ]),
                lower: None,
                owner: None,
            },
            steps: vec![
                step("es", 0, Op::Resource("st".into(), "game::state".into())),
                step("es", 1, Op::Field("sf".into(), "st".into(), "score".into())),
                step("es", 2, Op::Int("ten".into(), 10)),
                step("es", 3, Op::Write("sf".into(), "ten".into())),
                step("es", 4, Op::Snapshot("snap".into())),
                step("es", 5, Op::Int("ninety9".into(), 99)),
                step("es", 6, Op::Write("sf".into(), "ninety9".into())),
                step(
                    "es",
                    7,
                    Op::Resource(
                        "slot_r".into(),
                        "$literal:[\"text\",\"slot_early\"]".into(),
                    ),
                ),
                step("es", 8, Op::Read("slot".into(), "slot_r".into())),
                step(
                    "es",
                    9,
                    Op::Builtin(
                        "ticket".into(),
                        Builtin::IssueTicket,
                        vec!["slot".into()],
                        false,
                    ),
                ),
                step(
                    "es",
                    10,
                    Op::Builtin(
                        "u".into(),
                        Builtin::WriteSave,
                        vec!["ticket".into(), "slot".into(), "snap".into()],
                        false,
                    ),
                ),
                step("es", 11, Op::Return("u".into())),
            ],
        },
    );

    // 5. game::save_then_fault：写档后故障回滚，不得落盘
    regions.insert(
        "game::save_then_fault".into(),
        Region {
            header: Header {
                signature: Signature {
                    params: vec![],
                    result: "unit".into(),
                },
                slots: Names::from([
                    ("snap".into(), Ty::Value("std.shell::WorldSnapshot".into())),
                    ("slot_r".into(), Ty::Inout("text".into())),
                    ("slot".into(), Ty::Value("text".into())),
                    ("ticket".into(), Ty::Value("std.shell::SaveTicket".into())),
                    ("u".into(), Ty::Value("unit".into())),
                ]),
                lower: None,
                owner: None,
            },
            steps: vec![
                step("sf", 0, Op::Snapshot("snap".into())),
                step(
                    "sf",
                    1,
                    Op::Resource(
                        "slot_r".into(),
                        "$literal:[\"text\",\"slot_other\"]".into(),
                    ),
                ),
                step("sf", 2, Op::Read("slot".into(), "slot_r".into())),
                step(
                    "sf",
                    3,
                    Op::Builtin(
                        "ticket".into(),
                        Builtin::IssueTicket,
                        vec!["slot".into()],
                        false,
                    ),
                ),
                step(
                    "sf",
                    4,
                    Op::Builtin(
                        "u".into(),
                        Builtin::WriteSave,
                        vec!["ticket".into(), "slot".into(), "snap".into()],
                        false,
                    ),
                ),
                step("sf", 5, Op::Todo),
            ],
        },
    );

    // 6. game::save_wrong_ticket：票据发给 slot_early 但写 slot_other
    regions.insert(
        "game::save_wrong_ticket".into(),
        Region {
            header: Header {
                signature: Signature {
                    params: vec![],
                    result: "unit".into(),
                },
                slots: Names::from([
                    ("snap".into(), Ty::Value("std.shell::WorldSnapshot".into())),
                    ("r1".into(), Ty::Inout("text".into())),
                    ("s1".into(), Ty::Value("text".into())),
                    ("r2".into(), Ty::Inout("text".into())),
                    ("s2".into(), Ty::Value("text".into())),
                    ("ticket".into(), Ty::Value("std.shell::SaveTicket".into())),
                    ("u".into(), Ty::Value("unit".into())),
                ]),
                lower: None,
                owner: None,
            },
            steps: vec![
                step("wt", 0, Op::Snapshot("snap".into())),
                step(
                    "wt",
                    1,
                    Op::Resource("r1".into(), "$literal:[\"text\",\"slot_early\"]".into()),
                ),
                step("wt", 2, Op::Read("s1".into(), "r1".into())),
                step(
                    "wt",
                    3,
                    Op::Resource("r2".into(), "$literal:[\"text\",\"slot_other\"]".into()),
                ),
                step("wt", 4, Op::Read("s2".into(), "r2".into())),
                step(
                    "wt",
                    5,
                    Op::Builtin(
                        "ticket".into(),
                        Builtin::IssueTicket,
                        vec!["s1".into()],
                        false,
                    ),
                ),
                step(
                    "wt",
                    6,
                    Op::Builtin(
                        "u".into(),
                        Builtin::WriteSave,
                        vec!["ticket".into(), "s2".into(), "snap".into()],
                        false,
                    ),
                ),
                step("wt", 7, Op::Return("u".into())),
            ],
        },
    );

    // 7. game::save_escape：票据与槽名都为 "../escape"，修改 score=777 后提交，
    // 验证路径逃逸被拦截记拒绝日志，但已提交帧不回滚 (R-9)
    regions.insert(
        "game::save_escape".into(),
        Region {
            header: Header {
                signature: Signature {
                    params: vec![],
                    result: "unit".into(),
                },
                slots: Names::from([
                    ("st".into(), Ty::Inout("game::State".into())),
                    ("sf".into(), Ty::Inout("i32".into())),
                    ("v".into(), Ty::Value("i32".into())),
                    ("snap".into(), Ty::Value("std.shell::WorldSnapshot".into())),
                    ("r".into(), Ty::Inout("text".into())),
                    ("s".into(), Ty::Value("text".into())),
                    ("ticket".into(), Ty::Value("std.shell::SaveTicket".into())),
                    ("u".into(), Ty::Value("unit".into())),
                ]),
                lower: None,
                owner: None,
            },
            steps: vec![
                step("se", 0, Op::Resource("st".into(), "game::state".into())),
                step("se", 1, Op::Field("sf".into(), "st".into(), "score".into())),
                step("se", 2, Op::Int("v".into(), 777)),
                step("se", 3, Op::Write("sf".into(), "v".into())),
                step("se", 4, Op::Snapshot("snap".into())),
                step(
                    "se",
                    5,
                    Op::Resource("r".into(), "$literal:[\"text\",\"../escape\"]".into()),
                ),
                step("se", 6, Op::Read("s".into(), "r".into())),
                step(
                    "se",
                    7,
                    Op::Builtin(
                        "ticket".into(),
                        Builtin::IssueTicket,
                        vec!["s".into()],
                        false,
                    ),
                ),
                step(
                    "se",
                    8,
                    Op::Builtin(
                        "u".into(),
                        Builtin::WriteSave,
                        vec!["ticket".into(), "s".into(), "snap".into()],
                        false,
                    ),
                ),
                step("se", 9, Op::Return("u".into())),
            ],
        },
    );

    // 8. game::noop：空转一帧（用于推进定时器和验证帧前进）
    regions.insert(
        "game::noop".into(),
        Region {
            header: Header {
                signature: Signature {
                    params: vec![],
                    result: "unit".into(),
                },
                slots: Names::from([
                    ("u_res".into(), Ty::Inout("unit".into())),
                    ("u".into(), Ty::Value("unit".into())),
                ]),
                lower: None,
                owner: None,
            },
            steps: vec![
                step(
                    "np",
                    0,
                    Op::Resource("u_res".into(), "$literal:[\"unit\",{}]".into()),
                ),
                step("np", 1, Op::Read("u".into(), "u_res".into())),
                step("np", 2, Op::Return("u".into())),
            ],
        },
    );

    Program {
        config: Config {
            session: "save_test".into(),
            entry: "game::setup".into(),
            layouts,
            closure_targets: None,
            order: Names::new(),
            transient: Default::default(),
            resources,
            components,
            installed: vec![],
            before_resume: None,
            budget: 100_000,
            fuel: 100_000,
        },
        regions,
    }
}

fn rich_meta() -> SaveMeta {
    SaveMeta {
        mods: vec!["mod_weather".into()],
        unit_enums: BTreeMap::from([(
            "game::Season".into(),
            vec![
                "Spring".into(),
                "Summer".into(),
                "Autumn".into(),
                "Winter".into(),
            ],
        )]),
    }
}

#[test]
fn map_length_builtin_and_code_finish_deserialize() {
    let source = r#"
{"session":"maplen","entry":"main","layouts":{"i32":"I32","bool":"Bool","unit":{"Record":{}},"Id<Item>":{"RegistryId":["a","b","c"]},"imap":{"Map":"i32"},"rmap":{"RegistryMap":["Id<Item>","i32"]}},"resources":{"mp":["imap",{"1":10,"2":20}],"rmp":["rmap",{"a":7,"b":8,"c":9}]},"components":{},"installed":[],"before_resume":null,"budget":100,"fuel":100}
region helper {"signature":{"params":[["x",{"Value":"i32"}],["y",{"Value":"i32"}]],"result":"i32"},"slots":{"out":{"Value":"i32"}},"owner":null,"lower":null}
h:0 ! Add ["out","x","y"]
h:1 - Return "out"
region main {"signature":{"params":[],"result":"i32"},"slots":{"mp":{"Inout":"imap"},"rmp":{"Inout":"rmap"},"a":{"Value":"i32"},"b":{"Value":"i32"},"res":{"Value":"i32"}},"owner":null,"lower":null}
m:0 - Resource ["mp","mp"]
m:1 ! Builtin ["a","MapLength",["mp"],false]
m:2 - Resource ["rmp","rmp"]
m:3 ! Builtin ["b","MapLength",["rmp"],false]
m:4 ! Call ["res","helper",{"x":"a","y":"b"}]
m:7 - Return "res"
"#;
    let program: Program = source.parse().unwrap();
    let code = compile(&program).unwrap();

    // 验证 MapLength 与参考解释器一致
    let expected = program.run().unwrap();
    let fast = code.run_fast();
    let safe = code.run_safe();
    assert_eq!(fast.status, expected.1);
    assert_eq!(safe.status, expected.1);
    assert_eq!(fast.status, faux_exec::reference::Status::Done(json!(5)));

    // 验证 Code 反序列化 + finish_deserialize 重建直调表和 base_ids
    let bytes = code.bytes();
    let mut restored: Code = serde_json::from_slice(&bytes).unwrap();
    let base_ids = code.simulation().runtime_ids().clone();
    restored.finish_deserialize(Some(base_ids.clone()));
    let after = restored.run_fast();
    assert_eq!(after.status, faux_exec::reference::Status::Done(json!(5)));
    assert_eq!(restored.simulation().runtime_ids(), &base_ids);
}

#[test]
fn simulation_full_roundtrip_types_entities_timers_and_birthkey_monotonicity() {
    let program = rich_program();
    program.check().unwrap();
    let code = compile(&program).unwrap();
    let dir = fresh_temp_dir("roundtrip");

    let mut sim = code.simulation();
    sim.set_save_dir(Some(dir.clone()));
    sim.set_save_meta(rich_meta());

    // 帧 0：setup（spawn 1,2,3 -> destroy 2 -> schedule on_timer at due=2）
    assert!(sim.step::<true>(&["game::setup".into()], vec![], meter()).unwrap().is_ok());
    assert_eq!(sim.frame(), 1);
    assert_eq!(sim.resources()["game::state"]["hero"], json!(3));

    // 落盘到槽位
    let saved_path = sim.save_slot_to_disk("slot1").unwrap();
    assert!(saved_path.ends_with(format!("slot1{SAVE_FILE_EXTENSION}")));
    let raw_save = read_save_file(&saved_path).unwrap();
    assert_eq!(raw_save.version, SAVE_FORMAT_VERSION);
    assert_eq!(raw_save.frame, 1);
    assert_eq!(raw_save.born, 3);
    assert_eq!(raw_save.mods, vec!["mod_weather".to_string()]);
    assert_eq!(raw_save.resources.len(), 1);
    assert_eq!(raw_save.resources[0].name, "game.state");
    assert_eq!(raw_save.entities.len(), 2);
    assert_eq!(raw_save.entities[0].id, 1);
    assert_eq!(raw_save.entities[1].id, 3);
    assert_eq!(raw_save.timers.len(), 1);
    assert_eq!(raw_save.timers[0].due_frame, 2);
    assert_eq!(raw_save.timers[0].func, "game.on_timer");

    // 恢复到一个全新 Simulation
    let mut restored = code.simulation();
    restored.set_save_dir(Some(dir.clone()));
    restored.set_save_meta(rich_meta());
    let report = restored.load_slot_from_disk("slot1").unwrap();
    assert_eq!(report.frame, 1);
    assert_eq!(report.saved_mods, vec!["mod_weather".to_string()]);
    assert!(report.warnings.is_empty());
    assert_eq!(restored.frame(), 1);
    assert_eq!(restored.resources()["game::state"], sim.resources()["game::state"]);
    assert_eq!(restored.entities(), sim.entities());

    // 帧 1：spawn_one -> 新实体 BirthKey 必须为 4（绝不复用被销毁的 2）
    assert!(
        restored
            .step::<true>(&["game::spawn_one".into()], vec![], meter())
            .unwrap()
            .is_ok()
    );
    assert_eq!(restored.frame(), 2);
    assert_eq!(restored.resources()["game::state"]["hero"], json!(4));
    assert!(!restored.entities().contains_key(&2));
    assert!(restored.entities().contains_key(&4));
    // 定时器尚未到期（due == 2，刚跑完帧 1）
    assert_eq!(restored.resources()["game::state"]["score"], json!(42));

    // 帧 2：noop -> 到期定时器 game::on_timer(100) 触发，score 42 -> 142
    assert!(
        restored
            .step::<true>(&["game::noop".into()], vec![], meter())
            .unwrap()
            .is_ok()
    );
    assert_eq!(restored.frame(), 3);
    assert_eq!(restored.resources()["game::state"]["score"], json!(142));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn early_snapshot_rollback_ticket_mismatch_escape_and_atomic_overwrite() {
    let program = rich_program();
    let code = compile(&program).unwrap();
    let dir = fresh_temp_dir("semantics");

    let mut sim = code.simulation();
    sim.set_save_dir(Some(dir.clone()));
    sim.set_save_meta(rich_meta());

    // 1. 帧内早拍快照：先 score=10 -> Snapshot -> 再 score=99 -> WriteSave("slot_early")
    assert!(
        sim.step::<true>(&["game::early_snapshot_save".into()], vec![], meter())
            .unwrap()
            .is_ok()
    );
    assert_eq!(sim.resources()["game::state"]["score"], json!(99));
    assert_eq!(sim.log.last().unwrap(), "第 0 帧：已存档到「slot_early」");

    let mut check = code.simulation();
    check.set_save_dir(Some(dir.clone()));
    check.set_save_meta(rich_meta());
    check.load_slot_from_disk("slot_early").unwrap();
    // 磁盘里落盘的是早拍快照 score=10，不是帧末的 99！
    assert_eq!(check.resources()["game::state"]["score"], json!(10));
    assert_eq!(check.frame(), 0);

    // 2. 故障回滚不落盘
    let fault = sim
        .step::<true>(&["game::save_then_fault".into()], vec![], meter())
        .unwrap()
        .unwrap_err();
    assert_eq!(fault.kind, faux_exec::model::Fault::Todo);
    assert!(!dir.join(format!("slot_other{SAVE_FILE_EXTENSION}")).exists());
    assert_eq!(sim.frame(), 1);

    // 3. 票据错槽拒写
    assert!(
        sim.step::<true>(&["game::save_wrong_ticket".into()], vec![], meter())
            .unwrap()
            .is_ok()
    );
    assert_eq!(
        sim.log.last().unwrap(),
        "第 1 帧：拒绝存档。票是发给「slot_early」的，请求写的是「slot_other」"
    );
    assert!(!dir.join(format!("slot_other{SAVE_FILE_EXTENSION}")).exists());

    // 4. 路径逃逸拦截，且不回滚已提交帧 (R-9)
    assert!(
        sim.step::<true>(&["game::save_escape".into()], vec![], meter())
            .unwrap()
            .is_ok()
    );
    assert_eq!(sim.frame(), 3);
    assert_eq!(sim.resources()["game::state"]["score"], json!(777));
    assert!(sim.log.last().unwrap().contains("拒绝存档。无法写入「../escape」"));
    assert!(!dir.parent().unwrap().join(format!("escape{SAVE_FILE_EXTENSION}")).exists());

    // 5. 沙盒路径校验覆盖各类非法槽名
    for bad in [
        "",
        "/abs",
        "dir/",
        "../outside",
        "a/../b",
        "a\\b",
        "C:drive",
        ".hidden",
        "sub/.dot",
        "bad\0name",
        "bad\nname",
    ] {
        assert!(
            resolve_save_path(&dir, bad).is_err(),
            "应当拒绝非法槽名 `{bad}`"
        );
    }

    // 6. 原子覆盖同一槽位无临时文件残留
    let p1 = sim.save_slot_to_disk("slot_early").unwrap();
    let p2 = sim.save_slot_to_disk("slot_early").unwrap();
    assert_eq!(p1, p2);
    let entries: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert!(
        entries.iter().all(|name| !name.contains(".tmp.") && !name.contains(".bak.")),
        "不应残留临时文件：{entries:?}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn corrupted_save_preserves_world_and_unloaded_mod_warnings_work() {
    let program = rich_program();
    let code = compile(&program).unwrap();
    let dir = fresh_temp_dir("atomic_load");

    let mut sim = code.simulation();
    sim.set_save_meta(rich_meta());
    sim.step::<true>(&["game::setup".into()], vec![], meter()).unwrap().unwrap();
    let snapshot_before = sim.export_save().unwrap();

    // 1. 损坏 JSON 文件不破坏原世界
    let bad_json = dir.join("broken.fauxsave.json");
    std::fs::write(&bad_json, "{ not valid json").unwrap();
    assert!(sim.load_save_file(&bad_json).is_err());
    assert_eq!(sim.export_save().unwrap(), snapshot_before);

    // 2. 版本号错误不破坏原世界
    let mut bad_ver = snapshot_before.clone();
    bad_ver.version = 999;
    assert!(sim.import_save(&bad_ver).is_err());
    assert_eq!(sim.export_save().unwrap(), snapshot_before);

    // 3. 实体 id 超出 born 范围不破坏原世界
    let mut bad_born = snapshot_before.clone();
    bad_born.born = 1;
    assert!(sim.import_save(&bad_born).is_err());
    assert_eq!(sim.export_save().unwrap(), snapshot_before);

    // 4. 缺少必需资源不破坏原世界
    let mut missing_res = snapshot_before.clone();
    missing_res.resources.clear();
    assert!(sim.import_save(&missing_res).is_err());
    assert_eq!(sim.export_save().unwrap(), snapshot_before);

    // 5. 整数超出窄位宽 i8 范围不破坏原世界
    let mut bad_i8 = snapshot_before.clone();
    if let EncodedValue::Record { fields, .. } = &mut bad_i8.resources[0].value {
        for (k, v) in fields {
            if k == "tiny" {
                *v = EncodedValue::Int("500".into());
            }
        }
    }
    assert!(sim.import_save(&bad_i8).is_err());
    assert_eq!(sim.export_save().unwrap(), snapshot_before);

    // 6. 模组卸载兼容：多余资源、多余组件、记录多余扩展字段、缺失定时器函数、dropped_tasks
    let mut mod_unloaded = snapshot_before.clone();
    mod_unloaded.dropped_tasks = 2;
    mod_unloaded.resources.push(SavedResource {
        name: "removed_mod.ExtraRes".into(),
        value: EncodedValue::Int("1".into()),
    });
    mod_unloaded.entities[0].components.push(SavedComponent {
        name: "removed_mod.ExtraComp".into(),
        install: 1,
        value: EncodedValue::Record {
            name: "removed_mod.ExtraComp".into(),
            fields: vec![],
        },
    });
    if let EncodedValue::Record { fields, .. } = &mut mod_unloaded.resources[0].value {
        fields.push(("removed_ext_field".into(), EncodedValue::Bool(true)));
    }
    mod_unloaded.timers.push(SavedTimer {
        due_frame: 10,
        func: "removed_mod.gone_timer".into(),
        args: vec![],
        metered: true,
    });

    let report = sim.import_save(&mod_unloaded).unwrap();
    assert_eq!(report.dropped_tasks, 2);
    assert!(
        report.warnings.len() >= 5,
        "应收集全部兼容告警：{:?}",
        report.warnings
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn tier1_compiler_save_json_bidirectional_interop() {
    let program = rich_program();
    let code = compile(&program).unwrap();

    // 构造一份严格按 compiler/src/save.rs v1 格式编码的 JSON 文本（全点号名、f32 升宽为 f64 bits、
    // Set/Map/Array 带非零 gen/tag、无参枚举为 Variant、多参枚举展开 args、短名定时器）
    let f32_as_f64: f64 = (-2.5f32) as f64;
    let f64_val: f64 = 123.456789;
    let state_fields = json!([
        ["score", { "Int": "314" }],
        ["big", { "Int": "-123456789012" }],
        ["tiny", { "Int": "-128" }],
        ["port", { "Int": "8080" }],
        ["fx", { "Fix": 6442450944_i64 }],
        ["ratio", { "Float": { "bits": f32_as_f64.to_bits(), "approx": f32_as_f64 } }],
        ["precise", { "Float": { "bits": f64_val.to_bits(), "approx": f64_val } }],
        ["flag", { "Bool": false }],
        ["label", { "Text": "from_tier1" }],
        ["hero", { "Entity": 9 }],
        ["item", { "Id": { "registry": "game.Item", "entry": "wood" } }],
        ["arr", { "Array": { "gen": 4, "items": [[5, { "Int": "11" }], [6, { "Int": "22" }]] } }],
        ["pair", { "Array": { "gen": 0, "items": [[0, { "Int": "3" }], [0, { "Int": "4" }]] } }],
        ["imap", { "Map": { "gen": 7, "entries": [[{ "Int": "-1" }, { "Int": "99" }]] } }],
        ["rmap", { "Map": { "gen": 8, "entries": [[{ "Id": { "registry": "game.Item", "entry": "gem" } }, { "Int": "5" }]] } }],
        ["iset", { "Set": { "gen": 9, "items": [{ "Int": "7" }, { "Int": "8" }] } }],
        ["rset", { "Set": { "gen": 10, "items": [{ "Id": { "registry": "game.Item", "entry": "apple" } }] } }],
        ["tup", { "Tuple": [{ "Int": "5" }, { "Text": "tuple_hi" }] }],
        ["opt_some", { "Optional": { "Int": "88" } }],
        ["opt_none", { "Optional": null }],
        ["season", { "Variant": { "enum_name": "game.Season", "variant": "Winter", "args": [] } }],
        ["act_idle", { "Variant": { "enum_name": "game.Action", "variant": "Idle", "args": [] } }],
        ["act_heal", { "Variant": { "enum_name": "game.Action", "variant": "Heal", "args": [{ "Int": "66" }] } }],
        ["act_move", { "Variant": { "enum_name": "game.Action", "variant": "Move", "args": [{ "Int": "12" }, { "Int": "-34" }] } }],
        ["u", "Unit"]
    ]);
    let tier1_json = json!({
        "version": 1,
        "frame": 7,
        "mods": ["dlc_a"],
        "born": 10,
        "installs": 12,
        "tags": 50,
        "dropped_tasks": 0,
        "resources": [
            {
                "name": "game.state",
                "value": {
                    "Record": {
                        "name": "game.State",
                        "fields": state_fields
                    }
                }
            }
        ],
        "entities": [
            {
                "id": 9,
                "components": [
                    {
                        "name": "game.Marker",
                        "install": 11,
                        "value": { "Record": { "name": "game.Marker", "fields": [] } }
                    },
                    {
                        "name": "game.Pos",
                        "install": 12,
                        "value": { "Record": { "name": "game.Pos", "fields": [["x", { "Int": "-9" }], ["y", { "Int": "18" }]] } }
                    }
                ]
            }
        ],
        "timers": [
            {
                "due_frame": 8,
                "func": "on_timer",
                "args": [{ "Int": "10" }],
                "metered": false
            }
        ]
    });

    let save_in: SaveData = serde_json::from_value(tier1_json).unwrap();

    let mut sim = code.simulation();
    sim.set_save_meta(rich_meta());
    let report = sim.import_save(&save_in).unwrap();
    assert!(report.warnings.is_empty(), "不应有告警：{:?}", report.warnings);
    assert_eq!(sim.frame(), 7);

    // 验证二档内部表示无损还原
    let st = &sim.resources()["game::state"];
    assert_eq!(st["score"], json!(314));
    assert_eq!(st["tiny"], json!(-128));
    assert_eq!(st["port"], json!(8080));
    assert_eq!(st["ratio"], json!((-2.5f32).to_bits() as u64));
    assert_eq!(st["precise"], json!(f64_val.to_bits()));
    assert_eq!(st["season"], json!({"$tag": 3}));
    assert_eq!(st["act_move"], json!({"Move": {"0": 12, "1": -34}}));
    assert_eq!(st["opt_some"], json!({"some": 88}));
    assert_eq!(st["opt_none"], json!({"none": {}}));
    assert_eq!(st["iset"], json!({"7": {}, "8": {}}));
    assert_eq!(st["rset"], json!({"apple": {}}));

    // 二档再导出为 JSON，验证所有一档规范全部满足
    let exported = sim.export_save().unwrap();
    let exported_json = serde_json::to_value(&exported).unwrap();
    assert_eq!(exported_json["version"], json!(1));
    assert_eq!(exported_json["frame"], json!(7));
    assert_eq!(exported_json["born"], json!(10));
    assert_eq!(exported_json["resources"][0]["name"], json!("game.state"));
    assert_eq!(exported_json["entities"][0]["components"][0]["name"], json!("game.Marker"));
    assert_eq!(exported_json["entities"][0]["components"][1]["name"], json!("game.Pos"));
    assert_eq!(exported_json["timers"][0]["func"], json!("game.on_timer"));

    // 校验无参枚举导出为 Variant、f32 导出为 f64 bits、Set 导出为 Set、多参枚举展开 args
    let fields = exported_json["resources"][0]["value"]["Record"]["fields"]
        .as_array()
        .unwrap();
    let field_val = |key: &str| -> &Value {
        &fields
            .iter()
            .find(|pair| pair[0] == key)
            .unwrap_or_else(|| panic!("缺少字段 {key}"))[1]
    };
    assert_eq!(
        field_val("season"),
        &json!({"Variant": {"enum_name": "game.Season", "variant": "Winter", "args": []}})
    );
    assert_eq!(
        field_val("ratio")["Float"]["bits"],
        json!(f32_as_f64.to_bits())
    );
    assert_eq!(
        field_val("iset"),
        &json!({"Set": {"gen": 0, "items": [{"Int": "7"}, {"Int": "8"}]}})
    );
    assert_eq!(
        field_val("rset"),
        &json!({"Set": {"gen": 0, "items": [{"Id": {"registry": "game.Item", "entry": "apple"}}]}})
    );
    assert_eq!(
        field_val("act_move"),
        &json!({"Variant": {"enum_name": "game.Action", "variant": "Move", "args": [{"Int": "12"}, {"Int": "-34"}]}})
    );
    assert_eq!(field_val("u"), &json!("Unit"));

    // 再写盘读盘并推进两帧验证定时器触发（due=8 -> 帧 7 不触发，帧 8 触发 score 314 -> 324）
    let dir = fresh_temp_dir("interop");
    let file_path = dir.join("interop.fauxsave.json");
    write_save_file(&file_path, &exported).unwrap();
    let reloaded = read_save_file(&file_path).unwrap();
    let mut sim2 = code.simulation();
    sim2.set_save_meta(rich_meta());
    sim2.import_save(&reloaded).unwrap();
    sim2.step::<true>(&["game::noop".into()], vec![], meter()).unwrap().unwrap();
    assert_eq!(sim2.resources()["game::state"]["score"], json!(314));
    sim2.step::<true>(&["game::noop".into()], vec![], meter()).unwrap().unwrap();
    assert_eq!(sim2.resources()["game::state"]["score"], json!(324));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn mixed_session_snapshot_capture_export_and_import() {
    let program = rich_program();
    let code = compile(&program).unwrap();

    let mut plan = faux_exec::abi::SessionPlan {
        session: program.config.session.clone(),
        entries: vec![],
    };
    plan.entries.push((
        faux_exec::abi::EntryKey {
            region: "game::noop".into(),
            instance: vec![],
            domain: faux_exec::abi::Domain::Sim,
            meter: faux_exec::abi::Meter::Base,
            kind: faux_exec::abi::EntryKind::Root,
        },
        faux_exec::abi::Binding::Bridge("native_snap".into()),
    ));

    let mut session = code
        .mixed_session_with_backend(&plan, |binding| match binding {
            faux_exec::abi::Binding::Bridge(name) if name == "native_snap" => {
                Some(Rc::new(|ctx, _args| {
                    let handle = ctx.capture_snapshot().unwrap();
                    let snap = ctx.take_snapshot(handle).unwrap();
                    ctx.effect(MixedEffect::Save(
                        "mixed_slot".into(),
                        "mixed_slot".into(),
                        Some(Box::new(snap)),
                    ));
                    Ok(MixedNativeOutcome::Returned(json!({})))
                }))
            }
            _ => None,
        })
        .unwrap();
    session.set_save_meta(rich_meta());

    let setup = session.link("game::setup").unwrap();
    let noop = session.link("game::noop").unwrap();

    // 帧 0 执行 setup（含定时调度，提交前须移交新增任务）
    let mut m = meter();
    {
        let mut frame = session.begin(0, vec![], &mut m).unwrap();
        assert!(frame.enter_root(&setup).unwrap().is_ok());
        let launches = frame.take_launches();
        assert_eq!(launches.len(), 1);
        frame.commit().unwrap();
    }

    // 帧 1 执行原生桥接捕获快照并发出 MixedEffect::Save
    let effects = {
        let mut frame = session.begin(1, vec![], &mut m).unwrap();
        assert!(frame.enter_root(&noop).unwrap().is_ok());
        frame.commit().unwrap()
    };
    assert_eq!(effects.len(), 1);
    let captured = match &effects[0] {
        MixedEffect::Save(issued, slot, Some(data)) => {
            assert_eq!(issued, "mixed_slot");
            assert_eq!(slot, "mixed_slot");
            (**data).clone()
        }
        _ => panic!("期望带快照载荷的 MixedEffect::Save"),
    };
    assert_eq!(captured.frame, 1);
    assert_eq!(captured.born, 3);

    // 通过 MixedSession::export_save / import_save 往返另一个会话，验证返回有效定时器与 direct_entities
    let exported = session
        .export_save(
            2,
            &[SavedTimer {
                due_frame: 5,
                func: "game::on_timer".into(),
                args: vec![EncodedValue::Int("50".into())],
                metered: false,
            }],
        )
        .unwrap();
    let mut restored = code.mixed_session();
    restored.set_save_meta(rich_meta());
    let (report, valid_timers) = restored.import_save(&exported).unwrap();
    assert_eq!(report.frame, 2);
    assert!(report.warnings.is_empty());
    assert_eq!(valid_timers.len(), 1);
    assert_eq!(valid_timers[0].func, "game::on_timer");
    assert_eq!(restored.snapshot().entities, session.snapshot().entities);
    assert_eq!(restored.snapshot().resources, session.snapshot().resources);
}

/// 存档里的记录按字段名存取：旧存档按名字序写出的字段表、与声明序不同的字段表，
/// 读回后世界与原来一致，不依赖成员顺序。
#[test]
fn saved_records_load_in_any_field_order() {
    let program = rich_program();
    let code = compile(&program).unwrap();
    let mut sim = code.simulation();
    sim.set_save_meta(rich_meta());
    sim.step::<true>(&["game::setup".into()], vec![], meter()).unwrap().unwrap();
    let mut saved = sim.export_save().unwrap();
    let EncodedValue::Record { fields, .. } = &mut saved.resources[0].value else { panic!() };
    fields.sort_by(|left, right| left.0.cmp(&right.0));
    let sorted = fields.iter().map(|(name, _)| name.clone()).collect::<Vec<_>>();
    let declared = vec!["score".to_owned(), "big".to_owned(), "tiny".to_owned()];
    assert!(sorted.windows(2).all(|pair| pair[0] < pair[1]));
    assert_ne!(&sorted[..3], &declared[..], "{sorted:?}");
    let mut restored = code.simulation();
    restored.set_save_meta(rich_meta());
    let report = restored.import_save(&saved).unwrap();
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
    assert_eq!(restored.resources()["game::state"], sim.resources()["game::state"]);
}

#[test]
fn restoring_a_world_retires_prior_location_witnesses_only_on_success() {
    use faux_exec::model::Projection;

    let code = compile(&rich_program()).unwrap();
    let mut session = code.mixed_session();
    session.set_save_meta(rich_meta());
    let saved = session.export_save(0, &[]).unwrap();
    let path = [Projection::Field("arr".into()), Projection::Index(1)];
    let position = session.location(None, "game::state", &path).unwrap();
    let held = std::thread::spawn(move || position).join().unwrap();
    let mut malformed = saved.clone();
    malformed.version = SAVE_FORMAT_VERSION + 1;
    assert!(session.import_save(&malformed).is_err());
    assert_eq!(session.read_location(&held), Some(json!(20)));
    session.import_save(&saved).unwrap();
    assert!(!session.valid_location(&held));
    assert_eq!(session.read_location(&held), None);
    let current = session.location(None, "game::state", &path).unwrap();
    assert_eq!(session.read_location(&current), Some(json!(20)));
}

#[test]
fn compact_enums_save_by_variant_name_without_an_external_table() {
    let mut program = rich_program();
    let mut tags = rich_meta().unit_enums["game::Season"].clone();
    let name = "game::Season".to_owned();
    program.config.layouts.insert(name.clone(), Layout::Record(Fields::unit_enum(tags.clone())));
    let code = compile(&program).unwrap();
    let mut save = code.simulation().export_save().unwrap();
    tags.swap(1, 3);
    program.config.layouts.insert(name, Layout::Record(Fields::unit_enum(tags)));
    let next = compile(&program).unwrap();
    let mut sim = next.simulation();
    sim.import_save(&save).unwrap();
    assert_eq!(sim.resources()["game::state"]["season"], json!({"$tag":3}));
    let EncodedValue::Record { fields, .. } = &mut save.resources[0].value else { panic!() };
    let (_, season) = fields.iter_mut().find(|(k,_)| k == "season").unwrap();
    let EncodedValue::Variant { variant, .. } = season else { panic!() };
    assert_eq!(variant, "Summer");
    *variant = "Unknown".into();
    assert!(sim.import_save(&save).is_err());
    assert_eq!(sim.resources()["game::state"]["season"], json!({"$tag":3}));

    let legacy = compile(&rich_program()).unwrap().simulation().export_save().unwrap();
    assert!(sim.import_save(&legacy).is_err());
    sim.set_save_meta(rich_meta());
    sim.import_save(&legacy).unwrap();
    assert_eq!(sim.resources()["game::state"]["season"], json!({"$tag":3}));
}

#[test]
fn nested_storage_roundtrips_through_both_readers_and_rejects_incomplete_writes() {
    let dir = fresh_temp_dir("depth");
    let path = dir.join("deep.fauxsave.json");
    let nested = |depth| {
        let mut value = EncodedValue::Text(r#"["[]{\""#.repeat(512));
        for i in 0..depth {
            value = EncodedValue::Record {
                name: format!("module.Layer{i}"),
                fields: vec![("inner".into(), value)],
            };
        }
        SaveData {
            version: SAVE_FORMAT_VERSION,
            frame: 74,
            mods: vec![],
            born: 0,
            installs: 0,
            tags: 0,
            resources: vec![SavedResource {
                name: "module.root".to_owned(),
                value,
            }],
            entities: vec![],
            timers: vec![],
            dropped_tasks: 0,
        }
    };
    let original = nested(77);
    write_save_file(&path, &original).unwrap();
    let from_vm = read_save_file(&path);
    let from_source = faux::save::read_save_file(&path);
    assert!(
        from_vm.is_ok() && from_source.is_ok(),
        "{:?}, {:?}",
        from_vm.as_ref().err(),
        from_source.as_ref().err()
    );
    assert_eq!(from_vm.unwrap(), original);
    let from_source = from_source.unwrap();
    faux::save::write_save_file(&path, &from_source).unwrap();
    assert_eq!(read_save_file(&path).unwrap(), original);
    let good = std::fs::read(&path).unwrap();
    let oversized = nested(261);
    assert!(write_save_file(&path, &oversized).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), good);
    for bytes in [
        serde_json::to_vec(&oversized).unwrap(),
        [&good[..], b"0"].concat(),
        good[..good.len() - 1].to_vec(),
    ] {
        std::fs::write(&path, bytes).unwrap();
        assert!(read_save_file(&path).is_err());
        assert!(faux::save::read_save_file(&path).is_err());
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn saving_specialized_names_keeps_qualifiers_inside_their_arguments() {
    let mut program = rich_program();
    let resources = &mut program.config.resources;
    let first = "one.cache::total<units.market.Sample>";
    let second = "two.cache::total<units.market.Sample>";
    let nested = "one.cache::total<array<units.market.Sample>>";
    for (name, value) in [(first, 1), (second, 2), (nested, 3)] {
        resources.insert(name.into(), ("i32".into(), json!(value)));
    }
    let timer = r#"app.ops::on_timer#[{"named":{"pkg":"units.market","name":"Sample"}}]"#;
    let original = program.regions.remove("game::on_timer").unwrap();
    program.regions.insert(timer.into(), original);
    for step in &mut program.regions.get_mut("game::setup").unwrap().steps {
        if let Op::Schedule(target, ..) = &mut step.op {
            *target = timer.into();
        }
    }
    let code = compile(&program).unwrap();
    let mut sim = code.simulation();
    sim.set_save_meta(rich_meta());
    sim.step::<true>(&["game::setup".into()], vec![], meter())
        .unwrap()
        .unwrap();
    let mut save = sim.export_save().unwrap();
    let mut restored = code.simulation();
    restored.set_save_meta(rich_meta());
    let report = restored.import_save(&save).unwrap();
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
    assert_eq!(restored.resources(), sim.resources());
    for _ in 0..2 {
        restored
            .step::<true>(&["game::noop".into()], vec![], meter())
            .unwrap()
            .unwrap();
    }
    assert_eq!(restored.resources()["game::state"]["score"], 142);

    let short = |name: &str| name.split_once("::").unwrap().1.to_owned();
    let rename = |save: &mut SaveData, name: &str| {
        let dot = faux_vm::save::to_dot_name(name);
        save.resources
            .iter_mut()
            .find(|r| r.name == dot)
            .unwrap()
            .name = short(name);
    };
    rename(&mut save, nested);
    assert!(restored.import_save(&save).unwrap().warnings.is_empty());
    assert_eq!(restored.resources()[nested], 3);
    let before = restored.export_save().unwrap();
    rename(&mut save, first);
    assert!(restored.import_save(&save).unwrap_err().contains("歧义"));
    assert_eq!(restored.export_save().unwrap(), before);
}

fn source_and_vm(text: &str) -> (faux::run::Session, Code) {
    let sources = faux::library::complete(vec![faux::SourceFile {
        path: "usage.fox".into(),
        text: text.into(),
        is_mod: false,
    }]);
    let source = faux::run::Session::new(faux::build(&sources).unwrap().code, &[]).unwrap();
    let loaded = faux_pipeline::load_program(
        faux::emit_artifacts(&sources).unwrap(),
        sources.len(),
        Default::default(),
        None,
        &Default::default(),
    )
    .unwrap();
    (source, compile(&loaded.program).unwrap())
}

#[test]
fn generic_resources_roundtrip_between_source_and_execution_layouts() {
    let (mut source, code) = source_and_vm(
        r#"module org.usage : sim
struct Job {}
var calls<T>:i32=0
fn record() { calls<Job>+=3; calls<bool>+=5 }
"#,
    );
    source.call("org.usage.record", vec![]).unwrap();
    let saved: SaveData = serde_json::from_value(json!(source.export_save().unwrap())).unwrap();
    let mut session = code.simulation();
    assert!(session.import_save(&saved).unwrap().warnings.is_empty());
    assert_eq!(session.resources()["org.usage::calls<org.usage.Job>"], 3);
    session
        .step::<true>(&["org.usage::record".into()], vec![], meter())
        .unwrap()
        .unwrap();

    let saved = serde_json::from_value(json!(session.export_save().unwrap())).unwrap();
    assert!(source.import_save(&saved).unwrap().warnings.is_empty());
    let state: Value = serde_json::from_str(&source.snapshot()).unwrap();
    assert_eq!(state["resources"]["calls<org.usage.Job>"], 6);
    assert_eq!(state["resources"]["calls<bool>"], 10);
}

#[test]
fn empty_record_enum_arguments_keep_their_type_and_arity() {
    let (mut source, code) = source_and_vm(
        r#"module boxes : sim
struct Token {}
enum Choice { Skip, Taken(Token) }
var selected: Choice = Choice.Skip
fn mark() { selected = Choice.Taken(Token {}) }
"#,
    );
    let mut session = code.simulation();
    let empty = session.export_save().unwrap();
    source.call("boxes.mark", vec![]).unwrap();
    let saved: SaveData = serde_json::from_value(json!(source.export_save().unwrap())).unwrap();
    assert!(session.import_save(&saved).unwrap().warnings.is_empty());
    assert_eq!(session.export_save().unwrap().resources, saved.resources);
    session.import_save(&empty).unwrap();
    session
        .step::<true>(&["boxes::mark".into()], vec![], meter())
        .unwrap()
        .unwrap();
    let marked = session.export_save().unwrap();
    let transferred = serde_json::from_value(json!(marked)).unwrap();
    assert!(source.import_save(&transferred).unwrap().warnings.is_empty());
    assert_eq!(marked.resources, saved.resources);

    let mut invalid = marked.clone();
    let EncodedValue::Variant { args, .. } = &mut invalid.resources[0].value else {
        panic!()
    };
    let [EncodedValue::Record { name, .. }] = args.as_mut_slice() else {
        panic!()
    };
    assert_eq!(name, "boxes.Token");
    *name = "other.Token".into();
    session.import_save(&empty).unwrap();
    assert!(session.import_save(&invalid).is_err());
    assert_eq!(session.export_save().unwrap(), empty);

    // 旧执行形曾把显式空记录写为零参，重读后应恢复声明指定的记录名。
    let mut legacy = marked.clone();
    let EncodedValue::Variant { args, .. } = &mut legacy.resources[0].value else {
        panic!()
    };
    args.clear();
    session.import_save(&legacy).unwrap();
    assert_eq!(session.export_save().unwrap().resources, marked.resources);
}

#[test]
fn sets_and_maps_with_empty_values_do_not_silently_replace_each_other() {
    let (mut source, code) = source_and_vm(
        r#"module boxes : sim
struct Token {}
var tagged: Map<i32, Token> = Map()
var known: Set<i32> = Set()
fn mark() { tagged[1] = Token {}; known.insert(2) }
"#,
    );
    source.call("boxes.mark", vec![]).unwrap();
    let saved: SaveData = serde_json::from_value(json!(source.export_save().unwrap())).unwrap();
    let mut session = code.simulation();
    assert!(session.import_save(&saved).unwrap().warnings.is_empty());
    let marked = session.export_save().unwrap();
    let good = serde_json::from_value(json!(marked)).unwrap();
    assert!(source.import_save(&good).unwrap().warnings.is_empty());
    let empty_set = EncodedValue::Set {
        r#gen: 1,
        items: vec![],
    };
    let empty_map = EncodedValue::Map {
        r#gen: 2,
        entries: vec![],
    };
    for (name, value) in [("boxes.tagged", empty_set), ("boxes.known", empty_map)] {
        let mut invalid = marked.clone();
        let root = invalid.resources.iter_mut().find(|r| r.name == name).unwrap();
        root.value = value;
        let source_save = serde_json::from_value(json!(invalid)).unwrap();
        assert!(source.import_save(&source_save).is_err(), "{name}");
        assert!(session.import_save(&invalid).is_err(), "{name}");
        assert_eq!(session.export_save().unwrap(), marked);
    }
}

#[test]
fn tuple_payloads_keep_their_source_arity_across_saved_worlds() {
    let (mut source, code) = source_and_vm(
        r#"module boxes : sim
enum Choice { Skip, Packed((i32, i32)), Pair(i32, i32) }
var selected: Choice = Choice.Skip
fn pack() { selected = Choice.Packed((2, 4)) }
fn pair() { selected = Choice.Pair(3, 5) }
fn clear() { selected = Choice.Skip }
"#,
    );
    let mut session = code.simulation();
    for call in ["boxes.pack", "boxes.pair"] {
        source.call(call, vec![]).unwrap();
        let original = source.export_save().unwrap();
        let imported = serde_json::from_value(json!(original)).unwrap();
        assert!(session.import_save(&imported).unwrap().warnings.is_empty());
        let transferred = serde_json::from_value(json!(session.export_save().unwrap())).unwrap();
        source.call("boxes.clear", vec![]).unwrap();
        assert!(source.import_save(&transferred).unwrap().warnings.is_empty());
        assert_eq!(source.export_save().unwrap().resources, original.resources);

        for wrong_type in [true, false] {
            let mut invalid = session.export_save().unwrap();
            let EncodedValue::Variant { args, .. } = &mut invalid.resources[0].value else {
                panic!()
            };
            if wrong_type {
                args[1] = EncodedValue::Text("oops".into());
            } else {
                args.push(EncodedValue::Int("6".into()));
            }
            let bad = serde_json::from_value(json!(invalid)).unwrap();
            assert!(source.import_save(&bad).is_err());
            assert_eq!(source.export_save().unwrap().resources, original.resources);
        }
    }
}

#[test]
fn generic_timers_keep_their_instantiation_across_both_save_readers() {
    let (mut source, code) = source_and_vm(
        r#"module jobs : sim
struct Request {}
var count<T>: i32 = 0
action charge<T>(tag:T,n:i32) { count<T> += n }
fn enqueue<U>(tag:U,n:i32) { schedule(charge(tag,n), frames:2) }
fn queue() { enqueue(Request {},3); enqueue(true,5) }
"#,
    );
    source.call("jobs.queue", vec![]).unwrap();
    let saved: SaveData = serde_json::from_value(json!(source.export_save().unwrap())).unwrap();
    let mut session = code.simulation();
    let report = session.import_save(&saved).unwrap();
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
    let roundtrip = session.export_save().unwrap();
    assert_eq!(saved.timers, roundtrip.timers);
    assert_ne!(saved.timers[0].func, saved.timers[1].func);
    let mut legacy = saved.clone();
    for timer in &mut legacy.timers {
        timer.func = "jobs.charge".into();
    }
    assert!(session.import_save(&legacy).unwrap().warnings.is_empty());
    let old = serde_json::from_value(json!(legacy)).unwrap();
    assert!(source.import_save(&old).unwrap().warnings.is_empty());
    assert_eq!(saved.timers, session.export_save().unwrap().timers);
    assert_eq!(
        json!(saved.timers),
        json!(source.export_save().unwrap().timers)
    );

    let mut invalid = saved.clone();
    invalid.timers[1].func = saved.timers[0].func.clone();
    assert!(session.import_save(&invalid).is_err());
    let bad = serde_json::from_value(json!(invalid)).unwrap();
    assert!(source.import_save(&bad).is_err());
    assert_eq!(saved.timers, session.export_save().unwrap().timers);
    assert_eq!(
        json!(saved.timers),
        json!(source.export_save().unwrap().timers)
    );
    let transferred = serde_json::from_value(json!(roundtrip)).unwrap();
    assert!(
        source
            .import_save(&transferred)
            .unwrap()
            .warnings
            .is_empty()
    );
    for _ in 0..3 {
        session.step::<true>(&[], vec![], meter()).unwrap().unwrap();
        assert!(source.step(vec![]), "{:?}", source.fault());
    }
    let state: Value = serde_json::from_str(&source.snapshot()).unwrap();
    for (ty, expected) in [("jobs.Request", 3), ("bool", 5)] {
        let root = format!("count<{ty}>");
        assert_eq!(session.resources()[&format!("jobs::{root}")], expected);
        assert_eq!(state["resources"][&root], expected);
    }

    // 反向由执行形发起延迟，源码会话按保存的时刻和专化恢复。
    session
        .step::<true>(&["jobs::queue".into()], vec![], meter())
        .unwrap()
        .unwrap();
    let issued = session.export_save().unwrap();
    assert_eq!(issued.timers.len(), 2);
    let from_vm = serde_json::from_value(json!(issued)).unwrap();
    assert!(source.import_save(&from_vm).unwrap().warnings.is_empty());
    for _ in 0..2 {
        session.step::<true>(&[], vec![], meter()).unwrap().unwrap();
        assert!(source.step(vec![]), "{:?}", source.fault());
    }
    let state: Value = serde_json::from_str(&source.snapshot()).unwrap();
    assert_eq!(state["resources"]["count<jobs.Request>"], 6);
    assert_eq!(state["resources"]["count<bool>"], 10);
    assert_eq!(
        json!(session.export_save().unwrap().resources),
        json!(source.export_save().unwrap().resources)
    );
}

#[test]
fn const_specializations_reject_ambiguous_unspecialized_timers() {
    let (mut source, code) = source_and_vm(
        r#"module jobs : sim
var total: i32 = 0
action add<const N:i32>() { total += N }
fn queue() { schedule(add::<3>(), frames:1); schedule(add::<5>(), frames:1) }
"#,
    );
    source.call("jobs.queue", vec![]).unwrap();
    let mut session = code.simulation();
    let original = source.export_save().unwrap();
    let saved: SaveData = serde_json::from_value(json!(original)).unwrap();
    assert!(session.import_save(&saved).unwrap().warnings.is_empty());
    let before = session.export_save().unwrap();
    let mut legacy = saved;
    legacy.timers[1].func = "jobs.add".into();
    let old = serde_json::from_value(json!(legacy)).unwrap();
    assert!(session.import_save(&legacy).unwrap_err().contains("唯一"));
    assert!(source.import_save(&old).unwrap_err().contains("唯一"));
    assert_eq!(source.export_save().unwrap(), original);
    assert_eq!(session.export_save().unwrap(), before);
    for _ in 0..2 {
        session.step::<true>(&[], vec![], meter()).unwrap().unwrap();
        assert!(source.step(vec![]), "{:?}", source.fault());
    }
    assert_eq!(session.resources()["jobs::total"], 8);
    assert_eq!(source.resource("total"), Some(&faux::code::Value::Int(8)));
}

#[test]
fn associated_types_keep_their_concrete_contract_in_saved_roots_and_timers() {
    let (mut source, code) = source_and_vm(
        r#"module jobs : sim
interface Key { type Item }
struct Request {}
impl Key for Request { type Item = i32 }
var cache<T:Key>: Map<i32,T.Item> = Map()
action charge<T:Key>(tag:T,n:T.Item) { cache<T>[2]=n }
fn queue() { cache<Request>[1]=3; schedule(charge(Request {},5), frames:2) }
"#,
    );
    source.call("jobs.queue", vec![]).unwrap();
    let saved: SaveData = serde_json::from_value(json!(source.export_save().unwrap())).unwrap();
    let mut session = code.simulation();
    assert!(session.import_save(&saved).unwrap().warnings.is_empty());
    let before = session.export_save().unwrap();
    for change_root in [false, true] {
        let mut invalid = saved.clone();
        if change_root {
            let EncodedValue::Map { entries, .. } = &mut invalid.resources[0].value else {
                panic!()
            };
            entries[0].1 = EncodedValue::Bool(false);
        } else {
            invalid.timers[0].args[1] = EncodedValue::Bool(false);
        }
        let bad = serde_json::from_value(json!(invalid)).unwrap();
        assert!(session.import_save(&invalid).is_err());
        assert!(
            source.import_save(&bad).is_err(),
            "change_root={change_root}"
        );
        assert_eq!(session.export_save().unwrap(), before);
        assert_eq!(json!(source.export_save().unwrap()), json!(saved));
    }
}

#[test]
fn projected_arguments_also_select_the_saved_timer_and_state_instance() {
    let (mut source, code) = source_and_vm(
        r#"module jobs : sim
interface Key { type Item }
struct Request {}
impl Key for Request { type Item = i32 }
var count<T>: i32 = 0
action add<T>(value:T, delta:i32=count<T>) { count<T> += delta }
fn request<U:Key>(key:U, payload:U.Item) {
    count<U.Item> += 2
    schedule(add(payload), frames:1)
    count<U.Item> += 5
}
fn queue() { request(Request {},7) }
"#,
    );
    source.call("jobs.queue", vec![]).unwrap();
    let saved: SaveData = serde_json::from_value(json!(source.export_save().unwrap())).unwrap();
    assert_eq!(saved.timers[0].args[1], EncodedValue::Int("2".into()));
    let mut session = code.simulation();
    session
        .step::<true>(&["jobs::queue".into()], vec![], meter())
        .unwrap()
        .unwrap();
    let scheduled = session.export_save().unwrap();
    assert_eq!(scheduled.resources, saved.resources);
    assert_eq!(scheduled.timers, saved.timers);
    assert!(session.import_save(&saved).unwrap().warnings.is_empty());
    let other = serde_json::from_value(json!(session.export_save().unwrap())).unwrap();
    assert!(source.import_save(&other).unwrap().warnings.is_empty());
    for _ in 0..2 {
        session.step::<true>(&[], vec![], meter()).unwrap().unwrap();
        assert!(source.step(vec![]), "{:?}", source.fault());
    }
    assert_eq!(session.resources()["jobs::count<i32>"], 9);
    assert_eq!(
        source.resource("count<i32>"),
        Some(&faux::code::Value::Int(9))
    );
}

const SAVED_CALLBACKS: &str = r#"module app.chain : sim
fn inc(x:i32)->i32 { x+1 }
fn wrap(f:escaping fn(i32)->i32,bias:i32)->escaping fn(i32)->i32 {
    fn(n:i32){ f(n)+bias }
}
fn bump<const N:i32>(bias:i32)->escaping fn(i32)->i32 { fn(n:i32){ n+bias+N } }
fn apply(f:escaping fn(i32)->i32,n:i32)->i32 { f(n) }
var stored:[escaping fn(i32)->i32] = []
var result:i32 = 0
fn seed() { stored.push(wrap(wrap(inc,2),4)); stored.push(bump::<3>(7)) }
fn reset() { stored.clear(); result=0 }
fn use_it() { result=apply(stored[0],apply(stored[1],5)) }
"#;

#[test]
fn closure_environments_cross_source_and_execution_layouts() {
    let (mut source, code) = source_and_vm(SAVED_CALLBACKS);
    source.call("app.chain.seed", vec![]).unwrap();
    let saved: SaveData = serde_json::from_value(json!(source.export_save().unwrap())).unwrap();
    let mut session = code.simulation();
    session
        .step::<true>(&["app.chain::seed".into()], vec![], meter())
        .unwrap()
        .unwrap();
    let reverse = session.export_save().unwrap();
    session
        .step::<true>(&["app.chain::reset".into()], vec![], meter())
        .unwrap()
        .unwrap();
    assert!(session.import_save(&saved).unwrap().warnings.is_empty());
    source.call("app.chain.reset", vec![]).unwrap();
    assert!(
        source
            .import_save(&serde_json::from_value(json!(reverse)).unwrap())
            .unwrap()
            .warnings
            .is_empty()
    );
    session
        .step::<true>(&["app.chain::use_it".into()], vec![], meter())
        .unwrap()
        .unwrap();
    source.call("app.chain.use_it", vec![]).unwrap();
    assert_eq!(session.resources()["app.chain::result"], 22);
    assert_eq!(source.resource("result"), Some(&faux::code::Value::Int(22)));
}

fn callback_items(save: &mut Value) -> &mut Value {
    let resource = save["resources"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|item| item["name"] == "app.chain.stored")
        .unwrap();
    &mut resource["value"]["Array"]["items"]
}

#[test]
fn legacy_closures_remain_readable_only_on_their_original_backend() {
    fn remove_origin(value: &mut Value) {
        match value {
            Value::Object(object) => {
                object.remove("origin");
                object.values_mut().for_each(remove_origin);
            }
            Value::Array(array) => array.iter_mut().for_each(remove_origin),
            _ => (),
        }
    }
    let (mut source, code) = source_and_vm(SAVED_CALLBACKS);
    let mut session = code.simulation();
    assert!(
        !json!(source.export_save().unwrap())
            .to_string()
            .contains("origin")
    );
    assert!(
        !json!(session.export_save().unwrap())
            .to_string()
            .contains("origin")
    );
    source.call("app.chain.seed", vec![]).unwrap();
    session
        .step::<true>(&["app.chain::seed".into()], vec![], meter())
        .unwrap()
        .unwrap();
    let mut from_source = json!(source.export_save().unwrap());
    let mut from_vm = json!(session.export_save().unwrap());
    remove_origin(&mut from_source);
    remove_origin(&mut from_vm);
    source.call("app.chain.reset", vec![]).unwrap();
    session
        .step::<true>(&["app.chain::reset".into()], vec![], meter())
        .unwrap()
        .unwrap();
    assert!(
        source
            .import_save(&serde_json::from_value(from_vm.clone()).unwrap())
            .unwrap_err()
            .contains("来源")
    );
    assert!(
        session
            .import_save(&serde_json::from_value(from_source.clone()).unwrap())
            .unwrap_err()
            .contains("来源")
    );
    assert!(
        source
            .import_save(&serde_json::from_value(from_source).unwrap())
            .unwrap()
            .warnings
            .is_empty()
    );
    assert!(
        session
            .import_save(&serde_json::from_value(from_vm).unwrap())
            .unwrap()
            .warnings
            .is_empty()
    );
    session
        .step::<true>(&["app.chain::use_it".into()], vec![], meter())
        .unwrap()
        .unwrap();
    source.call("app.chain.use_it", vec![]).unwrap();
    assert_eq!(session.resources()["app.chain::result"], 22);
    assert_eq!(source.resource("result"), Some(&faux::code::Value::Int(22)));
}

#[test]
fn closure_origin_specialization_and_environment_are_checked_before_restore() {
    let (mut source, code) = source_and_vm(SAVED_CALLBACKS);
    source.call("app.chain.seed", vec![]).unwrap();
    let mut session = code.simulation();
    session
        .step::<true>(&["app.chain::seed".into()], vec![], meter())
        .unwrap()
        .unwrap();
    let from_source = json!(source.export_save().unwrap());
    let from_vm = json!(session.export_save().unwrap());

    // 目标节点、签名和捕获布局未变，只有其调用的函数体变了。
    let (mut newer, other) = source_and_vm(&SAVED_CALLBACKS.replace("x+1", "x+2"));
    let mut second = other.simulation();
    for saved in [&from_source, &from_vm] {
        let a = serde_json::from_value(saved.clone()).unwrap();
        let b = serde_json::from_value(saved.clone()).unwrap();
        assert!(newer.import_save(&a).unwrap_err().contains("版本"));
        assert!(second.import_save(&b).unwrap_err().contains("版本"));
    }
    source.call("app.chain.reset", vec![]).unwrap();
    session
        .step::<true>(&["app.chain::reset".into()], vec![], meter())
        .unwrap()
        .unwrap();
    let old_source = source.export_save().unwrap();
    let old_vm = session.export_save().unwrap();
    let mut reject = |n: usize, saved: Value| {
        let a = serde_json::from_value(saved.clone()).unwrap();
        let b = serde_json::from_value(saved).unwrap();
        assert!(source.import_save(&a).is_err(), "source accepted {n}");
        assert!(session.import_save(&b).is_err(), "vm accepted {n}");
        assert_eq!(old_source, source.export_save().unwrap());
        assert_eq!(old_vm, session.export_save().unwrap());
    };
    for n in 0..8 {
        let mut saved = from_source.clone();
        let items = callback_items(&mut saved);
        let f = &mut items[0][1]["Function"];
        match n {
            0 => f["target"]["derived"]["owner"]["pkg"] = json!("chain"),
            1 => f["captures"][1] = json!({"Bool":true}),
            2 => f["captures"] = json!([]),
            3 => f["captures"][0]["Function"]["origin"] = json!("different"),
            4 => items[1][1]["Function"]["types"][0][0] = json!("M"),
            5 => items[1][1]["Function"]["types"][0][1]["const"]["v"] = json!(4),
            6 => items[1][1]["Function"]["types"] = json!([]),
            _ => {
                f["captures"][0]["Function"]["captures"][0]["Function"]["captures"] =
                    json!([{"Int":"2"}])
            }
        }
        reject(n, saved);
    }
    for n in 8..16 {
        let mut saved = from_vm.clone();
        let items = callback_items(&mut saved);
        let f = &mut items[0][1]["Variant"];
        let env = &mut f["args"][0]["Array"]["items"];
        match n {
            8 => env[0][1]["Record"]["name"] = json!("other"),
            9 => env[0][1]["Record"]["fields"][0][0] = json!("capture10"),
            10 => env[0][1]["Record"]["fields"][1][1] = json!({"Bool":false}),
            11 => *env = json!([]),
            12 => *env = json!([env[0], env[0]]),
            13 => f["variant"] = json!("app.chain::other"),
            14 => f["enum_name"] = json!("$fn:{}"),
            _ => items[1][1]["Variant"]["args"][0]["Record"]["fields"]
                .as_array_mut()
                .unwrap()
                .push(json!(["extra",{"Int":"2"}])),
        }
        reject(n, saved);
    }
}

#[test]
fn delayed_closure_restoration_requires_matching_program_in_both_directions() {
    let files = format!(
        "{SAVED_CALLBACKS}\naction delayed(f:escaping fn(i32)->i32) {{ result=f(7) }}
        fn queue() {{ schedule(delayed(wrap(bump::<3>(2),4)),frames:1) }}"
    );
    let (mut source, code) = source_and_vm(&files);
    source.call("app.chain.queue", vec![]).unwrap();
    let mut session = code.simulation();
    session
        .step::<true>(&["app.chain::queue".into()], vec![], meter())
        .unwrap()
        .unwrap();
    let mut from_source: SaveData =
        serde_json::from_value(json!(source.export_save().unwrap())).unwrap();
    let from_vm = session.export_save().unwrap();
    assert_eq!(from_source.timers.len(), 1);
    assert_eq!(from_vm.timers.len(), 1);
    let (mut revised, other) = source_and_vm(&files.replace("n+bias+N", "n*bias+N"));
    let mut changed = other.simulation();
    for saved in [&from_source, &from_vm] {
        let a = serde_json::from_value(json!(saved)).unwrap();
        assert!(revised.import_save(&a).is_err());
        assert!(changed.import_save(saved).is_err());
        assert!(revised.export_save().unwrap().timers.is_empty());
        assert!(changed.export_save().unwrap().timers.is_empty());
    }
    assert!(
        session
            .import_save(&from_source)
            .unwrap()
            .warnings
            .is_empty()
    );
    let saved = serde_json::from_value(json!(from_vm)).unwrap();
    assert!(source.import_save(&saved).unwrap().warnings.is_empty());
    let EncodedValue::Function { captures, .. } = &mut from_source.timers[0].args[0] else {
        panic!()
    };
    captures.clear();
    let invalid = serde_json::from_value(json!(from_source)).unwrap();
    assert!(source.import_save(&invalid).is_err());
    assert!(session.import_save(&from_source).is_err());
    for _ in 0..2 {
        assert!(source.step(vec![]), "{:?}", source.fault());
        session.step::<true>(&[], vec![], meter()).unwrap().unwrap();
    }
    assert_eq!(source.resource("result"), Some(&faux::code::Value::Int(16)));
    assert_eq!(session.resources()["app.chain::result"], 16);
}

#[test]
fn v1_higher_order_callbacks_keep_their_distinct_parameter_contracts() {
    let (mut source, code) = source_and_vm(
        r#"module service : sim
fn instant(callback:fn()->i32)->i32 { callback() }
fn deferred(callback:escaping fn()->i32)->i32 { let copy=callback; copy()+1 }
var immediate:[escaping fn(fn()->i32)->i32] = []
var retained:[escaping fn(escaping fn()->i32)->i32] = []
var result:i32=0
fn seed(){ immediate.push(instant); retained.push(deferred) }
fn run(){
    let now=immediate[0]
    let later=retained[0]
    let bias=42
    let cb=fn(){bias}
    result=now(cb)+later(cb)
}
"#,
    );
    source.call("service.seed", vec![]).unwrap();
    let mut vm = code.simulation();
    vm.step::<true>(&["service::seed".into()], vec![], meter())
        .unwrap()
        .unwrap();
    let from_source: SaveData =
        serde_json::from_value(json!(source.export_save().unwrap())).unwrap();
    let from_vm = vm.export_save().unwrap();
    let read = |saved: &SaveData, name: &str| {
        let value = &saved
            .resources
            .iter()
            .find(|r| r.name == name)
            .unwrap()
            .value;
        let EncodedValue::Array { items, .. } = value else {
            panic!()
        };
        items[0].1.clone()
    };
    // v1 本来把两者的嵌套逃逸标记都写为 true。旧名字只供读档定位，
    // 目标仍须在接收端声明的精确签名中。
    let name = |value: EncodedValue| {
        let EncodedValue::Variant { enum_name, .. } = value else {
            panic!()
        };
        enum_name
    };
    let immediate = name(read(&from_vm, "service.immediate"));
    let retained = name(read(&from_vm, "service.retained"));
    assert_eq!(immediate, retained);
    assert_eq!(immediate.matches("\"escaping\":true").count(), 2);
    assert!(
        source
            .import_save(&serde_json::from_value(json!(from_vm)).unwrap())
            .unwrap()
            .warnings
            .is_empty()
    );
    assert!(vm.import_save(&from_source).unwrap().warnings.is_empty());
    let before_source = source.export_save().unwrap();
    let before_vm = vm.export_save().unwrap();
    for saved in [from_source, from_vm] {
        for (root, other) in [
            ("service.immediate", "service.retained"),
            ("service.retained", "service.immediate"),
        ] {
            let mut wrong = saved.clone();
            let value = &mut wrong
                .resources
                .iter_mut()
                .find(|r| r.name == root)
                .unwrap()
                .value;
            let EncodedValue::Array { items, .. } = value else {
                panic!()
            };
            items[0].1 = read(&saved, other);
            assert!(
                source
                    .import_save(&serde_json::from_value(json!(wrong)).unwrap())
                    .is_err()
            );
            assert!(vm.import_save(&wrong).is_err());
            assert_eq!(source.export_save().unwrap(), before_source);
            assert_eq!(vm.export_save().unwrap(), before_vm);
        }
    }
    source.call("service.run", vec![]).unwrap();
    vm.step::<true>(&["service::run".into()], vec![], meter())
        .unwrap()
        .unwrap();
    assert_eq!(source.resource("result"), Some(&faux::code::Value::Int(85)));
    assert_eq!(vm.resources()["service::result"], 85);
}
