//! 动态操作计数：按（区域、操作、位置形状）累计执行形操作被执行的次数。
//!
//! 开关是运行时的：调用 [`start`] 后当前线程开始计数，[`take`] 取走结果并关闭；编译期由
//! `count` 特性开关控制。计数只读操作数、不改执行语义、不读时钟，所以同一个程序、同一份脚本的
//! 计数逐项确定，可以直接和提交的期望文件比。
//!
//! 三个维度的取法：
//!
//! - **区域**：执行这一步时 `Segment.region` 的区域名。
//! - **操作**：执行形 `Op` 的变体名（`{:?}` 里括号或花括号之前的部分）。一个操作即
//!   使有多个相位（`Disjoint`/`Charge`/`Perform`）也只计一次，计的是"这一步被执行了"。
//! - **位置形状**：这一步的位置类输入（见 [`each_place_input`]）的形状，按输入顺序用
//!   `+` 连接；没有位置类输入时是 `-`。形状只写根的种类（`L` 局部、`R` 资源、`C` 组件）
//!   和投影的种类（`f` 字段、`c` 分支、`i` 下标、`k` 键、`r` 注册表键），不写字段名、
//!   资源名这些身份，所以它描述的是"这里的访问长什么样"，不是"访问的是谁"。
//!
//! 热路径不分配：操作名按 `pc` 缓存一次，位置形状用复用的缓冲拼，形状编号按 `&str`
//! 查表；只有第一次见到某个形状时才分配它的文本。
//!
//! 计数按（区域 → 操作 → 位置形状）三层排，键都按字典序；序列化就是这三层对象，所以
//! 同一份程序的计数文本逐字节相同。

use crate::{
    abi::{Id, Names},
    ir::Op,
    model::{Place, Projection, Root},
    reference::Operand,
};
use serde::{Deserialize, Serialize};
use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
};

/// 按（区域、操作、位置形状）排好的计数：区域 → 操作 → 位置形状 → 次数。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Counts(pub BTreeMap<Id, BTreeMap<String, BTreeMap<String, u64>>>);

impl Counts {
    /// 全部计数的总和。
    pub fn total(&self) -> u64 {
        self.0
            .values()
            .flat_map(|ops| ops.values())
            .flat_map(|shapes| shapes.values())
            .sum()
    }

    /// 按操作名汇总（不分区域和位置形状）。
    pub fn by_operation(&self) -> BTreeMap<String, u64> {
        let mut total = BTreeMap::new();
        for ops in self.0.values() {
            for (op, shapes) in ops {
                *total.entry(op.clone()).or_insert(0) += shapes.values().sum::<u64>();
            }
        }
        total
    }

    /// 按区域汇总。
    pub fn by_region(&self) -> BTreeMap<Id, u64> {
        self.0
            .iter()
            .map(|(region, ops)| {
                let sum = ops
                    .values()
                    .flat_map(|shapes| shapes.values())
                    .sum::<u64>();
                (region.clone(), sum)
            })
            .collect()
    }

    /// 逐项相减：`self - base`。负项（`base` 里有而 `self` 里没有的）按 0 处理。
    ///
    /// 用来把开局的固定开销减掉：同一份脚本跑 N 帧和 2N 帧各一次，两次的开局完全一样，
    /// 差值就是 N 帧的稳态计数。这样不需要在驱动里给开局单独开一段计数。
    pub fn minus(&self, base: &Self) -> Self {
        let mut counts = Counts::default();
        for (region, ops) in &self.0 {
            for (op, shapes) in ops {
                for (shape, times) in shapes {
                    let before = base
                        .0
                        .get(region)
                        .and_then(|ops| ops.get(op))
                        .and_then(|shapes| shapes.get(shape))
                        .copied()
                        .unwrap_or(0);
                    let after = times.saturating_sub(before);
                    if after != 0 {
                        counts
                            .0
                            .entry(region.clone())
                            .or_default()
                            .entry(op.clone())
                            .or_default()
                            .insert(shape.clone(), after);
                    }
                }
            }
        }
        counts
    }
}

impl From<BTreeMap<Id, BTreeMap<String, BTreeMap<String, u64>>>> for Counts {
    fn from(counts: BTreeMap<Id, BTreeMap<String, BTreeMap<String, u64>>>) -> Self {
        Self(counts)
    }
}

/// 一个区域的计数。
///
/// 索引结构是"`pc` → 操作名"表加"形状文本 → 编号"表，计数按（`pc`，形状编号）落在
/// `counts[pc]` 里。热路径只有两次查表和一次自增，没有分配。
struct Region {
    /// 每个 `pc` 的操作名；空串表示还没填。
    names: Vec<String>,
    /// 形状编号 → 形状文本。
    shapes: Vec<String>,
    /// 形状文本 → 编号。
    ids: BTreeMap<String, usize>,
    /// `counts[pc]`：形状编号 → 次数。
    counts: Vec<BTreeMap<usize, u64>>,
}

impl Region {
    fn new() -> Self {
        Self {
            names: vec![],
            shapes: vec![],
            ids: BTreeMap::new(),
            counts: vec![],
        }
    }

    /// 第 `pc` 步的操作名，第一次见到时填。
    fn name(&mut self, pc: usize, op: &Op) {
        if pc >= self.names.len() {
            self.names.resize(pc + 1, String::new());
            self.counts.resize(pc + 1, BTreeMap::new());
        }
        if self.names[pc].is_empty() {
            self.names[pc] = operation(op);
        }
    }

    /// 形状文本的编号，第一次见到时分配。
    fn shape(&mut self, text: &str) -> usize {
        if let Some(&id) = self.ids.get(text) {
            return id;
        }
        let id = self.shapes.len();
        self.shapes.push(text.to_owned());
        self.ids.insert(text.to_owned(), id);
        id
    }
}

/// 当前线程的计数状态；`None` 表示没开。
///
/// 开关本身也是线程局部的，所以两个线程（例如两个并行测试）各自计数互不干扰。
struct State {
    regions: BTreeMap<Id, Region>,
    /// 拼位置形状的复用缓冲。
    shape: String,
}

thread_local! {
    static OPEN: Cell<bool> = const { Cell::new(false) };
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

/// 打开当前线程的计数，并清空之前的结果。
pub fn start() {
    STATE.with(|state| {
        *state.borrow_mut() = Some(State {
            regions: BTreeMap::new(),
            shape: String::new(),
        })
    });
    OPEN.with(|open| open.set(true));
}

/// 当前线程是否在计数。热路径每步查一次。
pub fn active() -> bool {
    OPEN.with(Cell::get)
}

/// 取走当前线程的计数并关闭计数；没开时返回空。
pub fn take() -> Counts {
    OPEN.with(|open| open.set(false));
    STATE.with(|state| {
        let regions = state.borrow_mut().take().map(|state| state.regions);
        let mut counts = Counts::default();
        for (region, region_counts) in regions.unwrap_or_default() {
            let ops = counts.0.entry(region).or_default();
            for (pc, shapes) in region_counts.counts.into_iter().enumerate() {
                let name = region_counts.names[pc].clone();
                if name.is_empty() {
                    continue;
                }
                let shapes_by_name = ops.entry(name).or_default();
                for (shape, times) in shapes {
                    *shapes_by_name
                        .entry(region_counts.shapes[shape].clone())
                        .or_insert(0) += times;
                }
            }
        }
        counts
    })
}

/// 记一次操作：区域名、这一步在区域里的 `pc`、操作和这一步执行前的槽。
///
/// 只在 [`active`] 为真时调用。
pub fn record(region: &Id, pc: usize, op: &Op, slots: &Names<Operand>) {
    STATE.with(|state| {
        let mut state = state.borrow_mut();
        let Some(state) = state.as_mut() else { return };
        let State {
            regions,
            shape,
        } = state;
        // 区域名按 `&str` 查一次；新区域才分配它的名字。
        let region = match regions.get_mut(region) {
            Some(region) => region,
            None => regions.entry(region.clone()).or_insert_with(Region::new),
        };
        region.name(pc, op);
        fill_shape(shape, op, slots);
        let shape = region.shape(shape);
        *region.counts[pc].entry(shape).or_insert(0) += 1;
    });
}

/// 把这一步的位置形状写进 `shape`：位置类输入按顺序用 `+` 连接，没有时是 `-`。
///
/// 走一遭 [`each_place_input`] 的槽名，直接查 `slots`，不复制名字。
fn fill_shape(shape: &mut String, op: &Op, slots: &Names<Operand>) {
    shape.clear();
    let mut emitted = false;
    let mut operand = |id: &Id, shape: &mut String| {
        let Some(operand) = slots.get(id) else { return };
        if matches!(operand, Operand::Data(_)) {
            return;
        }
        if emitted {
            shape.push('+');
        }
        match operand {
            Operand::Place(place) => push_place(shape, place),
            Operand::Cursor { .. } => shape.push_str("cursor"),
            Operand::EntityCursor { .. } => shape.push_str("entity_cursor"),
            Operand::QueryCursor { .. } => shape.push_str("query_cursor"),
            Operand::InputCursor { .. } => shape.push_str("input_cursor"),
            Operand::ArrayCursor { .. } => shape.push_str("array_cursor"),
            Operand::Data(_) => unreachable!(),
        }
        emitted = true;
    };
    each_place_input(op, |id| operand(id, shape));
    if !emitted {
        shape.push('-');
    }
}

/// 把一个位置的形状追加进缓冲：根的种类加投影种类，例如 `R.f`、`L.i.i`、`C`。
/// 位置类输入之间由 [`fill_shape`] 补 `+`，这里不管分隔符。
fn push_place(shape: &mut String, place: &Place) {
    shape.push_str(match place.root {
        Root::Local(..) => "L",
        Root::Resource(_) => "R",
        Root::Component(..) => "C",
    });
    for (step, _) in &place.path {
        shape.push_str(match step {
            Projection::Field(_) => ".f",
            Projection::Case(_) => ".c",
            Projection::Index(_) => ".i",
            Projection::Key(_) => ".k",
            Projection::RegistryKey(_) => ".r",
        });
    }
}

/// 一个位置的形状，单独拼一个串；与 [`fill_shape`] 对一个位置类输入的结果相同。
pub fn place_shape(place: &Place) -> String {
    let mut shape = String::new();
    push_place(&mut shape, place);
    shape
}

/// 操作的变体名。
pub fn operation(op: &Op) -> String {
    let debug = format!("{op:?}");
    debug
        .split(['(', ' ', '{'])
        .next()
        .unwrap_or("?")
        .to_owned()
}

/// 依次把这一步的位置类输入交给 `visit`，不复制名字。
///
/// 只有会解析位置的槽算进来：写、读、投影的基位置、调用的参数窗口、重叠门禁的位置。
/// 值操作数、实体号、键值不算。
pub fn each_place_input(op: &Op, mut visit: impl FnMut(&Id)) {
    use Op::*;
    match op {
        Field(_, src, _)
        | Case(_, src, _)
        | Index(_, src, _)
        | Key(_, src, _)
        | Read(_, src)
        | TryRead(_, src)
        | TakeLocal(_, src)
        | BorrowRead(_, src)
        | IntegerRepr(_, src)
        | OpenArray(_, src, _)
        | ProbePlace(_, src, ..)
        | ProbeIndex(_, src, _) => visit(src),
        Write(dst, _) | Put(dst, ..) | Remove(dst, _) | Insert(dst, ..) | Erase(dst, _)
        | Sort(dst) | Clear(dst) => visit(dst),
        AdvanceArray(cursor, ..)
        | AdvanceQuery(cursor, ..)
        | AdvanceInput(cursor, ..)
        | AdvanceFrozen(cursor, ..)
        | AdvanceEntity(_, cursor)
        | Row(_, cursor, _) => visit(cursor),
        Call(_, _, args) | Next(_, args) => args.values().for_each(&mut visit),
        Builtin(_, _, args, _) => args.iter().for_each(&mut visit),
        GuardInout(slots, _) => slots.iter().for_each(&mut visit),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn operand(root: Root, path: Vec<Projection>) -> Operand {
        Operand::Place(Place {
            root,
            path: path.into_iter().map(|step| (step, 0)).collect(),
        })
    }

    fn shape_of(op: &Op, slots: &Names<Operand>) -> String {
        let mut shape = String::new();
        fill_shape(&mut shape, op, slots);
        shape
    }

    #[test]
    fn shape_records_root_kind_and_projection_kinds_only() {
        let nested = Place {
            root: Root::Resource("terrain".into()),
            path: vec![
                (Projection::Field("cells".into()), 3),
                (Projection::Index(7), 4),
            ],
        };
        assert_eq!(place_shape(&nested), "R.f.i");
        // 字段名、资源名、下标值和见证都不进形状：换个名字还是同一个形状。
        let renamed = Place {
            root: Root::Resource("other".into()),
            path: vec![
                (Projection::Field("height".into()), 9),
                (Projection::Index(8), 10),
            ],
        };
        assert_eq!(place_shape(&renamed), "R.f.i");
        let mut slots = Names::new();
        slots.insert("p".to_owned(), operand(Root::Local(1, 2), vec![]));
        assert_eq!(shape_of(&Op::Read("v".into(), "p".into()), &slots), "L");
        assert_eq!(shape_of(&Op::Int("v".into(), 1), &slots), "-");
        let mut two = Names::new();
        two.insert("a".to_owned(), operand(Root::Resource("r".into()), vec![]));
        two.insert(
            "b".to_owned(),
            operand(Root::Component(3, "HP".into(), 4), vec![]),
        );
        assert_eq!(
            shape_of(
                &Op::Call(
                    "v".into(),
                    "callee".into(),
                    Names::from([
                        ("x".to_owned(), "a".to_owned()),
                        ("y".to_owned(), "b".to_owned()),
                    ]),
                ),
                &two
            ),
            "R+C"
        );
    }

    #[test]
    fn counts_group_by_region_operation_and_shape() {
        start();
        let read = Op::Read("v".into(), "p".into());
        let mut slots = Names::new();
        slots.insert("p".to_owned(), operand(Root::Resource("r".into()), vec![]));
        record(&"main".to_owned(), 0, &read, &slots);
        record(&"main".to_owned(), 0, &read, &slots);
        record(&"main".to_owned(), 1, &Op::Int("v".into(), 1), &slots);
        let counts = take();
        assert_eq!(
            serde_json::to_value(&counts).unwrap(),
            json!({"main": {"Int": {"-": 1}, "Read": {"R": 2}}})
        );
        assert_eq!(counts.total(), 3);
        assert_eq!(counts.by_operation()["Read"], 2);
        assert_eq!(counts.by_region()["main"], 3);
        assert!(!active());
    }

    #[test]
    fn phases_are_not_counted_separately() {
        // 带三相的调用只计一次：计的是"这一步执行了"。
        start();
        let call = Op::Call(
            "v".into(),
            "callee".into(),
            Names::from([("x".to_owned(), "arg".to_owned())]),
        );
        let mut slots = Names::new();
        slots.insert(
            "arg".to_owned(),
            operand(Root::Local(4, 5), vec![Projection::Field("f".into())]),
        );
        record(&"main".to_owned(), 0, &call, &slots);
        assert_eq!(
            serde_json::to_value(&take()).unwrap(),
            json!({"main": {"Call": {"L.f": 1}}})
        );
    }

    #[test]
    fn probing_a_position_reports_the_runtime_shape() {
        // PlaceProjection 只是执行形里探测的写法，形状看的是运行时位置。
        let op = Op::ProbePlace(
            "p".into(),
            "base".into(),
            crate::ir::PlaceProjection::Identity,
            "end:0".into(),
        );
        let mut slots = Names::new();
        slots.insert(
            "base".to_owned(),
            operand(
                Root::Component(6, "HP".into(), 8),
                vec![Projection::Case("some".into())],
            ),
        );
        start();
        record(&"main".to_owned(), 0, &op, &slots);
        assert_eq!(
            serde_json::to_value(&take()).unwrap(),
            json!({"main": {"ProbePlace": {"C.c": 1}}})
        );
    }

    #[test]
    fn mixed_place_and_value_call_args_do_not_leave_trailing_plus() {
        let mut slots = Names::new();
        slots.insert("a".to_owned(), operand(Root::Resource("r".into()), vec![]));
        slots.insert("b".to_owned(), Operand::Data(json!(42)));
        slots.insert(
            "c".to_owned(),
            operand(Root::Local(1, 2), vec![Projection::Field("x".into())]),
        );
        let call_trailing = Op::Call(
            "out".into(),
            "callee".into(),
            Names::from([
                ("x".to_owned(), "a".to_owned()),
                ("y".to_owned(), "b".to_owned()),
            ]),
        );
        assert_eq!(shape_of(&call_trailing, &slots), "R");
        let call_middle = Op::Call(
            "out".into(),
            "callee".into(),
            Names::from([
                ("x".to_owned(), "a".to_owned()),
                ("y".to_owned(), "b".to_owned()),
                ("z".to_owned(), "c".to_owned()),
            ]),
        );
        assert_eq!(shape_of(&call_middle, &slots), "R+L.f");
    }

    #[test]
    fn place_taking_builtins_report_their_place_shape() {
        let mut slots = Names::new();
        slots.insert(
            "arr".to_owned(),
            operand(Root::Resource("r".into()), vec![Projection::Field("xs".into())]),
        );
        slots.insert("val".to_owned(), Operand::Data(json!(7)));
        let push = Op::Builtin(
            "u".into(),
            crate::ir::Builtin::ArrayPush,
            vec!["arr".into(), "val".into()],
            false,
        );
        assert_eq!(shape_of(&push, &slots), "R.f");
        let abs = Op::Builtin(
            "out".into(),
            crate::ir::Builtin::Abs,
            vec!["val".into()],
            false,
        );
        assert_eq!(shape_of(&abs, &slots), "-");
    }
}
