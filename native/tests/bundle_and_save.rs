//! 波次 2B 综合集成测试：
//! 1. 遗漏语言特性三端一致（`exec::reference` / `vm::Simulation` / `native::AotModule`）：
//!    `while` / `while let`、`e with { ... }`（含跨模块 `extend` 字段保留）、
//!    `Set<i32>` / `Set<Id<R>>`、`Map` / `OrderedMap`（`has`/`remove`/`len`）、标量 `match`；
//! 2. 一档 `faux::run::Session` ↔ 二档 `AotSession` 真实磁盘存档双向互通：
//!    含实体 `BirthKey`（销毁不复用）、组件、资源全类型（`i32`/`fix`/`f32`/`Text`/`Id`/`Map`/`OrderedMap`/`Set`/`Array`/`Record`/`Variant`/`Optional`/纯无参 `$tag` 枚举）、
//!    定时器、帧内早拍快照与故障回滚不落盘；
//! 3. AOT 预编译制品包导出、安全篡改拒绝、零 `clang` 直载与 `shell/wgpu/examples/voxel` 多帧 `HostRequest` 逐位一致。

#[path = "../../compiler/tests/support/mod.rs"]
mod support;

use faux::{SourceFile, build, run::Session as Tier1Session};
use faux_exec::{
    abi::{Fields, Layout},
    model::{Place, Root},
    reference::{Event, FrameMeter, Session as Oracle},
};
use faux_native::{
    aot::{AotModule, infer_domains},
    bundle::{BUNDLE_ABI_VERSION, BUNDLE_MANIFEST_FILE, BundleMeta, BundleMode},
};
use faux_pipeline::{LoadOptions, Script, load_modules, load_modules_with_options};
use faux_runtime::{RuntimeIds, Value as RtValue};
use faux_vm::{ExternHandler, save::SaveMeta};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Instant,
};

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let seq = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "faux-native-bundle-save-{tag}-{}-{seq}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn default_meter() -> FrameMeter {
    FrameMeter {
        budget: 2_000_000,
        fuel: 2_000_000,
    }
}

fn std_sources() -> Vec<SourceFile> {
    vec![
        support::runner(),
        SourceFile {
            path: "std/core.fox".into(),
            text: include_str!("../../std/core.fox").into(),
            is_mod: false,
        },
        SourceFile {
            path: "std/shell.fox".into(),
            text: support::fixture("std/shell.fox"),
            is_mod: false,
        },
    ]
}

fn default_script(frames: u64, call: Option<&str>) -> Script {
    let mut obj = json!({
        "frames": frames,
        "budget": 2_000_000,
        "fuel": 2_000_000,
    });
    if let Some(entry) = call {
        obj["call"] = json!(entry);
    }
    serde_json::from_value(obj).unwrap()
}

fn oracle_resources(oracle: &mut Oracle<'_>, program: &faux_exec::ir::Program) -> BTreeMap<String, Value> {
    let mut out = BTreeMap::new();
    for name in program.config.resources.keys() {
        if name.starts_with("$literal:") {
            continue;
        }
        let val = oracle
            .world
            .read(&Place {
                root: Root::Resource(name.clone()),
                path: vec![],
            })
            .unwrap();
        out.insert(name.clone(), val);
    }
    out
}

fn vm_resources(sim: &faux_vm::Simulation<'_>) -> BTreeMap<String, Value> {
    sim.resources()
        .into_iter()
        .filter(|(name, _)| !name.starts_with("$literal:"))
        .collect()
}

fn aot_resources(session: &faux_native::aot::AotSession<'_>) -> BTreeMap<String, Value> {
    session
        .snapshot()
        .resources
        .into_iter()
        .filter(|(name, _)| !name.starts_with("$literal:"))
        .collect()
}

/// 标准化 `.fauxsave.json` 中的内部 `gen` 与数组元素 `tag` 编号（一档与二档允许内部代数号不同），
/// 保留所有业务语义字段：`version`/`frame`/`born`/`installs`/`resources`/`entities`/`timers`/`dropped_tasks`。
fn normalize_save_json(mut value: Value) -> Value {
    fn walk(v: &mut Value) {
        match v {
            Value::Object(map) => {
                // 标准化 Array { gen, items: [[tag, elem], ...] } -> 忽略 gen 与 tag
                if let Some(Value::Array(items)) = map.get_mut("Array").and_then(|a| a.get_mut("items")) {
                    for pair in items.iter_mut() {
                        if let Value::Array(arr) = pair
                            && arr.len() == 2
                        {
                            arr[0] = json!(0);
                            walk(&mut arr[1]);
                        }
                    }
                    if let Some(a) = map.get_mut("Array").and_then(Value::as_object_mut) {
                        a.insert("gen".into(), json!(0));
                    }
                    return;
                }
                if let Some(m) = map.get_mut("Map").and_then(Value::as_object_mut) {
                    m.insert("gen".into(), json!(0));
                    if let Some(Value::Array(entries)) = m.get_mut("entries") {
                        for entry in entries.iter_mut() {
                            walk(entry);
                        }
                        entries.sort_by_key(|e| serde_json::to_string(e).unwrap());
                    }
                    return;
                }
                if let Some(s) = map.get_mut("Set").and_then(Value::as_object_mut) {
                    s.insert("gen".into(), json!(0));
                    if let Some(Value::Array(items)) = s.get_mut("items") {
                        for item in items.iter_mut() {
                            walk(item);
                        }
                        items.sort_by_key(|i| serde_json::to_string(i).unwrap());
                    }
                    return;
                }
                if let Some(r) = map.get_mut("Record").and_then(Value::as_object_mut) {
                    if let Some(Value::Array(fields)) = r.get_mut("fields") {
                        for field in fields.iter_mut() {
                            walk(field);
                        }
                        fields.sort_by_key(|f| f[0].as_str().unwrap_or("").to_owned());
                    }
                    return;
                }
                for child in map.values_mut() {
                    walk(child);
                }
            }
            Value::Array(items) => {
                for item in items.iter_mut() {
                    walk(item);
                }
            }
            _ => {}
        }
    }
    if let Some(obj) = value.as_object_mut() {
        obj.insert("tags".into(), json!(0));
    }
    walk(&mut value);
    value
}

// ============================================================================
// 1. 遗漏语言特性三端一致：Oracle / VM / AOT（含跨模块 extend 模组）
// ============================================================================

// 同一个程序体分别由普通入口和兼容的系统入口执行。
fn language_program(module: &str, imports: &str, entry: &str) -> SourceFile {
    let definitions = r#"
struct Item {
    name: Text = ""
}
registry Stock: Item
define Stock.apple = Item { name: "Apple" }
define Stock.pear = Item { name: "Pear" }

struct Point {
    x: i32 = 1
    y: i32 = 2
    note: i32? = none
}

enum Mode {
    Idle
    Busy
}

struct StateState {
    while_sum: i32 = 0
    while_let_sum: i32 = 0
    while_combo: i32 = 0
    pt: Point
    pt_copy: Point
    nums: Set<i32>
    items: Set<Id<Stock>>
    scores: Map<i32, i32>
    ordered: OrderedMap<Id<Stock>, i32>
    set_insert_first: bool = false
    set_insert_dup: bool = false
    set_has_num: bool = false
    set_remove_ok: bool = false
    set_remove_miss: bool = false
    set_num_len: i32 = 0
    local_set_len: i32 = 0
    set_item_has: bool = false
    set_item_len: i32 = 0
    map_has_yes: bool = false
    map_has_no: bool = false
    map_removed: i32 = 0
    map_len: i32 = 0
    omap_has_before: bool = false
    omap_removed: i32 = 0
    omap_has_after: bool = false
    omap_len: i32 = 0
    match_i32: i32 = 0
    match_text: i32 = 0
    match_bool: i32 = 0
    match_f32: i32 = 0
    match_enum: i32 = 0
}; var state: StateState = default

fn bump(p: Point) -> Point {
    p with { x: 10, note: 7 }
}

fn classify_i32(x: i32) -> i32 {
    match x {
        0 => 100
        1 => 200
        _ => x + 1
    }
}

fn classify_text(s: Text) -> i32 {
    match s {
        "hit" => 10
        "miss" => 20
        _ => 30
    }
}

fn classify_bool(b: bool) -> i32 {
    match b {
        true => 7
        false => 8
    }
}

fn classify_f32(v: f32) -> i32 {
    match v {
        0.5 => 50
        1.5 => 150
        _ => 999
    }
}

fn classify_mode(m: Mode) -> i32 {
    match m {
        Mode.Idle => { return 11 }
        Mode.Busy => 22
    }
}

"#;
    let body = r#" {
    // while & while let & 组合条件
    var n = 5
    var s = 0
    while n > 0 {
        s += n
        n -= 1
    }
    state.while_sum = s

    var arr = [10, 20, 30]
    var drained = 0
    while let x = arr.pop() {
        drained += x
    }
    state.while_let_sum = drained

    var arr2 = [1, 2, 3, 4]
    var limit = 2
    var combo = 0
    while limit > 0, let x = arr2.pop() {
        combo += x
        limit -= 1
    }
    state.while_combo = combo

    // e with { ... } 含跨模块 extend 字段保留
    state.pt.y = 4
    state.pt = bump(state.pt)
    state.pt_copy = state.pt with {}

    // Set<i32> & Set<Id<Stock>>
    state.set_insert_first = state.nums.insert(10)
    state.set_insert_dup = state.nums.insert(10)
    let _ = state.nums.insert(20)
    state.set_has_num = state.nums.has(20)
    state.set_remove_ok = state.nums.remove(10)
    state.set_remove_miss = state.nums.remove(999)
    state.set_num_len = state.nums.len()

    var local_set: Set<i32> = Set()
    let _ = local_set.insert(1)
    let _ = local_set.insert(2)
    let _ = local_set.insert(3)
    let _ = local_set.remove(2)
    state.local_set_len = local_set.len()

    let _ = state.items.insert(Stock.apple)
    let _ = state.items.insert(Stock.pear)
    let _ = state.items.remove(Stock.apple)
    state.set_item_has = state.items.has(Stock.pear)
    state.set_item_len = state.items.len()

    // Map & OrderedMap
    state.scores[1] = 100
    state.scores[2] = 200
    state.scores[3] = 300
    state.map_has_yes = state.scores.has(1)
    state.map_has_no = state.scores.has(9)
    if let v = state.scores.remove(2) {
        state.map_removed = v
    }
    state.map_len = state.scores.len()

    state.ordered[Stock.apple] = 42
    state.ordered[Stock.pear] = 84
    state.omap_has_before = state.ordered.has(Stock.apple)
    if let v = state.ordered.remove(Stock.apple) {
        state.omap_removed = v
    }
    state.omap_has_after = state.ordered.has(Stock.apple)
    state.omap_len = state.ordered.len()

    // 标量 match（i32 / Text / bool / f32）与早返回 enum match
    state.match_i32 = classify_i32(0) + classify_i32(1) + classify_i32(5)
    state.match_text = classify_text("hit") + classify_text("miss") + classify_text("other")
    state.match_bool = classify_bool(true) + classify_bool(false)
    state.match_f32 = classify_f32(0.5) + classify_f32(1.5) + classify_f32(2.0)
    state.match_enum = classify_mode(Mode.Idle) + classify_mode(Mode.Busy)
}
"#;

    SourceFile {
        path: format!("{module}.fox"),
        text: format!("module {module} : sim{imports}{definitions}{entry}{body}"),
        is_mod: false,
    }
}

fn extend_point(module: &str) -> SourceFile {
    SourceFile {
        path: "addon.fox".into(),
        text: format!("module addon : sim\nuse {module}.*\nextend Point {{ z:i32=99 }}"),
        is_mod: true,
    }
}

#[test]
fn ordinary_root_and_reopened_bundle_match_reference_and_vm() {
    let mut files = faux::library::complete(vec![language_program("inventory", "", "fn run()")]);
    let hosts = files.len();
    assert_eq!(
        files.iter().map(|s| s.path.as_str()).collect::<Vec<_>>(),
        ["std/core.fox", "inventory.fox"]
    );
    files.push(extend_point("inventory"));
    let loaded = faux_pipeline::load_program(
        faux::emit_artifacts(&files).unwrap(),
        hosts,
        Default::default(),
        None,
        &Default::default(),
    )
    .unwrap();
    assert!(loaded.systems().is_empty() && loaded.views().is_empty());
    let program = &loaded.program;
    let entry = "inventory::run";
    let mut oracle = Oracle::new(program).unwrap();
    oracle
        .root(entry, 0, false, default_meter())
        .unwrap()
        .unwrap();
    let expected = oracle_resources(&mut oracle, program);
    assert_eq!(expected["inventory::state"]["pt_copy"]["z"], 99);
    assert_eq!(expected["inventory::state"]["match_enum"], 33);
    let code = faux_vm::compile(program).unwrap();
    let mut vm = code.simulation();
    vm.root::<true>(entry, default_meter()).unwrap().unwrap();
    assert_eq!(vm_resources(&vm), expected);

    let cache = TempDir::new("ordinary");
    let module = AotModule::compile_program(program, &[entry.into()], &[], cache.path()).unwrap();
    let dir = TempDir::new("ordinary-bundle");
    module
        .export_bundle(dir.path(), &BundleMeta::default())
        .unwrap();
    let (reopened, _) = AotModule::load_bundle(dir.path()).unwrap();
    for app in [&module, &reopened] {
        assert!(app.bytecode_entries().is_empty());
        let mut session = app.session(None).unwrap();
        session.root(entry, default_meter()).unwrap().unwrap();
        assert_eq!(aot_resources(&session), expected);
    }
}

#[test]
fn lang_features_three_way_consistency() {
    let mut base_sources = std_sources();
    base_sources.push(language_program("game", "; use std.game.*\nphase tick", "system run in tick"));
    let mut mod_sources = base_sources.clone();
    mod_sources.push(extend_point("game"));

    let script = default_script(1, None);
    let base_artifacts = faux::emit_artifacts(&base_sources).unwrap();
    let mod_artifacts = faux::emit_artifacts(&mod_sources).unwrap();

    // 1) 无模组：Oracle vs VM vs Full AOT
    let loaded_base = load_modules(base_artifacts.clone(), base_sources.len(), &script).unwrap();
    let systems_base = loaded_base.systems().to_vec();
    let mut oracle = Oracle::new(&loaded_base.program).unwrap();
    oracle.step(&systems_base, vec![], default_meter()).unwrap().unwrap();
    let expected_base = oracle_resources(&mut oracle, &loaded_base.program);

    let vm_code = faux_vm::compile(&loaded_base.program).unwrap();
    let mut vm_sim = vm_code.simulation();
    vm_sim.step::<true>(&systems_base, vec![], default_meter()).unwrap().unwrap();
    let actual_vm_base = vm_resources(&vm_sim);
    assert_eq!(actual_vm_base, expected_base, "无模组：VM 与 Oracle 结果不一致");

    let cache = TempDir::new("lang-base");
    let aot_base = AotModule::compile_program(&loaded_base.program, &systems_base, &[], cache.path()).unwrap();
    let mut aot_sess = aot_base.session(None).unwrap();
    aot_sess.step(&systems_base, vec![], default_meter()).unwrap().unwrap();
    let actual_aot_base = aot_resources(&aot_sess);
    assert_eq!(actual_aot_base, expected_base, "无模组：AOT 与 Oracle 结果不一致");

    // 2) 带跨模块 extend 模组：Oracle vs VM vs Base AOT + Mod VM（compile_with_mods）
    let baseline = load_modules(base_artifacts, base_sources.len(), &script).unwrap();
    let mut current = load_modules(mod_artifacts, base_sources.len(), &script).unwrap();
    let systems_mod = current.systems().to_vec();

    let mut oracle_mod = Oracle::new(&current.program).unwrap();
    oracle_mod.step(&systems_mod, vec![], default_meter()).unwrap().unwrap();
    let expected_mod = oracle_resources(&mut oracle_mod, &current.program);
    assert_eq!(
        expected_mod["game::state"]["pt"],
        json!({ "x": 10, "y": 4, "note": { "some": 7 }, "z": 99 })
    );
    assert_eq!(expected_mod["game::state"]["pt_copy"], expected_mod["game::state"]["pt"]);
    assert_eq!(expected_mod["game::state"]["while_sum"], json!(15));
    assert_eq!(expected_mod["game::state"]["while_let_sum"], json!(60));
    assert_eq!(expected_mod["game::state"]["while_combo"], json!(7));
    assert_eq!(expected_mod["game::state"]["set_num_len"], json!(1));
    assert_eq!(expected_mod["game::state"]["local_set_len"], json!(2));
    assert_eq!(expected_mod["game::state"]["set_item_len"], json!(1));
    assert_eq!(expected_mod["game::state"]["map_removed"], json!(200));
    assert_eq!(expected_mod["game::state"]["map_len"], json!(2));
    assert_eq!(expected_mod["game::state"]["omap_removed"], json!(42));
    assert_eq!(expected_mod["game::state"]["omap_len"], json!(1));
    assert_eq!(expected_mod["game::state"]["match_i32"], json!(306));
    assert_eq!(expected_mod["game::state"]["match_text"], json!(60));
    assert_eq!(expected_mod["game::state"]["match_bool"], json!(15));
    assert_eq!(expected_mod["game::state"]["match_f32"], json!(1199));
    assert_eq!(expected_mod["game::state"]["match_enum"], json!(33));

    let vm_mod_code = faux_vm::compile(&current.program).unwrap();
    let mut vm_mod_sim = vm_mod_code.simulation();
    vm_mod_sim.step::<true>(&systems_mod, vec![], default_meter()).unwrap().unwrap();
    assert_eq!(
        vm_resources(&vm_mod_sim),
        expected_mod,
        "带 extend 模组：VM 与 Oracle 结果不一致"
    );

    let cache_mod = TempDir::new("lang-mod");
    let domains = infer_domains(&current);
    let (aot_mod, _audit) = AotModule::compile_with_mods(
        &baseline,
        &mut current,
        None,
        &domains,
        cache_mod.path(),
    )
    .unwrap();
    let mut aot_mod_sess = aot_mod.session(None).unwrap();
    aot_mod_sess.step(&systems_mod, vec![], default_meter()).unwrap().unwrap();
    assert_eq!(
        aot_resources(&aot_mod_sess),
        expected_mod,
        "带 extend 模组：AOT 与 Oracle 结果不一致"
    );

    // 解释器执行的部分用优化过的字节码，经制品包装载回来仍是。
    let interpreted = aot_mod.interpreted_entries();
    assert!(interpreted["game::bump"], "模组改过的函数没有优化：{interpreted:?}");
    let bundle = TempDir::new("lang-mod-bundle");
    aot_mod.export_bundle(bundle.path(), &BundleMeta::default()).unwrap();
    let (reloaded, _) = AotModule::load_bundle(bundle.path()).unwrap();
    assert_eq!(reloaded.interpreted_entries(), interpreted);
    let mut session = reloaded.session(None).unwrap();
    session.step(&systems_mod, vec![], default_meter()).unwrap().unwrap();
    assert_eq!(aot_resources(&session), expected_mod, "装载回来的制品包与 Oracle 结果不一致");
}

// ============================================================================
// 2. 一档 faux::run::Session ↔ 二档 AotSession 真实磁盘存档双向互通
// ============================================================================

#[test]
fn tier1_and_aot_bidirectional_disk_save() {
    let source = r#"
module game : sim; use std.game.*
use std.shell
use std.shell.{SaveSlot, SaveTicket, snapshot}

phase tick

struct ItemDef {
    label: Text = ""
}
registry Item: ItemDef
define Item.sword = ItemDef { label: "Sword" }
define Item.potion = ItemDef { label: "Potion" }

struct Stats {
    hp: i32 = 10
    ratio: fix = 1.5
    speed: f32 = 2.25
    title: Text = "hero"
}

enum Season {
    Spring
    Summer
    Autumn
    Winter
}

enum Payload {
    Empty
    Hit(dmg: i32)
}

struct Unit {
    name: Text
    hp: i32
    item: Id<Item>
    season: Season
    payload: Payload
}; impl Component for Unit {}

struct WorldStateState {
    step_no: i32 = 0
    score: i32 = 0
    bonus: i32 = 0
    ratio: fix = 0.0
    speed: f32 = 0.0
    note: Text = ""
    featured: Id<Item>? = none
    stats: Stats
    season: Season? = none
    payload: Payload? = none
    maybe_id: i32? = none
    history: [i32]
    scores: Map<i32, i32>
    stock: OrderedMap<Id<Item>, i32>
    tags: Set<i32>
    do_fault: bool = false
    bad_ticket: bool = false
}; var world_state: WorldStateState = default

action delayed_bonus(amount: i32) {
    world_state.bonus += amount
    world_state.history.push(amount)
}

fn setup() {
    let e1 = spawn(Unit { name: "alpha", hp: 10, item: Item.sword, season: Season.Spring, payload: Payload.Empty })
    let e2 = spawn(Unit { name: "beta", hp: 20, item: Item.potion, season: Season.Summer, payload: Payload.Hit(5) })
    let e3 = spawn(Unit { name: "gamma", hp: 30, item: Item.sword, season: Season.Autumn, payload: Payload.Hit(9) })
    // 销毁中间的 e2，验证 BirthKey=2 不会在后续 spawn 中被复用
    destroy(e2)
    let _ = e1
    let _ = e3
    world_state.ratio = 3.25
    world_state.speed = 1.75
    world_state.note = "init"
    world_state.featured = Item.potion
    world_state.stats = Stats { hp: 42, ratio: 2.5, speed: 0.5, title: "knight" }
    world_state.season = Season.Winter
    world_state.payload = Payload.Hit(77)
    world_state.maybe_id = 123
    world_state.history.push(1)
    world_state.scores[10] = 100
    world_state.stock[Item.sword] = 3
    world_state.stock[Item.potion] = 5
    let _ = world_state.tags.insert(7)
    let _ = world_state.tags.insert(9)
}

system advance in tick {
    world_state.step_no += 1
    let n = world_state.step_no

    // 第 1 步（第 0 帧）：排程 2 帧后触发的定时奖励，测试早拍快照语义
    if n == 1 {
        schedule(delayed_bonus(50), frames: 2)
        world_state.score = 10
        let snap = snapshot()
        let slot = SaveSlot.custom("early_snap")
        with ticket = shell.save_ticket(slot) {
            world_state.score = 99
            shell.write_save(move ticket, slot, snap)
        }
    } else if n == 2 {
        // 第 2 步（第 1 帧）：再 spawn 一个新实体（BirthKey 必须为 4 而非被销毁的 2），并写常规存档
        let _ = spawn(Unit { name: "delta", hp: 40, item: Item.potion, season: Season.Winter, payload: Payload.Hit(12) })
        world_state.scores[20] = 200
        world_state.note = "frame1"
        if world_state.bad_ticket {
            let slot_a = SaveSlot.custom("ticket_a")
            let slot_b = SaveSlot.custom("ticket_b")
            with ticket = shell.save_ticket(slot_a) {
                shell.write_save(move ticket, slot_b, snapshot())
            }
        } else {
            let slot = SaveSlot.custom("mid_slot")
            with ticket = shell.save_ticket(slot) {
                shell.write_save(move ticket, slot, snapshot())
            }
        }
    } else {
        world_state.score += n
        if world_state.do_fault {
            let slot = SaveSlot.custom("fault_slot")
            with ticket = shell.save_ticket(slot) {
                shell.write_save(move ticket, slot, snapshot())
            }
            let zero = 0
            world_state.score = 100 / zero
        }
    }
}
"#;

    let mut sources = std_sources();
    sources.push(SourceFile {
        path: "game.fox".into(),
        text: source.into(),
        is_mod: false,
    });

    // 构建一档会话辅助函数
    let new_tier1 = || {
        let built = build(&sources).unwrap_or_else(|errs| panic!("一档编译失败：{}", errs.join("\n")));
        Tier1Session::new(built.code, &[]).unwrap()
    };

    // 构建二档 AOT 模块
    let script = default_script(6, Some("game.setup"));
    let artifacts = faux::emit_artifacts(&sources).unwrap();
    let loaded = load_modules(artifacts, sources.len(), &script).unwrap();
    let systems = loaded.systems().to_vec();
    let mut roots = systems.clone();
    roots.push("game::setup".into());
    let cache = TempDir::new("save-aot");
    let module = AotModule::compile_program(&loaded.program, &roots, &[], cache.path()).unwrap();
    let save_meta = SaveMeta {
        mods: vec![],
        unit_enums: loaded.unit_enums(),
    };

    let save_dir = TempDir::new("save-interop");

    // ---- 方向 A：一档写盘 -> 二档 AotSession 读盘 -> 同步推进多帧逐值核对 ----
    let mut t1 = new_tier1();
    t1.set_save_dir(Some(save_dir.path().to_path_buf()));
    t1.call("game.setup", vec![]).unwrap();
    assert!(t1.step(vec![])); // 帧 0：排程 delayed_bonus(50) after 2，早拍 early_snap
    assert!(t1.step(vec![])); // 帧 1：spawn delta (BirthKey=4)，写 mid_slot

    // 一档主动保存第 2 帧前状态到磁盘
    let t1_disk_path = t1.save_slot_to_disk("from_t1").unwrap();
    assert!(t1_disk_path.exists());

    // 二档 AotSession 从磁盘读入一档存档
    let mut aot_from_t1 = module.session(None).unwrap();
    aot_from_t1.set_save_dir(Some(save_dir.path().to_path_buf()));
    aot_from_t1.set_save_meta(save_meta.clone());
    let report = aot_from_t1.load_slot_from_disk("from_t1").unwrap();
    assert_eq!(report.frame, 2);
    assert!(report.warnings.is_empty(), "不应产生告警：{:?}", report.warnings);
    assert_eq!(aot_from_t1.frame(), t1.frame());

    // 读档后继续同步推进 3 帧（第 2 帧将触发恢复的定时器 delayed_bonus(50)！）
    for _ in 0..3 {
        assert!(t1.step(vec![]));
        aot_from_t1.step(&systems, vec![], default_meter()).unwrap().unwrap();
        assert_eq!(aot_from_t1.frame(), t1.frame());
        let t1_json = normalize_save_json(serde_json::to_value(t1.export_save().unwrap()).unwrap());
        let aot_json = normalize_save_json(serde_json::to_value(aot_from_t1.export_save().unwrap()).unwrap());
        assert_eq!(aot_json, t1_json, "方向 A 第 {} 帧一档与 AOT 状态不一致", t1.frame());
    }
    // 确认定时器确实已触发（bonus == 50，history 含 50）且 BirthKey=2 未被复用（实体 ID 集合为 1,3,4）
    let final_save_a = aot_from_t1.export_save().unwrap();
    let entity_ids_a: Vec<u64> = final_save_a.entities.iter().map(|e| e.id).collect();
    assert_eq!(entity_ids_a, vec![1, 3, 4], "销毁的 BirthKey=2 绝不可复用");
    assert_eq!(aot_from_t1.snapshot().resources["game::world_state"]["bonus"], json!(50));

    // ---- 方向 B：二档 AotSession 推进 & 写盘（含早拍快照与故障回滚不落盘）-> 一档读盘并同步推进 ----
    let save_dir_b = TempDir::new("save-interop-b");
    let mut aot_src = module.session(None).unwrap();
    aot_src.set_save_dir(Some(save_dir_b.path().to_path_buf()));
    aot_src.set_save_meta(save_meta.clone());
    aot_src.root("game::setup", default_meter()).unwrap().unwrap();
    aot_src.step(&systems, vec![], default_meter()).unwrap().unwrap(); // 帧 0：早拍 early_snap（score=10）但帧末 score=99
    assert_eq!(aot_src.snapshot().resources["game::world_state"]["score"], json!(99));
    assert!(
        aot_src.log.iter().any(|l| l == "第 0 帧：已存档到「early_snap」"),
        "日志应记录第 0 帧写盘成功：{:?}",
        aot_src.log
    );

    // 验证早拍快照语义：用一档读入 AOT 帧内 write_save 落盘的 early_snap，score 必须是 10（而非 99），且携带定时器！
    let mut t1_early = new_tier1();
    t1_early.set_save_dir(Some(save_dir_b.path().to_path_buf()));
    let early_report = t1_early.load_slot_from_disk("early_snap").unwrap();
    assert_eq!(early_report.frame, 0);
    let early_save = t1_early.export_save().unwrap();
    assert_eq!(early_save.timers.len(), 1, "早拍快照应包含同帧排程的未到期定时器");
    let early_json = serde_json::to_value(&early_save).unwrap();
    let ws = early_json["resources"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["name"] == "game.world_state")
        .unwrap();
    let score_field = ws["value"]["Record"]["fields"]
        .as_array()
        .unwrap()
        .iter()
        .find(|pair| pair[0] == "score")
        .unwrap();
    assert_eq!(score_field[1], json!({ "Int": "10" }), "早拍快照必须保留拍摄时的 score=10");

    // 继续推进 AOT 到帧 1（spawn delta 并写 mid_slot），再把已提交状态落盘到 from_aot
    aot_src.step(&systems, vec![], default_meter()).unwrap().unwrap(); // 帧 1
    let aot_disk_path = aot_src.save_slot_to_disk("from_aot").unwrap();
    assert!(aot_disk_path.exists());

    // 验证故障帧内 write_save 回滚且绝不落盘：构造一份 do_fault=true 的存档并导入测试
    let mut fault_save = aot_src.export_save().unwrap();
    for res in &mut fault_save.resources {
        if res.name == "game.world_state"
            && let faux_vm::save::EncodedValue::Record { fields, .. } = &mut res.value
        {
            for (k, v) in fields.iter_mut() {
                if k == "do_fault" {
                    *v = faux_vm::save::EncodedValue::Bool(true);
                }
            }
        }
    }
    let mut aot_fault = module.session(None).unwrap();
    aot_fault.set_save_dir(Some(save_dir_b.path().to_path_buf()));
    aot_fault.set_save_meta(save_meta.clone());
    aot_fault.import_save(&fault_save).unwrap();
    let fault_res = aot_fault.step(&systems, vec![], default_meter()).unwrap();
    assert!(fault_res.is_err(), "除以零应当触发故障");
    assert_eq!(aot_fault.frame(), 2, "故障帧回滚后帧号不应递增");
    assert!(
        !save_dir_b.path().join("fault_slot.fauxsave.json").exists(),
        "故障帧回滚时 write_save 绝不可落盘"
    );

    // 验证一档读入 AOT 写出的 from_aot 存档并同步推进 3 帧
    let mut t1_from_aot = new_tier1();
    t1_from_aot.set_save_dir(Some(save_dir_b.path().to_path_buf()));
    let rep_b = t1_from_aot.load_slot_from_disk("from_aot").unwrap();
    assert_eq!(rep_b.frame, 2);
    assert!(rep_b.warnings.is_empty(), "一档读 AOT 存档不应有告警：{:?}", rep_b.warnings);

    for _ in 0..3 {
        assert!(t1_from_aot.step(vec![]));
        aot_src.step(&systems, vec![], default_meter()).unwrap().unwrap();
        assert_eq!(aot_src.frame(), t1_from_aot.frame());
        let t1_json = normalize_save_json(serde_json::to_value(t1_from_aot.export_save().unwrap()).unwrap());
        let aot_json = normalize_save_json(serde_json::to_value(aot_src.export_save().unwrap()).unwrap());
        assert_eq!(t1_json, aot_json, "方向 B 第 {} 帧一档与 AOT 状态不一致", aot_src.frame());
    }
    assert_eq!(aot_src.snapshot().resources["game::world_state"]["bonus"], json!(50));
}

// ============================================================================
// 3. AOT 预编译制品包导出、安全校验、零 clang 直载与 voxel 多帧 HostRequest 一致
// ============================================================================

fn wgpu_load_options() -> LoadOptions {
    let color = Layout::Record(Fields::from_iter(
        ["0", "1", "2", "3"].map(|lane| (lane.into(), "f64".into())),
    ));
    LoadOptions {
        extern_layouts: BTreeMap::from([("wgpu.gfx::Color".into(), color)]),
    }
}

fn make_rt_color_handler(ids: &RuntimeIds) -> ExternHandler {
    let lanes = [
        ids.fields.resolve("0").unwrap(),
        ids.fields.resolve("1").unwrap(),
        ids.fields.resolve("2").unwrap(),
        ids.fields.resolve("3").unwrap(),
    ];
    Arc::new(move |name: &str, args: &[RtValue]| match name {
        "wgpu.gfx::Color.rgb" => Some((|| {
            let [RtValue::Word(r), RtValue::Word(g), RtValue::Word(b)] = args else {
                return Err("Color.rgb 需要 3 个 f32 参数".into());
            };
            let vals = [
                f64::from(f32::from_bits(*r as u32)).to_bits(),
                f64::from(f32::from_bits(*g as u32)).to_bits(),
                f64::from(f32::from_bits(*b as u32)).to_bits(),
                1.0f64.to_bits(),
            ];
            Ok(RtValue::Record(
                lanes
                    .into_iter()
                    .zip(vals)
                    .map(|(id, bits)| (id, RtValue::Word(bits)))
                    .collect(),
            ))
        })()),
        "wgpu.gfx::Color.rgba" => Some((|| {
            let [
                RtValue::Word(r),
                RtValue::Word(g),
                RtValue::Word(b),
                RtValue::Word(a),
            ] = args
            else {
                return Err("Color.rgba 需要 4 个 f32 参数".into());
            };
            let vals = [
                f64::from(f32::from_bits(*r as u32)).to_bits(),
                f64::from(f32::from_bits(*g as u32)).to_bits(),
                f64::from(f32::from_bits(*b as u32)).to_bits(),
                f64::from(f32::from_bits(*a as u32)).to_bits(),
            ];
            Ok(RtValue::Record(
                lanes
                    .into_iter()
                    .zip(vals)
                    .map(|(id, bits)| (id, RtValue::Word(bits)))
                    .collect(),
            ))
        })()),
        "wgpu.gfx::Color.mix" => Some((|| {
            let [
                RtValue::Record(first),
                RtValue::Record(second),
                RtValue::Word(ratio),
            ] = args
            else {
                return Err("Color.mix 需要 (Color, Color, f32)".into());
            };
            let t = f64::from(f32::from_bits(*ratio as u32));
            let mut out = BTreeMap::new();
            for lane in lanes {
                let (RtValue::Word(a), RtValue::Word(b)) = (&first[&lane], &second[&lane]) else {
                    return Err("Color 字段必须是 f64".into());
                };
                let mixed = f64::from_bits(*a) + (f64::from_bits(*b) - f64::from_bits(*a)) * t;
                out.insert(lane, RtValue::Word(mixed.to_bits()));
            }
            Ok(RtValue::Record(out))
        })()),
        _ => None,
    })
}

fn copy_bundle_dir(src: &Path, dst: &Path) {
    fs::create_dir_all(dst).unwrap();
    for entry in fs::read_dir(src).unwrap() {
        let entry = entry.unwrap();
        fs::copy(entry.path(), dst.join(entry.file_name())).unwrap();
    }
}

#[test]
fn voxel_bundle_export_security_and_zero_clang_load() {
    let mut sources = std_sources();
    sources.push(SourceFile {
        path: "shell/wgpu/api/input.fox".into(),
        text: support::fixture("shell/wgpu/api/input.fox"),
        is_mod: false,
    });
    sources.push(SourceFile {
        path: "shell/wgpu/api/gfx.fox".into(),
        text: support::fixture("shell/wgpu/api/gfx.fox"),
        is_mod: false,
    });
    sources.push(SourceFile {
        path: "shell/wgpu/examples/voxel/world.fox".into(),
        text: support::fixture("shell/wgpu/examples/voxel/world.fox"),
        is_mod: false,
    });
    sources.push(SourceFile {
        path: "shell/wgpu/examples/voxel/view.fox".into(),
        text: support::fixture("shell/wgpu/examples/voxel/view.fox"),
        is_mod: false,
    });

    let script = default_script(4, Some("voxel.world.setup"));
    let artifacts = faux::emit_artifacts(&sources).unwrap();
    let loaded =
        load_modules_with_options(artifacts, sources.len(), &script, None, &wgpu_load_options()).unwrap();
    let systems = loaded.systems().to_vec();
    let views = loaded.views().to_vec();
    let call_entry = "voxel.world::setup".to_owned();
    let mut roots = systems.clone();
    roots.extend(views.iter().cloned());
    roots.push(call_entry.clone());

    let cache = TempDir::new("voxel-compile");
    let source_module =
        AotModule::compile_program(&loaded.program, &roots, &views, cache.path()).unwrap();
    assert_eq!(source_module.mode(), BundleMode::FullAot);

    let meta = BundleMeta {
        systems: systems.clone(),
        views: views.clone(),
        call_entry: Some(call_entry.clone()),
        mods: vec![],
        unit_enums: loaded.unit_enums(),
        fault_map: loaded.fault_map(),
    };

    // 1. 导出制品包并校验目录内容与精简体积（不含 ll / source）
    let bundle_dir = TempDir::new("voxel-bundle");
    let manifest_path = source_module.export_bundle(bundle_dir.path(), &meta).unwrap();
    assert_eq!(manifest_path, bundle_dir.path().join(BUNDLE_MANIFEST_FILE));
    let raw_manifest = fs::read_to_string(&manifest_path).unwrap();
    assert!(!raw_manifest.contains('\n'), "bundle.json 应为紧凑单行 JSON");
    let manifest_json: Value = serde_json::from_str(&raw_manifest).unwrap();
    let library_file = manifest_json["library_file"].as_str().unwrap();
    assert_eq!(library_file, format!("program-{}.{}", manifest_json["dylib_sha256"].as_str().unwrap(), std::env::consts::DLL_EXTENSION));
    assert!(bundle_dir.path().join(library_file).is_file(), "制品包动态库应存在");
    assert_eq!(manifest_json["image"]["ll"], json!(""), "Image.ll 必须已剥离");
    for lowering in manifest_json["image"]["hosted"].as_array().unwrap() {
        assert_eq!(lowering["source"], json!(""), "Lowering.source 必须已剥离");
    }

    // 2. 篡改安全校验（target_arch / dylib_sha256 / library_file 路径穿越 / format_version）
    {
        let bad_arch_dir = TempDir::new("voxel-bad-arch");
        copy_bundle_dir(bundle_dir.path(), bad_arch_dir.path());
        let mut bad = manifest_json.clone();
        bad["target_arch"] = json!("definitely_invalid_arch");
        fs::write(
            bad_arch_dir.path().join(BUNDLE_MANIFEST_FILE),
            serde_json::to_vec(&bad).unwrap(),
        )
        .unwrap();
        let err = AotModule::load_bundle(bad_arch_dir.path()).err().unwrap();
        assert!(err.contains("架构"), "篡改 target_arch 应报错：{err}");
    }
    {
        let bad_sha_dir = TempDir::new("voxel-bad-sha");
        copy_bundle_dir(bundle_dir.path(), bad_sha_dir.path());
        let mut bad = manifest_json.clone();
        bad["dylib_sha256"] = json!("0000000000000000000000000000000000000000000000000000000000000000");
        fs::write(
            bad_sha_dir.path().join(BUNDLE_MANIFEST_FILE),
            serde_json::to_vec(&bad).unwrap(),
        )
        .unwrap();
        let err = AotModule::load_bundle(bad_sha_dir.path()).err().unwrap();
        assert!(err.contains("SHA-256"), "篡改 dylib_sha256 应报错：{err}");
    }
    {
        // 区域 ABI 换过结构布局：旧版制品包里的区域代码会读错描述符，必须拒载。
        let old_abi_dir = TempDir::new("old-abi");
        copy_bundle_dir(bundle_dir.path(), old_abi_dir.path());
        let mut old = manifest_json.clone();
        assert_eq!(old["abi_version"], json!(BUNDLE_ABI_VERSION));
        old["abi_version"] = json!("faux.aot.bundle.abi.v2");
        fs::write(
            old_abi_dir.path().join(BUNDLE_MANIFEST_FILE),
            serde_json::to_vec(&old).unwrap(),
        )
        .unwrap();
        let err = AotModule::load_bundle(old_abi_dir.path()).err().unwrap();
        assert!(err.contains("ABI 版本不匹配"), "旧版 ABI 的制品包应被拒载：{err}");
    }
    for bad_lib in ["../evil.dylib", "sub/program.dylib", ".hidden.dylib"] {
        let bad_path_dir = TempDir::new("voxel-bad-path");
        copy_bundle_dir(bundle_dir.path(), bad_path_dir.path());
        let mut bad = manifest_json.clone();
        bad["library_file"] = json!(bad_lib);
        fs::write(
            bad_path_dir.path().join(BUNDLE_MANIFEST_FILE),
            serde_json::to_vec(&bad).unwrap(),
        )
        .unwrap();
        let err = AotModule::load_bundle(bad_path_dir.path()).err().unwrap();
        assert!(err.contains("非法制品包动态库文件名"), "路径穿越 `{bad_lib}` 应被拒绝：{err}");
    }

    // 3. 零 clang 直载并验证元数据与秒开加载
    let t0 = Instant::now();
    let (bundle_module, loaded_meta) = AotModule::load_bundle(bundle_dir.path()).unwrap();
    let load_elapsed = t0.elapsed();
    assert_eq!(loaded_meta, meta);
    assert_eq!(bundle_module.mode(), BundleMode::FullAot);
    assert_eq!(bundle_module.hosted_entries(), source_module.hosted_entries());
    assert!(
        load_elapsed.as_secs() < 5,
        "预编译制品包直载异常缓慢：{load_elapsed:?}"
    );

    // 4. 源码构建 AOT 与制品包直载 AOT 推进多帧，核对资源、实体与全部 HostRequest 逐位一致
    let mut sess_src = source_module.session(None).unwrap();
    let h_src = make_rt_color_handler(sess_src.runtime_ids());
    sess_src.set_extern_handler(Some(h_src));
    sess_src.root(&call_entry, default_meter()).unwrap().unwrap();

    let mut sess_bnd = bundle_module.session(None).unwrap();
    let h_bnd = make_rt_color_handler(sess_bnd.runtime_ids());
    sess_bnd.set_extern_handler(Some(h_bnd));
    sess_bnd.root(&call_entry, default_meter()).unwrap().unwrap();

    let dt_fix: i64 = (1i64 << 32) / 60;
    let delta_fix: i64 = (1i64 << 32) / 100;
    let frame_inputs: Vec<Vec<Event>> = vec![
        vec![
            Event {
                layout: "wgpu.input::InputEvent".into(),
                value: json!({ "Key": { "0": "KeyW", "1": true } }),
            },
            Event {
                layout: "wgpu.input::InputEvent".into(),
                value: json!({ "Tick": dt_fix }),
            },
        ],
        vec![
            Event {
                layout: "wgpu.input::InputEvent".into(),
                value: json!({ "PointerDelta": { "0": delta_fix, "1": delta_fix } }),
            },
            Event {
                layout: "wgpu.input::InputEvent".into(),
                value: json!({ "Wheel": 1 }),
            },
            Event {
                layout: "wgpu.input::InputEvent".into(),
                value: json!({ "Tick": dt_fix }),
            },
        ],
        vec![
            Event {
                layout: "wgpu.input::InputEvent".into(),
                value: json!({ "Key": { "0": "KeyW", "1": false } }),
            },
            Event {
                layout: "wgpu.input::InputEvent".into(),
                value: json!({ "Tick": dt_fix }),
            },
        ],
    ];

    for (idx, inputs) in frame_inputs.into_iter().enumerate() {
        sess_src
            .step(&systems, inputs.clone(), default_meter())
            .unwrap()
            .unwrap();
        sess_bnd
            .step(&systems, inputs.clone(), default_meter())
            .unwrap()
            .unwrap();

        let src_fail = sess_src.present(&views, &inputs, default_meter).unwrap();
        let bnd_fail = sess_bnd.present(&views, &inputs, default_meter).unwrap();
        assert!(src_fail.is_empty(), "源码 AOT 第 {idx} 帧表现域故障：{src_fail:?}");
        assert!(bnd_fail.is_empty(), "制品包 AOT 第 {idx} 帧表现域故障：{bnd_fail:?}");

        let src_snap = sess_src.snapshot();
        let bnd_snap = sess_bnd.snapshot();
        assert_eq!(bnd_snap.resources, src_snap.resources, "第 {idx} 帧资源不一致");
        assert_eq!(bnd_snap.entities, src_snap.entities, "第 {idx} 帧实体不一致");

        let src_reqs = sess_src.take_host_requests();
        let bnd_reqs = sess_bnd.take_host_requests();
        assert!(!src_reqs.is_empty(), "voxel 表现域应产出非空 HostRequest");
        assert_eq!(
            bnd_reqs.len(),
            src_reqs.len(),
            "第 {idx} 帧 HostRequest 数量不一致"
        );
        for (req_i, (a, b)) in bnd_reqs.iter().zip(&src_reqs).enumerate() {
            assert_eq!(a.call, b.call, "第 {idx} 帧第 {req_i} 条请求名不一致");
            assert_eq!(a.args, b.args, "第 {idx} 帧第 {req_i} 条请求参数不一致");
        }
    }
}

#[test]
fn source_and_aot_exchange_nested_closure_environments_on_disk() {
    let files = faux::library::complete(vec![SourceFile {
        path: "history.fox".into(),
        text: r#"module history : sim
fn inc(n:i32)->i32 { n+1 }
fn apply(f:escaping fn(i32)->i32,n:i32)->i32 { f(n) }
struct Group { rules:[escaping fn(i32)->i32] }
fn select(group:Group, bias:i32)->escaping fn(i32)->i32 {
    fn(n:i32){ apply(group.rules[0],n)+bias }
}
var rules:[escaping fn(i32)->i32] = []
var total:i32 = 1
fn seed() { rules.push(select(Group { rules:[inc] },4)) }
fn advance() { total=apply(rules[0],total) }
"#.into(),
        is_mod: false,
    }]);
    let dir = TempDir::new("aot-closures");
    let mut source = Tier1Session::new(build(&files).unwrap().code, &[]).unwrap();
    source.set_save_dir(Some(dir.path().to_path_buf()));
    source.call("history.seed", vec![]).unwrap();
    source.save_slot_to_disk("source").unwrap();

    let modules = faux::emit_artifacts(&files).unwrap();
    let loaded = load_modules(modules, files.len(), &default_script(1, None)).unwrap();
    let roots = vec!["history::seed".into(), "history::advance".into()];
    let module = AotModule::compile_program(&loaded.program, &roots, &[], dir.path()).unwrap();
    let mut native = module.session(None).unwrap();
    native.set_save_dir(Some(dir.path().to_path_buf()));
    assert!(native.load_slot_from_disk("source").unwrap().warnings.is_empty());
    native.root("history::advance", default_meter()).unwrap().unwrap();
    assert_eq!(native.snapshot().resources["history::total"], 6);
    native.save_slot_to_disk("native").unwrap();

    let mut fresh = Tier1Session::new(build(&files).unwrap().code, &[]).unwrap();
    fresh.set_save_dir(Some(dir.path().to_path_buf()));
    assert!(fresh.load_slot_from_disk("native").unwrap().warnings.is_empty());
    fresh.call("history.advance", vec![]).unwrap();
    assert_eq!(fresh.resource("total"), Some(&faux::code::Value::Int(11)));
}
