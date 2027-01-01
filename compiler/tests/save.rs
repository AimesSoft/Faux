//! 磁盘存档读写闭环集成测试：
//! 覆盖无损值编解码、端到端多帧往返、早拍快照语义、故障回滚不落盘、
//! 票据错槽拒绝、路径逃逸/符号链接拦截、原子覆盖与损坏读档不破坏会话、
//! 卸载模组扩展字段容错以及 CLI `--save-dir` / `--load-save`。

use faux::code::{Float, Tag, Value};
use faux::run::Session;
use faux::save::{
    EncodedValue, SAVE_FILE_EXTENSION, SAVE_FORMAT_VERSION, decode_value, encode_value,
    read_save_file, resolve_save_path, write_save_file,
};
use faux::{SourceFile, build};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

const ROOT: &str = env!("CARGO_MANIFEST_DIR");

static DIR_COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        let id = DIR_COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "faux_save_test_{label}_{}_{}",
            std::process::id(),
            id
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn std_sources() -> Vec<SourceFile> {
    ["core.fox", "shell.fox", "game.fox"]
        .into_iter()
        .map(|name| {
            let path = format!("{ROOT}/../std/{name}");
            SourceFile {
                text: std::fs::read_to_string(&path).unwrap(),
                path,
                is_mod: false,
            }
        })
        .collect()
}

fn compile_session(host: &str, mods: &[(&str, &str)]) -> Session {
    let mut sources = std_sources();
    sources.push(SourceFile {
        path: "host.fox".into(),
        text: host.into(),
        is_mod: false,
    });
    for (name, text) in mods {
        sources.push(SourceFile {
            path: (*name).into(),
            text: (*text).into(),
            is_mod: true,
        });
    }
    let built = build(&sources).unwrap_or_else(|errors| panic!("{}", errors.join("\n")));
    Session::new(built.code, &[]).unwrap_or_else(|err| panic!("装载失败：{}", err.message))
}

#[test]
fn snapshots_distinguish_module_names_and_preserve_save_identities() {
    use serde_json::json;
    let mut files = std_sources();
    for (name, n) in [("shop.stock", 7), ("ledger", 11)] {
        files.push(SourceFile {
            path: format!("{name}.fox"),
            is_mod: false,
            text: format!("module {name} : sim
                var count: i32 = {n}
                struct Entry {{ value: i32 }}
                registry Prices: Entry
                define Prices.item = Entry {{ value: {n} }}"),
        });
    }
    files.push(SourceFile {
        path: "panel.fox".into(),
        is_mod: false,
        text: "module panel : sim
               var width: i32 = 15".into(),
    });
    let create = || Session::new(build(&files).unwrap().code, &[]).unwrap();
    let session = create();
    let snapshot: serde_json::Value = serde_json::from_str(&session.snapshot()).unwrap();
    assert_eq!(snapshot["resources"], json!({"shop.stock.count":7,"ledger.count":11,"width":15}));
    assert_eq!(snapshot["registries"], json!({
        "shop.stock.Prices":{"item":{"value":7}},
        "ledger.Prices":{"item":{"value":11}}
    }));
    assert_eq!(session.resource("count"), None);
    assert_eq!(session.resource("shop.stock.count"), Some(&Value::Int(7)));
    assert_eq!(session.resource("ledger::count"), Some(&Value::Int(11)));
    assert_eq!(session.resource("width"), Some(&Value::Int(15)));

    let save = session.export_save().unwrap();
    assert!(save.resources.iter().any(|entry| entry.name == "panel.width"));
    let mut legacy = save.clone();
    legacy.resources.iter_mut().find(|entry| entry.name == "panel.width").unwrap().name = "width".into();
    let mut restored = create();
    restored.import_save(&legacy).unwrap();
    assert_eq!(restored.export_save().unwrap(), save);
    legacy.resources.iter_mut().find(|entry| entry.name == "ledger.count").unwrap().name = "count".into();
    assert!(restored.import_save(&legacy).unwrap_err().contains("歧义"));
    assert_eq!(restored.export_save().unwrap(), save);
}

fn strip_log(snapshot_json: &str) -> serde_json::Value {
    let mut v: serde_json::Value = serde_json::from_str(snapshot_json).unwrap();
    v.as_object_mut().unwrap().remove("log");
    v
}

#[test]
fn exporting_world_requires_draining_queued_and_suspended_tasks() {
    let mut session = compile_session(
        "module t : sim\ntask later() { yield }\nfn begin() { start later() }",
        &[],
    );
    let dir = TempDir::new("drain");
    session.set_save_dir(Some(dir.path().to_path_buf()));
    session.call("t.begin", vec![]).unwrap();
    assert!(session.export_save().unwrap_err().contains("排空"));
    assert!(session.step(vec![]));
    assert!(session.save_slot_to_disk("latest").unwrap_err().contains("排空"));
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    assert!(session.step(vec![]));
    let path = session.save_slot_to_disk("latest").unwrap();
    assert_eq!(read_save_file(&path).unwrap().dropped_tasks, 0);
}

#[test]
fn lossless_value_encoding_roundtrip_and_transient_rejection() {
    let host = r#"
module t : sim; use std.game.*
phase p
struct ItemDef { weight: i32 }
registry Items: ItemDef
stage content
define Items.apple = ItemDef { weight: 3 }
define Items.stone = ItemDef { weight: 9 }
struct Pair { a: i32, b: Text }
enum Kind { Empty, Tagged(i32, Text) }
struct RState { x: i32 = 0 }; var R: RState = default
"#;
    let session = compile_session(host, &[]);
    let code = session.code();
    let mut registries = HashMap::new();
    let (reg_id, _) = code.registries[0];
    registries.insert(
        reg_id,
        vec![
            ("apple".to_string(), Value::Unit),
            ("stone".to_string(), Value::Unit),
        ],
    );

    let pair_sym = code.records.iter().find(|(_, info)| info.name == "Pair").unwrap().0;
    let kind_sym = code.enums.iter().find(|(_, (name, _))| name == "Kind").unwrap().0;

    let mut map = BTreeMap::new();
    map.insert(Value::Text("k1".into()), (Tag(11), Value::Int(i128::MAX)));
    map.insert(Value::Text("k2".into()), (Tag(12), Value::Int(i128::MIN)));

    let mut set = BTreeSet::new();
    set.insert(Value::Int(42));
    set.insert(Value::Int(-7));

    let samples = vec![
        Value::Unit,
        Value::Bool(true),
        Value::Bool(false),
        Value::Int(i128::MAX),
        Value::Int(i128::MIN),
        Value::Int(0),
        Value::Fix(i64::MAX),
        Value::Fix(i64::MIN),
        Value::Fix(0x0000_0001_8000_0000), // 1.5
        Value::Float(Float(-0.0)),
        Value::Float(Float(f64::INFINITY)),
        Value::Float(Float(f64::NEG_INFINITY)),
        Value::Float(Float(f64::from_bits(0x7ff8_0000_0000_0123))), // 带载荷 NaN
        Value::Float(Float(std::f64::consts::PI)),
        Value::Text("你好\nFaux\t\"save\"".into()),
        Value::Entity(9876543210),
        Value::Id(reg_id, 1),
        Value::Array(Tag(7), vec![(Tag(8), Value::Int(10)), (Tag(9), Value::Int(20))]),
        Value::Tuple(vec![Value::Bool(true), Value::Fix(123456)]),
        Value::Optional(Tag(3), None),
        Value::Optional(Tag(4), Some(Box::new(Value::Text("ok".into())))),
        Value::Range(-5, 99),
        Value::Map(Tag(10), map),
        Value::Set(set),
        Value::Record(*pair_sym, vec![Value::Int(77), Value::Text("pair".into())]),
        Value::Variant(*kind_sym, 0, vec![]),
        Value::Variant(*kind_sym, 1, vec![Value::Int(9), Value::Text("tag".into())]),
    ];

    for original in &samples {
        let encoded = encode_value(code, &registries, original).unwrap();
        let json = serde_json::to_string(&encoded).unwrap();
        let reparsed: EncodedValue = serde_json::from_str(&json).unwrap();
        assert_eq!(encoded, reparsed);
        let decoded = decode_value(code, &registries, &reparsed).unwrap();
        assert_eq!(*original, decoded);
        if let (Value::Float(Float(a)), Value::Float(Float(b))) = (original, &decoded) {
            assert_eq!(a.to_bits(), b.to_bits(), "浮点逐位表示必须完全一致");
        }
    }

    // 不可持久化的瞬态运行值必须明确报错而非 panic。
    let snap = session.export_save().unwrap();
    assert!(encode_value(code, &registries, &Value::Snapshot(Box::new(snap))).is_err());
    let place = faux::code::Place {
        root: faux::code::Root::Slot(0, 0),
        path: vec![],
    };
    assert!(encode_value(code, &registries, &Value::Place(place)).is_err());
    let iter = faux::code::Iter::Range(0, 10);
    assert!(encode_value(code, &registries, &Value::Iter(Box::new(iter))).is_err());
}

#[test]
fn end_to_end_disk_save_load_matches_uninterrupted_session() {
    let host = r#"
module game : sim; use std.game.*
use std.shell
use std.shell.{SaveSlot, SaveTicket, snapshot}

phase input
phase tick after input
phase render after tick

struct ItemDef { label: Text, power: i32 }
registry Items: ItemDef

stage content
define Items.kelp = ItemDef { label: "海带", power: 3 }
define Items.pearl = ItemDef { label: "珍珠", power: 11 }

struct Stat {
    big_u: u64
    big_i: i64
    precise: fix
    ratio: f64
}

enum Mood {
    Calm
    Alert(i32, Text)
}

struct Body {
    pos: fix
    kind: Id<Items>
    mood: Mood
    note: Text?
    bag: [i32]
    counts: Map<Id<Items>, i32>
}; impl Component for Body {}

struct LedgerState {
    ticks: i32 = 0
    bonus: i32 = 0
    stat: Stat = Stat { big_u: 18446744073709551610, big_i: -9223372036854775800, precise: 1.25, ratio: 0.125 }
    leader: Entity? = none
    history: [i32] = []
}; var Ledger: LedgerState = default

enum Cmd {
    Save(SaveSlot)
}

action delayed_bonus(amount: i32, tag: Id<Items>) {
    Ledger.bonus += amount + Items[tag].power
}

fn setup() {
    let doomed = spawn(Body {
        pos: 0.5,
        kind: Items.kelp,
        mood: Mood.Calm,
        note: none,
        bag: [1, 2],
        counts: Map(),
    })
    let kept = spawn(Body {
        pos: 2.75,
        kind: Items.pearl,
        mood: Mood.Alert(5, "watch"),
        note: "alive",
        bag: [10, 20],
        counts: Map(),
    })
    if alias body = kept[Body]? {
        body.counts[Items.kelp] = 4
        body.counts[Items.pearl] = 9
    }
    Ledger.leader = kept
    // 销毁第 1 号实体，验证读档后新建实体的 BirthKey 绝不复用 1。
    destroy(doomed)
    schedule(delayed_bonus(100, Items.pearl), frames: 5)
}

system handle_input in input {
    for cmd in inputs::<Cmd>() {
        match cmd {
            Cmd.Save(slot) => {
                with ticket = shell.save_ticket(slot) {
                    shell.write_save(move ticket, slot, snapshot())
                }
            }
        }
    }
}

system advance in tick {
    Ledger.ticks += 1
    Ledger.stat.precise += 0.25
    Ledger.stat.ratio = Ledger.stat.ratio + 0.5
    Ledger.history.push(Ledger.ticks)
    if Ledger.ticks == 4 {
        let _ = spawn(Body {
            pos: 9.5,
            kind: Items.kelp,
            mood: Mood.Calm,
            note: "born-after-load",
            bag: [99],
            counts: Map(),
        })
    }
    for (_, body) in query1::<&Body>() {
        body.pos += 0.125
        body.bag.push(Ledger.ticks)
    }
}
"#;

    let view_mod = r#"
module hud : view; use std.game.*
use game.*

extern fn draw_ticks(ticks: i32, bonus: i32)

system show_hud in render {
    draw_ticks(Ledger.ticks, Ledger.bonus)
}
"#;

    let dir = TempDir::new("e2e");
    let mut live = compile_session(host, &[("hud.fox", view_mod)]);
    live.set_save_dir(Some(dir.path().to_path_buf()));
    live.call("game.setup", vec![]).unwrap();

    // 推进前 2 帧（帧 0、1）。
    assert!(live.step(vec![]), "{:?}", live.fault());
    assert!(live.step(vec![]), "{:?}", live.fault());
    assert_eq!(live.frame(), 2);

    // 第 2 帧在 input 阶段触发 world.snapshot() + write_save 落盘。
    let save_cmd = live.input("Cmd", r#"{"Save":["slot1"]}"#).unwrap();
    assert!(live.step(vec![save_cmd]), "{:?}", live.fault());
    assert!(live.log.iter().any(|l| l.contains("已存档到「slot1」")));
    let expected_file = dir.path().join(format!("slot1{SAVE_FILE_EXTENSION}"));
    assert!(expected_file.is_file());

    // 未中断会话继续推进帧 3、4、5、6（含第 4 帧新建实体、第 5 帧定时器到期）。
    for _ in 0..4 {
        assert!(live.step(vec![]), "{:?}", live.fault());
    }
    assert_eq!(live.frame(), 7);

    // 新建干净会话，从磁盘 slot1 读档。
    // 注意：slot1 是在第 2 帧 input 阶段拍摄的（frame == 2，尚未跑第 2 帧的 tick），
    // 所以恢复后立即同步 overlay（ticks == 2），再推进帧 2..6 共 5 帧即可到达第 7 帧！
    let mut restored = compile_session(host, &[("hud.fox", view_mod)]);
    restored.set_save_dir(Some(dir.path().to_path_buf()));
    let report = restored.load_slot_from_disk("slot1").unwrap();
    assert_eq!(report.frame, 2);
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
    assert_eq!(restored.frame(), 2);
    // 验证读档后立即执行了 view()，overlay 与读档时刻世界状态同步（ticks=2, bonus=0）。
    assert_eq!(restored.overlay.len(), 1);
    assert_eq!(restored.overlay[0].name, "hud.draw_ticks");
    assert_eq!(restored.overlay[0].args, vec![Value::Int(2), Value::Int(0)]);

    for _ in 0..5 {
        assert!(restored.step(vec![]), "{:?}", restored.fault());
    }
    assert_eq!(restored.frame(), 7);

    // 逐值完全一致（包括实体 ID=2 和新建实体 ID=3，绝未复用已销毁的 ID=1，
    // 定时器 bonus=111 到账，u64/i64/fix/f64/Id/Map/Array/Variant/Optional 全部无损一致）。
    assert_eq!(strip_log(&live.snapshot()), strip_log(&restored.snapshot()));
    assert_eq!(live.export_save().unwrap(), restored.export_save().unwrap());

    let final_save = restored.export_save().unwrap();
    let entity_ids: Vec<u64> = final_save.entities.iter().map(|e| e.id).collect();
    assert_eq!(entity_ids, vec![2, 3]);
    assert_eq!(final_save.born, 3);
}

#[test]
fn early_snapshot_captures_state_at_snapshot_call_not_frame_end() {
    let host = r#"
module t : sim; use std.game.*
use std.shell
use std.shell.{SaveSlot, snapshot}

phase p

struct CounterState { value: i32 = 10 }; var Counter: CounterState = default

system snap_then_mutate in p {
    if Counter.value == 10 {
        let early = snapshot()
        Counter.value = 999
        let slot = SaveSlot.custom("early")
        with ticket = shell.save_ticket(slot) {
            shell.write_save(move ticket, slot, early)
        }
    }
}
"#;

    let dir = TempDir::new("early_snap");
    let mut session = compile_session(host, &[]);
    session.set_save_dir(Some(dir.path().to_path_buf()));
    assert!(session.step(vec![]), "{:?}", session.fault());

    // 当前会话帧末已经是 999。
    let snap_live = session.snapshot();
    assert!(snap_live.contains("\"value\":999"), "{snap_live}");

    // 磁盘落盘的内容必须是拍摄那一刻的旧值 10！
    let mut loaded = compile_session(host, &[]);
    loaded.set_save_dir(Some(dir.path().to_path_buf()));
    loaded.load_slot_from_disk("early").unwrap();
    let snap_loaded = loaded.snapshot();
    assert!(snap_loaded.contains("\"value\":10"), "{snap_loaded}");
}

#[test]
fn fault_rollback_never_writes_save_file_to_disk() {
    let host = r#"
module t : sim; use std.game.*
use std.shell
use std.shell.{SaveSlot, snapshot}

phase p

struct CounterState { value: i32 = 1 }; var Counter: CounterState = default

system save_then_fault in p {
    let slot = SaveSlot.custom("never_written")
    with ticket = shell.save_ticket(slot) {
        shell.write_save(move ticket, slot, snapshot())
    }
    let zero = 0
    let _ = 10 / zero
}
"#;

    let dir = TempDir::new("fault_rollback");
    let mut session = compile_session(host, &[]);
    session.set_save_dir(Some(dir.path().to_path_buf()));

    assert!(!session.step(vec![]));
    assert!(session.fault().is_some());
    assert!(session.log.is_empty());
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[test]
fn wrong_ticket_slot_refuses_disk_write() {
    let host = r#"
module t : sim; use std.game.*
use std.shell
use std.shell.{SaveSlot, snapshot}

phase p

struct CounterState { value: i32 = 1 }; var Counter: CounterState = default

system wrong_slot in p {
    let a = SaveSlot.custom("a")
    let b = SaveSlot.custom("b")
    with ticket = shell.save_ticket(a) {
        shell.write_save(move ticket, b, snapshot())
    }
}
"#;

    let dir = TempDir::new("wrong_ticket");
    let mut session = compile_session(host, &[]);
    session.set_save_dir(Some(dir.path().to_path_buf()));

    assert!(session.step(vec![]), "{:?}", session.fault());
    assert_eq!(session.log.len(), 1);
    assert!(session.log[0].contains("拒绝存档"), "{:?}", session.log);
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[test]
fn sandbox_blocks_path_escape_and_symlinks_without_rolling_back_frame() {
    let host = r#"
module t : sim; use std.game.*
use std.shell
use std.shell.{SaveSlot, snapshot}

phase p

struct CounterState { value: i32 = 0 }; var Counter: CounterState = default

enum Cmd {
    Save(SaveSlot)
}

system run in p {
    Counter.value += 1
    for cmd in inputs::<Cmd>() {
        match cmd {
            Cmd.Save(slot) => {
                with ticket = shell.save_ticket(slot) {
                    shell.write_save(move ticket, slot, snapshot())
                }
            }
        }
    }
}
"#;

    let dir = TempDir::new("sandbox");

    // 直接验证 resolve_save_path 拒绝各类危险槽名。
    for bad in [
        "",
        ".",
        "..",
        "../escape",
        "a/../b",
        "/etc/passwd",
        r"C:\evil",
        "C:/evil",
        r"sub\evil",
        ".hidden",
        "sub/.hidden",
        "sub/",
        "/leading",
        "a//b",
        "bad\0slot",
        "bad\nslot",
    ] {
        assert!(
            resolve_save_path(dir.path(), bad).is_err(),
            "应当拒绝非法槽名：{bad:?}"
        );
    }

    // 合法相对子目录槽名应当允许。
    let ok_nested = resolve_save_path(dir.path(), "profile/slot1").unwrap();
    assert!(ok_nested.ends_with(format!("profile/slot1{SAVE_FILE_EXTENSION}")));

    // 通过 Session 触发非法路径存档：拒绝落盘、记录拒绝日志、但绝不回滚已提交帧（R-9）。
    let mut session = compile_session(host, &[]);
    session.set_save_dir(Some(dir.path().to_path_buf()));

    for (idx, bad_slot) in ["../escape", "/etc/passwd", r"C:\evil", ""].into_iter().enumerate() {
        let cmd = session
            .input("Cmd", &format!(r#"{{"Save":[{}]}}"#, serde_json::to_string(bad_slot).unwrap()))
            .unwrap();
        assert!(session.step(vec![cmd]), "{:?}", session.fault());
        assert_eq!(session.frame(), (idx + 1) as u64);
        assert!(
            session.log.last().unwrap().contains("拒绝存档"),
            "slot={bad_slot:?} log={:?}",
            session.log
        );
    }
    assert!(session.snapshot().contains("\"value\":4"));

    // 相对子目录正常落盘。
    let nested_cmd = session.input("Cmd", r#"{"Save":["profile/slot1"]}"#).unwrap();
    assert!(session.step(vec![nested_cmd]), "{:?}", session.fault());
    assert!(session.log.last().unwrap().contains("已存档到「profile/slot1」"));
    assert!(dir.path().join(format!("profile/slot1{SAVE_FILE_EXTENSION}")).is_file());

    // Unix 符号链接逃逸拦截（目录符号链接 + 文件符号链接）。
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;

        let outside = TempDir::new("outside");
        let link_dir = dir.path().join("linked_dir");
        symlink(outside.path(), &link_dir).unwrap();
        assert!(resolve_save_path(dir.path(), "linked_dir/pwn").is_err());

        let outside_file = outside.path().join("secret.json");
        std::fs::write(&outside_file, "original").unwrap();
        let link_file = dir.path().join(format!("linked_slot{SAVE_FILE_EXTENSION}"));
        symlink(&outside_file, &link_file).unwrap();
        assert!(resolve_save_path(dir.path(), "linked_slot").is_err());

        let cmd1 = session.input("Cmd", r#"{"Save":["linked_dir/pwn"]}"#).unwrap();
        assert!(session.step(vec![cmd1]));
        assert!(session.log.last().unwrap().contains("拒绝存档"));
        assert!(!outside.path().join(format!("pwn{SAVE_FILE_EXTENSION}")).exists());

        let cmd2 = session.input("Cmd", r#"{"Save":["linked_slot"]}"#).unwrap();
        assert!(session.step(vec![cmd2]));
        assert!(session.log.last().unwrap().contains("拒绝存档"));
        assert_eq!(std::fs::read_to_string(&outside_file).unwrap(), "original");
    }
}

#[test]
fn atomic_overwrite_and_corrupt_load_keeps_session_intact() {
    let host = r#"
module t : sim; use std.game.*
phase p
struct ScoreState { points: i32 = 0 }; var Score: ScoreState = default
system add in p { Score.points += 10 }
"#;

    let dir = TempDir::new("atomic_and_corrupt");
    let mut session = compile_session(host, &[]);
    session.set_save_dir(Some(dir.path().to_path_buf()));

    // 第 1 次落盘（points = 10）。
    assert!(session.step(vec![]));
    let path1 = session.save_slot_to_disk("main").unwrap();
    assert_eq!(read_save_file(&path1).unwrap().frame, 1);

    // 第 2 次覆盖同一槽位（points = 30）。
    assert!(session.step(vec![]));
    assert!(session.step(vec![]));
    let path2 = session.save_slot_to_disk("main").unwrap();
    assert_eq!(path1, path2);
    assert_eq!(read_save_file(&path2).unwrap().frame, 3);
    // 确认无残留临时文件。
    let files: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(files, vec![format!("main{SAVE_FILE_EXTENSION}")]);

    // 再推进一步作为当前会话基线（frame = 4, points = 40）。
    assert!(session.step(vec![]));
    let baseline = session.snapshot();
    assert_eq!(session.frame(), 4);
    assert!(baseline.contains("\"points\":40"));

    // 1) 损坏 JSON 读档失败且不破坏当前会话。
    let corrupt_path = dir.path().join(format!("corrupt{SAVE_FILE_EXTENSION}"));
    std::fs::write(&corrupt_path, "{ not valid json").unwrap();
    assert!(session.load_slot_from_disk("corrupt").is_err());
    assert_eq!(session.snapshot(), baseline);

    // 2) 版本不匹配读档失败且不破坏当前会话。
    let mut wrong_ver = session.export_save().unwrap();
    wrong_ver.version = SAVE_FORMAT_VERSION + 99;
    let ver_path = dir.path().join(format!("wrong_ver{SAVE_FILE_EXTENSION}"));
    write_save_file(&ver_path, &wrong_ver).unwrap();
    assert!(session.load_slot_from_disk("wrong_ver").is_err());
    assert_eq!(session.snapshot(), baseline);

    // 3) 缺失资源读档失败且不破坏当前会话。
    let mut missing_res = session.export_save().unwrap();
    missing_res.resources.clear();
    let res_path = dir.path().join(format!("missing_res{SAVE_FILE_EXTENSION}"));
    write_save_file(&res_path, &missing_res).unwrap();
    assert!(session.load_slot_from_disk("missing_res").is_err());
    assert_eq!(session.snapshot(), baseline);

    // 4) 缺失必需字段读档失败且不破坏当前会话。
    let mut missing_field = session.export_save().unwrap();
    if let EncodedValue::Record { fields, .. } = &mut missing_field.resources[0].value {
        fields.clear();
    }
    assert!(session.import_save(&missing_field).is_err());
    assert_eq!(session.snapshot(), baseline);
}

#[test]
fn a_save_written_before_a_field_was_added_is_refused_as_a_whole() {
    let load = |fields: &str| {
        let source = SourceFile {
            path: "store.fox".into(),
            is_mod: false,
            text: format!(
                "module store : sim\nstruct Row {{ {fields} }}\nvar total:i32=0\nvar row:Row=default\n\
                 var rows:[Row]=[Row{{}}]\nfn bump() {{ total+=1; row.qty+=5; rows[0].qty+=7 }}"
            ),
        };
        Session::new(build(&[source]).unwrap().code, &[]).unwrap()
    };
    let mut old = load("qty:i32=2");
    old.call("store.bump", vec![]).unwrap();
    let save = old.export_save().unwrap();
    // 存档没有字段来源，分不清是旧版写的还是内容损坏，不能替它补默认值。
    for fields in ["qty:i32=2, tax:i32=3", "tax:i32=3, qty:i32=2"] {
        let mut next = load(fields);
        next.call("store.bump", vec![]).unwrap();
        next.call("store.bump", vec![]).unwrap();
        let before = next.export_save().unwrap();
        let error = next.import_save(&save).unwrap_err();
        assert!(error.contains("tax"), "{error}");
        assert_eq!(next.export_save().unwrap(), before);
    }
    assert!(load("qty:i32=2").import_save(&save).unwrap().warnings.is_empty());
}

#[test]
fn unloaded_mod_extension_fields_load_with_warnings() {
    let host = r#"
module game : sim; use std.game.*
phase p

struct Unit {
    hp: i32
}; impl Component for Unit {}

struct StateState {
    turn: i32 = 0
}; var State: StateState = default

fn setup() {
    let _ = spawn(Unit { hp: 50 })
}

system tick in p {
    State.turn += 1
}
"#;

    let mod_src = r#"
module extra : sim; use std.game.*
use game.*

extend Unit {
    shield: i32 = 15
}

extend StateState {
    streak: i32 = 7
}

struct ModTag {
    rank: i32
}; impl Component for ModTag {}

system boost in p {
    State.streak += 1
    for (id, unit) in query1::<&Unit>() {
        unit.shield += 2
        if not id.has::<ModTag>() {
            id.add(ModTag { rank: 3 })
        }
    }
}
"#;

    let dir = TempDir::new("mod_unload");

    // 1. 启用模组运行并存档。
    let mut with_mod = compile_session(host, &[("extra.fox", mod_src)]);
    with_mod.set_save_dir(Some(dir.path().to_path_buf()));
    with_mod.call("game.setup", vec![]).unwrap();
    assert!(with_mod.step(vec![]), "{:?}", with_mod.fault());
    assert!(with_mod.step(vec![]), "{:?}", with_mod.fault());
    with_mod.save_slot_to_disk("modded").unwrap();

    // 2. 卸载模组，仅用本体读档：应当成功，且对跳过的所有扩展字段/模组组件产出告警。
    let mut base_only = compile_session(host, &[]);
    base_only.set_save_dir(Some(dir.path().to_path_buf()));
    let report = base_only.load_slot_from_disk("modded").unwrap();

    assert_eq!(report.frame, 2);
    assert_eq!(report.saved_mods, vec!["extra".to_string()]);
    assert!(
        report.warnings.iter().any(|w| w.contains("streak")),
        "应提示跳过了扩展资源字段 streak：{:?}",
        report.warnings
    );
    assert!(
        report.warnings.iter().any(|w| w.contains("shield")),
        "应提示跳过了扩展组件字段 shield：{:?}",
        report.warnings
    );
    assert!(
        report.warnings.iter().any(|w| w.contains("ModTag")),
        "应提示跳过了已卸载模组组件 ModTag：{:?}",
        report.warnings
    );

    // 本体数据完好保留，并且可以继续正常推进。
    assert!(base_only.snapshot().contains("\"turn\":2"));
    assert!(base_only.snapshot().contains("\"hp\":50"));
    assert!(base_only.step(vec![]), "{:?}", base_only.fault());
    assert!(base_only.snapshot().contains("\"turn\":3"));
}

#[test]
fn cli_save_dir_and_load_save_roundtrip() {
    let dir = TempDir::new("cli_roundtrip");
    let host_path = dir.path().join("host.fox");
    let host_src = r#"
module game : sim; use std.game.*
use std.shell
use std.shell.{SaveSlot, snapshot}

phase input
phase tick after input

struct CounterState { value: i32 = 0 }; var Counter: CounterState = default

enum Cmd {
    Save(SaveSlot)
}

system on_input in input {
    for cmd in inputs::<Cmd>() {
        match cmd {
            Cmd.Save(slot) => {
                with ticket = shell.save_ticket(slot) {
                    shell.write_save(move ticket, slot, snapshot())
                }
            }
        }
    }
}

system step_counter in tick {
    Counter.value += 5
}
"#;
    std::fs::write(&host_path, host_src).unwrap();

    let save_dir = dir.path().join("saves");
    let fauxc = env!("CARGO_BIN_EXE_fauxc");
    let core_fx = format!("{ROOT}/../std/core.fox");
    let shell_fx = format!("{ROOT}/../std/shell.fox");
    let game_fx = format!("{ROOT}/../std/game.fox");

    // 第 1 次运行：推进 3 帧（帧 0、1、2），在第 2 帧 input 阶段写盘到 cli_slot。
    let run1 = Command::new(fauxc)
        .args([
            "run",
            &core_fx,
            &shell_fx,
            &game_fx,
            host_path.to_str().unwrap(),
            "--save-dir",
            save_dir.to_str().unwrap(),
            "--frames",
            "3",
            "--input",
            r#"2:Cmd:{"Save":["cli_slot"]}"#,
            "--dump",
        ])
        .output()
        .unwrap();
    assert!(
        run1.status.success(),
        "stdout={}\nstderr={}",
        String::from_utf8_lossy(&run1.stdout),
        String::from_utf8_lossy(&run1.stderr)
    );
    let save_file = save_dir.join(format!("cli_slot{SAVE_FILE_EXTENSION}"));
    assert!(save_file.is_file());

    // 第 2 次运行：通过 --save-dir + --load-save cli_slot（按槽名）读档并再推进 1 帧，应与第 1 次运行结束时一致。
    let run2 = Command::new(fauxc)
        .args([
            "run",
            &core_fx,
            &shell_fx,
            &game_fx,
            host_path.to_str().unwrap(),
            "--save-dir",
            save_dir.to_str().unwrap(),
            "--load-save",
            "cli_slot",
            "--frames",
            "1",
            "--dump",
        ])
        .output()
        .unwrap();
    assert!(
        run2.status.success(),
        "stdout={}\nstderr={}",
        String::from_utf8_lossy(&run2.stdout),
        String::from_utf8_lossy(&run2.stderr)
    );

    let out1 = String::from_utf8(run1.stdout).unwrap();
    let out2 = String::from_utf8(run2.stdout).unwrap();
    let snap1 = strip_log(out1.trim().lines().last().unwrap());
    let snap2 = strip_log(out2.trim().lines().last().unwrap());
    assert_eq!(snap1, snap2);
    assert_eq!(snap2["frame"], 3);
    assert_eq!(snap2["resources"]["Counter"]["value"], 15);

    // 第 3 次运行：直接传文件路径 --load-save <path> 读档也应当成功。
    let run3 = Command::new(fauxc)
        .args([
            "run",
            &core_fx,
            &shell_fx,
            &game_fx,
            host_path.to_str().unwrap(),
            "--load-save",
            save_file.to_str().unwrap(),
            "--frames",
            "1",
            "--dump",
        ])
        .output()
        .unwrap();
    assert!(
        run3.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&run3.stderr)
    );
    let out3 = String::from_utf8(run3.stdout).unwrap();
    let snap3 = strip_log(out3.trim().lines().last().unwrap());
    assert_eq!(snap1, snap3);
}

#[test]
fn function_value_with_captures_roundtrips_through_disk() {
    let host = r#"
module t : sim; use std.game.*
phase p

struct HookState {
    cbs: [escaping fn(i32) -> i32] = []
    result: i32 = 0
}; var Hook: HookState = default

fn install(bias: i32) {
    let f: escaping fn(i32) -> i32 = fn(x: i32) { x * 2 + bias }
    Hook.cbs.push(f)
}

system run in p {
    for f in Hook.cbs {
        Hook.result = f(10)
    }
}
"#;

    let dir = TempDir::new("fn_value");
    let mut s1 = compile_session(host, &[]);
    s1.set_save_dir(Some(dir.path().to_path_buf()));
    s1.call("t.install", vec![Value::Int(7)]).unwrap();
    s1.save_slot_to_disk("with_fn").unwrap();

    let mut s2 = compile_session(host, &[]);
    s2.set_save_dir(Some(dir.path().to_path_buf()));
    s2.load_slot_from_disk("with_fn").unwrap();
    assert!(s2.step(vec![]), "{:?}", s2.fault());
    assert!(s2.snapshot().contains("\"result\":27"), "{}", s2.snapshot());
}

#[test]
fn load_recovers_faulted_session_and_missing_save_dir_not_created() {
    let host = r#"
module t : sim; use std.game.*
phase p

struct FlagState {
    bad: bool = false
    count: i32 = 0
}; var Flag: FlagState = default

system tick in p {
    if Flag.bad {
        let z = 0
        let _ = 1 / z
    }
    Flag.count += 1
}

fn arm_fault() {
    Flag.bad = true
}
"#;

    let dir = TempDir::new("fault_recovery");
    let nonexistent = dir.path().join("does_not_exist");
    let mut s = compile_session(host, &[]);
    s.set_save_dir(Some(nonexistent.clone()));
    assert!(s.load_slot_from_disk("slot1").is_err());
    assert!(!nonexistent.exists(), "读档失败绝不应创建不存在的 save_dir");

    // 保存一个健康检查点。
    let valid_dir = dir.path().join("saves");
    s.set_save_dir(Some(valid_dir));
    assert!(s.step(vec![]));
    s.save_slot_to_disk("good").unwrap();

    // 让会话进入 Faulted 状态。
    s.call("t.arm_fault", vec![]).unwrap();
    assert!(!s.step(vec![]));
    assert!(s.fault().is_some());

    // 读档恢复后应自动清掉 Faulted 状态并可继续推进。
    s.load_slot_from_disk("good").unwrap();
    assert!(s.fault().is_none());
    assert_eq!(s.frame(), 1);
    assert!(s.step(vec![]), "{:?}", s.fault());
    assert_eq!(s.frame(), 2);
    assert!(s.snapshot().contains("\"count\":2"));
}

#[test]
fn timer_restoration_checks_the_current_action_before_replacing_state() {
    fn load(action: &str) -> Session {
        let source = SourceFile {
            path: "queue.fox".into(),
            is_mod: false,
            text: format!(
                r#"module jobs : sim
var total:i32 = 0
{action}
fn read()->i32 {{ total }}"#
            ),
        };
        Session::new(build(&[source]).unwrap().code, &[]).unwrap()
    }

    let mut base = load(
        r#"private action apply(n:i32, bonus:i32=n+1) { total += n + bonus }
fn queue() { total=1; schedule(apply(3), frames:1) }"#,
    );
    base.call("jobs.queue", vec![]).unwrap();
    let save = base.export_save().unwrap();
    let int = |n: i32| EncodedValue::Int(n.to_string());
    assert_eq!(save.timers[0].args, [int(3), int(4)]);

    // 时间到时使用入队时求得的参数，改过的默认值不应再次执行。
    let mut changed = load("private action apply(n:i32, bonus:i32=100) { total += n + bonus }");
    assert!(changed.import_save(&save).unwrap().warnings.is_empty());
    for _ in 0..2 {
        assert!(changed.step(vec![]), "{:?}", changed.fault());
    }
    assert_eq!(changed.call("jobs.read", vec![]).unwrap(), Value::Int(8));

    for declaration in [
        "action apply(n:i32) {}",
        "action apply(n:i32, bonus:i32, extra:i32=0) {}",
        "action apply(n:i32, bonus:Text) {}",
        "fn apply(n:i32, bonus:i32) {}",
        "task apply(n:i32, bonus:i32) {}",
    ] {
        let mut incompatible = load(declaration);
        let before = incompatible.export_save().unwrap();
        let error = incompatible.import_save(&save).expect_err(declaration);
        assert!(error.contains("jobs.apply"), "{error}");
        assert_eq!(incompatible.export_save().unwrap(), before);
    }

    let mut removed = load("");
    let report = removed.import_save(&save).unwrap();
    assert_eq!(report.warnings.len(), 1);
    assert!(report.warnings[0].contains("jobs.apply"));
    assert!(removed.export_save().unwrap().timers.is_empty());
    assert_eq!(removed.call("jobs.read", vec![]).unwrap(), Value::Int(1));
}

#[test]
fn timer_restoration_checks_unselected_snapshot_types_in_the_signature() {
    let load = |body: &str| {
        let source = SourceFile {
            path: "queue.fox".into(),
            is_mod: false,
            text: format!(
                r#"module std.shell : sim
extern struct WorldSnapshot
extern fn snapshot()->WorldSnapshot
{body}"#
            ),
        };
        Session::new(build(&[source]).unwrap().code, &[]).unwrap()
    };
    let mut initial = load(
        r#"action step(items:[i32]) {}
fn queue() { schedule(step([]), frames:1) }"#,
    );
    initial.call("std.shell.queue", vec![]).unwrap();
    let saved = initial.export_save().unwrap();
    for declaration in [
        "action step(items:[WorldSnapshot]) {}",
        "action step(items:[i32])->WorldSnapshot { snapshot() }",
    ] {
        let mut changed = load(declaration);
        let before = changed.export_save().unwrap();
        let error = changed.import_save(&saved).unwrap_err();
        assert!(error.contains("std.shell.step"), "{error}");
        assert_eq!(changed.export_save().unwrap(), before);
    }
}

#[test]
fn generic_task_and_timer_keep_the_callers_specialization_after_return() {
    let source = SourceFile {
        path: "queue.fox".into(),
        is_mod: false,
        text: r#"module jobs : sim
struct Request {}
var count<T>: i32 = 0
task process<T>(tag:T,n:i32) { count<T> += n; yield; count<T> += n }
action charge<T>(tag:T,n:i32) { count<T> += n }
fn enqueue<U>(tag:U,n:i32) { start process(tag,n); schedule(charge(tag,n), frames:2) }
fn queue() { enqueue(Request {},3); enqueue(true,5) }
"#
        .into(),
    };
    let mut session = Session::new(build(&[source]).unwrap().code, &[]).unwrap();
    session.call("jobs.queue", vec![]).unwrap();
    for factor in 1..=3 {
        assert!(session.step(vec![]), "{:?}", session.fault());
        assert_eq!(
            session.resource("count<jobs.Request>"),
            Some(&Value::Int(3 * factor))
        );
        assert_eq!(
            session.resource("count<bool>"),
            Some(&Value::Int(5 * factor))
        );
    }
}
