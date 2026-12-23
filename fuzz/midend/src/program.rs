//! 按种子生成结构化的执行形程序。程序先是一棵语句树，缩小失败用例时删改这棵树再重新写出。
//!
//! 所有值槽在入口处初始化，位置槽在用之前当场取得，所以任意删改后仍能通过执行形检查。

use std::fmt::Write;

pub struct Random(u64);

impl Random {
    pub fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ 0x5bd1_e995)
    }

    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    pub fn below(&mut self, limit: u64) -> u64 {
        self.next() % limit
    }

    pub fn chance(&mut self, percent: u64) -> bool {
        self.below(100) < percent
    }

    pub fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len() as u64) as usize]
    }
}

/// 计数器的数值种类：槽名前缀、布局、比较与加减用哪种操作。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    I32,
    /// 带溢出检查的 u8。
    Narrow,
    /// 回绕的 u8：可能不终止，靠预算停下。
    Wrap,
}

impl Kind {
    fn prefix(self) -> &'static str {
        match self {
            Self::I32 => "i",
            Self::Narrow => "n",
            Self::Wrap => "w",
        }
    }
}

#[derive(Clone, Debug)]
pub enum Stmt {
    /// 若干条直线操作；`@` 开头的计费行写出时填上自己的位点。
    Ops(Vec<String>),
    If(String, Vec<Stmt>, Vec<Stmt>),
    Loop(Loop),
    /// 条件成立时跳出最内层循环；不在循环里时是空语句。
    Break(String),
}

#[derive(Clone, Debug)]
pub struct Loop {
    pub kind: Kind,
    pub start: i64,
    pub step: i64,
    pub limit: i64,
    /// 往下数：每圈减，数到不大于界为止。
    pub down: bool,
    /// 条件在循环尾，至少走一圈。
    pub bottom: bool,
    /// 循环头的条件不看计数器，看数据：分析得不到圈数，只能靠计数器自己的区间。
    pub blind: bool,
    pub body: Vec<Stmt>,
}

#[derive(Clone, Debug)]
pub struct Source {
    pub main: Vec<Stmt>,
    pub helpers: Vec<Vec<Stmt>>,
    pub owners: Vec<Option<&'static str>>,
    pub cells: Vec<i64>,
}

const DEPTH: usize = 3;
const VARS: u64 = 4;
const FIXED: usize = 8;

struct Generator<'a> {
    random: &'a mut Random,
    /// 当前各层循环的计数器种类。
    loops: Vec<Kind>,
    helpers: usize,
    statements: usize,
    /// 最近访问过的数组元素：常常再访问一次，读合并、存读转发和重复检查才有得做。
    recent: Vec<(&'static str, String)>,
    /// 只用原生后端支持的构造：不对资源数组插入、删除、排序。
    native: bool,
}

impl Generator<'_> {
    fn var(&mut self) -> String {
        format!("v{}", self.random.below(VARS))
    }

    /// 一个 i32 操作数：变量、外层 i32 计数器或小常量槽。
    fn operand(&mut self) -> String {
        let counters: Vec<usize> = (0..self.loops.len())
            .filter(|&depth| self.loops[depth] == Kind::I32)
            .collect();
        match self.random.below(10) {
            0..=3 if !counters.is_empty() => format!("i{}", self.random.pick(&counters)),
            0..=6 => self.var(),
            _ => format!("k{}", self.random.pick(&[0, 1, 2, 3, 7, 64])),
        }
    }

    /// 多半落在界内的下标：外层计数器或小常量，偶尔是任意变量。
    fn index(&mut self) -> String {
        let counters: Vec<usize> = (0..self.loops.len())
            .filter(|&depth| self.loops[depth] == Kind::I32)
            .collect();
        match self.random.below(20) {
            0 => self.operand(),
            1..=13 if !counters.is_empty() => format!("i{}", self.random.pick(&counters)),
            _ => format!("k{}", self.random.pick(&[0, 1, 2, 3])),
        }
    }

    fn condition(&mut self) -> Vec<String> {
        let (left, right) = (self.operand(), self.operand());
        match self.random.below(4) {
            0 => vec![format!(r#"Equal ["b","{left}","{right}",{}]"#, self.random.chance(50))],
            1 => {
                let op = self.random.pick(&["Eq", "Ne", "Lt", "Le", "Gt", "Ge"]);
                vec![format!(r#"Numeric ["b","{op}","{left}","{right}"]"#)]
            }
            _ => vec![format!(r#"Less ["b","{left}","{right}"]"#)],
        }
    }

    fn array(&mut self) -> &'static str {
        *self.random.pick(&["cells", "cells", "cells", "cells", "cells", "cells", "seen", "fixed"])
    }

    fn element(&mut self) -> Vec<String> {
        let (array, index) = if !self.recent.is_empty() && self.random.chance(45) {
            self.random.pick(&self.recent).clone()
        } else {
            (self.array(), self.index())
        };
        self.recent.push((array, index.clone()));
        if self.recent.len() > 3 {
            self.recent.remove(0);
        }
        let slot = if array == "fixed" { "fs" } else { "cs" };
        let mut ops = vec![
            r#"Resource ["g","grid"]"#.to_owned(),
            format!(r#"Field ["{slot}","g","{array}"]"#),
        ];
        if self.random.chance(15) {
            let ro = if array == "fixed" { "fr" } else { "cr" };
            ops.push(format!(r#"BorrowRead ["{ro}","{slot}"]"#));
        }
        ops.push(format!(r#"Index ["e","{slot}","{index}"]"#));
        ops
    }

    fn ops(&mut self) -> Vec<String> {
        match self.random.below(30) {
            0..=3 => {
                let (dst, left, right) = (self.var(), self.operand(), self.operand());
                vec![format!(r#"Add ["{dst}","{left}","{right}"]"#)]
            }
            4 => {
                let (dst, left, right) = (self.var(), self.operand(), self.operand());
                vec![format!(r#"Arithmetic32 ["{dst}","Sub","{left}","{right}"]"#)]
            }
            5 => {
                let (dst, left, right) = (self.var(), self.operand(), self.operand());
                vec![
                    format!(r#"Arithmetic32 ["{dst}","Mul","{left}","{right}"]"#),
                    format!(r#"Arithmetic32 ["{dst}","Rem","{dst}","k64"]"#),
                ]
            }
            6 => {
                let (dst, left) = (self.var(), self.operand());
                let op = self.random.pick(&["Div", "Rem"]);
                let right = if self.random.chance(6) { self.operand() } else { "k3".into() };
                vec![format!(r#"Arithmetic32 ["{dst}","{op}","{left}","{right}"]"#)]
            }
            7..=9 => (0..=self.random.below(3)).map(|_| "@Charge".to_owned()).collect(),
            10..=12 => {
                let mut ops = self.element();
                ops.push(format!(r#"Read ["{}","e"]"#, self.var()));
                ops
            }
            13 | 14 => {
                let mut ops = self.element();
                ops.push(format!(r#"Write ["e","{}"]"#, self.operand()));
                ops
            }
            15 => {
                let array = *self.random.pick(&["cells", "seen", "seen"]);
                let value = self.operand();
                vec![
                    r#"Resource ["g","grid"]"#.into(),
                    format!(r#"Field ["cs","g","{array}"]"#),
                    format!(r#"Builtin ["u","ArrayPush",["cs","{value}"],false]"#),
                ]
            }
            16 => {
                let array = *self.random.pick(&["cells", "seen"]);
                let value = self.var();
                vec![
                    r#"Resource ["g","grid"]"#.into(),
                    format!(r#"Field ["cs","g","{array}"]"#),
                    format!(r#"Builtin ["{value}","ArrayLength",["cs"],false]"#),
                ]
            }
            17 => {
                let array = *self.random.pick(&["seen", "seen", "seen", "seen", "seen", "cells"]);
                vec![
                    r#"Resource ["g","grid"]"#.into(),
                    format!(r#"Field ["cs","g","{array}"]"#),
                    r#"Clear "cs""#.into(),
                ]
            }
            18 => {
                let var = self.var();
                let tail = if self.random.chance(50) {
                    format!(r#"Read ["{var}","tp"]"#)
                } else {
                    format!(r#"Write ["tp","{var}"]"#)
                };
                vec![r#"Resource ["g","grid"]"#.into(), r#"Field ["tp","g","total"]"#.into(), tail]
            }
            19 => {
                // 记录整值写与字段读写混用。
                let (left, right, dst) = (self.operand(), self.operand(), self.var());
                let field = self.random.pick(&["left", "right"]);
                let mut ops = vec![
                    format!(r#"PackRecord ["pv",{{"left":"{left}","right":"{right}"}}]"#),
                    r#"Resource ["g","grid"]"#.into(),
                    r#"Field ["pp","g","pair"]"#.into(),
                ];
                if self.random.chance(60) {
                    ops.push(r#"Write ["pp","pv"]"#.into());
                }
                ops.push(format!(r#"Field ["e","pp","{field}"]"#));
                ops.push(format!(r#"Read ["{dst}","e"]"#));
                ops
            }
            20 => {
                let (value, other, dst) = (self.operand(), self.operand(), self.var());
                let mut ops = vec![format!(r#"Local ["lp","{value}"]"#)];
                if self.random.chance(70) {
                    ops.push(format!(r#"Write ["lp","{other}"]"#));
                }
                ops.push(format!(r#"Read ["{dst}","lp"]"#));
                ops
            }
            21 => {
                let (slot, op) = (self.random.below(2), self.random.pick(&["Add", "Sub", "Mul"]).to_owned());
                let kind = *self.random.pick(&["x", "y"]);
                vec![format!(r#"Numeric ["{kind}{slot}","{op}","{kind}{slot}","{kind}{}"]"#, self.random.below(3))]
            }
            22 => {
                let var = self.var();
                if self.random.chance(50) {
                    vec![format!(r#"Convert ["x0","{var}"]"#)]
                } else {
                    vec![format!(r#"Convert ["{var}","y{}"]"#, self.random.below(2))]
                }
            }
            23 => {
                // 改一个字段，再整份读回，经局部取出字段：祖先与后代的缓存都要跟着变。
                let (value, dst) = (self.operand(), self.var());
                let (written, read) = (self.random.pick(&["left", "right"]).to_owned(), *self.random.pick(&["left", "right"]));
                let whole = [r#"Read ["pv","pp"]"#.to_owned(), r#"Local ["pl","pv"]"#.into()];
                let mut ops = vec![r#"Resource ["g","grid"]"#.to_owned(), r#"Field ["pp","g","pair"]"#.into()];
                if self.random.chance(50) {
                    ops.extend(whole.clone());
                }
                ops.push(format!(r#"Field ["e","pp","{written}"]"#));
                ops.push(format!(r#"Write ["e","{value}"]"#));
                ops.extend(whole);
                ops.push(format!(r#"Field ["e","pl","{read}"]"#));
                ops.push(format!(r#"Read ["{dst}","e"]"#));
                ops
            }
            24 => {
                let array = *self.random.pick(&["cells", "seen"]);
                let (index, value) = (self.operand(), self.operand());
                let edit = match self.random.below(4) {
                    _ if self.native => r#"Clear "cs""#.into(),
                    0 | 1 => format!(r#"Insert ["cs","{index}","{value}"]"#),
                    2 => format!(r#"Erase ["cs","{index}"]"#),
                    _ => r#"Sort "cs""#.into(),
                };
                vec![r#"Resource ["g","grid"]"#.into(), format!(r#"Field ["cs","g","{array}"]"#), edit]
            }
            25 => {
                let op = *self.random.pick(&["Add", "Sub", "Mul", "Div"]);
                let (dst, left, right) = (self.random.below(2), self.random.below(4), self.random.below(4));
                vec![format!(r#"Numeric ["d{dst}","{op}","d{left}","d{right}"]"#)]
            }
            26 => {
                let var = self.var();
                if self.random.chance(60) {
                    let op = *self.random.pick(&["Eq", "Ne", "Lt", "Le", "Gt", "Ge"]);
                    let (left, right) = (self.random.below(4), self.random.below(4));
                    // 比较的结果经分支之外的路径流出：写进 u8 再转回来会更绕，这里直接留给后面的条件。
                    vec![
                        format!(r#"Numeric ["b","{op}","d{left}","d{right}"]"#),
                        r#"Resource ["g","grid"]"#.into(),
                        r#"Field ["bp","g","flag"]"#.into(),
                        r#"Write ["bp","b"]"#.into(),
                    ]
                } else {
                    vec![format!(r#"Convert ["d0","{var}"]"#)]
                }
            }
            27 | 28 => {
                // 读过一处，改动容器，可能再填回去，又读同一处：长度、有效性与值都不能沿用旧的。
                let array = *self.random.pick(&["cells", "seen"]);
                let index = self.random.below(2);
                let (first, second) = (self.var(), self.var());
                let read = |dst: &str| [format!(r#"Index ["e","cs","k{index}"]"#), format!(r#"Read ["{dst}","e"]"#)];
                let push = |value: String| format!(r#"Builtin ["u","ArrayPush",["cs","{value}"],false]"#);
                let mut ops = vec![r#"Resource ["g","grid"]"#.to_owned(), format!(r#"Field ["cs","g","{array}"]"#)];
                for _ in 0..self.random.below(3) {
                    ops.push(push(self.operand()));
                }
                ops.extend(read(&first));
                ops.push(match self.random.below(6) {
                    _ if self.native => r#"Clear "cs""#.into(),
                    0 => format!(r#"Erase ["cs","k{}"]"#, self.random.below(2)),
                    1 => r#"Sort "cs""#.into(),
                    2 => format!(r#"Insert ["cs","k0","{}"]"#, self.operand()),
                    _ => r#"Clear "cs""#.into(),
                });
                for _ in 0..self.random.below(4) {
                    ops.push(push(self.operand()));
                }
                ops.extend(read(&second));
                ops
            }
            _ if self.helpers > 0 => {
                let callee = self.random.below(self.helpers as u64);
                let (dst, a, c) = (self.var(), self.operand(), self.operand());
                vec![format!(r#"Call ["{dst}","f{callee}",{{"p0":"{a}","p1":"{c}"}}]"#)]
            }
            _ => vec!["@Charge".into()],
        }
    }

    fn block(&mut self, size: u64) -> Vec<Stmt> {
        (0..1 + self.random.below(size)).map(|_| self.statement()).collect()
    }

    fn statement(&mut self) -> Stmt {
        self.statements += 1;
        let crowded = self.statements > 40;
        let depth = self.loops.len();
        match self.random.below(20) {
            0..=4 if depth < DEPTH && !crowded => {
                let kind = *self.random.pick(&[Kind::I32, Kind::I32, Kind::I32, Kind::I32, Kind::Narrow, Kind::Wrap]);
                let long = depth == 0 && self.random.chance(40);
                let trips = if long { 20 + self.random.below(60) } else { self.random.below(9) } as i64;
                let step = *self.random.pick(&[1, 1, 1, 2, 3]);
                let down = self.random.chance(15);
                let start = if self.random.chance(75) { 0 } else { self.random.below(5) as i64 };
                let (start, limit) = if down { (start + trips * step, start) } else { (start, start + trips * step - self.random.below(step as u64) as i64) };
                let clamp = |value: i64| if kind == Kind::I32 { value } else { value.clamp(0, 255) };
                self.loops.push(kind);
                let body = self.block(if depth == 0 { 5 } else { 3 });
                self.loops.pop();
                Stmt::Loop(Loop {
                    kind,
                    start: clamp(start),
                    step,
                    limit: clamp(limit),
                    down,
                    bottom: self.random.chance(20),
                    blind: self.random.chance(6),
                    body,
                })
            }
            5 | 6 if !crowded => {
                let condition = self.condition().remove(0);
                let then = self.block(3);
                let other = if self.random.chance(50) { self.block(2) } else { vec![] };
                Stmt::If(condition, then, other)
            }
            7 if depth > 0 => Stmt::Break(self.condition().remove(0)),
            _ => Stmt::Ops(self.ops()),
        }
    }
}

pub fn generate(seed: u64, native: bool) -> Source {
    let mut random = Random::new(seed);
    let count = random.below(3) as usize;
    let mut helpers = vec![];
    for index in 0..count {
        // 只调用编号更小的函数，调用图无环。
        let mut generator = Generator { random: &mut random, loops: vec![], helpers: index, statements: 25, recent: vec![], native };
        helpers.push(generator.block(5));
    }
    let main = Generator { random: &mut random, loops: vec![], helpers: count, statements: 0, recent: vec![], native }.block(8);
    let owners = (0..=count).map(|_| *random.pick(&[None, None, Some("mod")])).collect();
    let length = *random.pick(&[3, 8, 64, 64, 80, 80, 240]);
    let cells = (0..length).map(|_| random.below(9) as i64 - 2).collect();
    Source { main, helpers, owners, cells }
}

struct Writer {
    text: String,
    label: String,
    ordinal: usize,
    labels: usize,
    prefix: String,
    /// 各层循环的出口标号。
    exits: Vec<String>,
}

fn fails(op: &str) -> bool {
    let name = op.split(' ').next().unwrap();
    !matches!(
        name,
        "Int" | "Const" | "Less" | "Equal" | "Jump" | "Branch" | "Return" | "Resource" | "Local"
            | "BorrowRead" | "PackRecord" | "Copy"
    )
}

impl Writer {
    fn op(&mut self, op: &str) {
        let op = match op {
            "@Charge" => format!(r#"Charge {{"node":"{}","ordinal":{}}}"#, self.label, self.ordinal),
            other => other.to_owned(),
        };
        let mark = if fails(&op) { '!' } else { '-' };
        writeln!(self.text, "{}:{} {mark} {op}", self.label, self.ordinal).unwrap();
        // 调用里含门禁与计费，占三个序号。
        self.ordinal += if op.starts_with("Call ") { 3 } else { 1 };
    }

    fn fresh(&mut self) -> String {
        self.labels += 1;
        format!("{}{}", self.prefix, self.labels)
    }

    fn start(&mut self, label: &str) {
        self.label = label.to_owned();
        self.ordinal = 0;
    }

    fn block(&mut self, stmts: &[Stmt]) {
        for stmt in stmts {
            self.stmt(stmt);
        }
    }

    fn stmt(&mut self, stmt: &Stmt) {
        match stmt {
            Stmt::Ops(ops) => ops.iter().for_each(|op| self.op(op)),
            Stmt::If(condition, then, other) => {
                let (yes, no, end) = (self.fresh(), self.fresh(), self.fresh());
                self.op(condition);
                self.op(&format!(r#"Branch ["b","{yes}:0","{no}:0"]"#));
                self.start(&yes);
                self.block(then);
                self.op(&format!(r#"Jump "{end}:0""#));
                self.start(&no);
                self.block(other);
                self.op(&format!(r#"Jump "{end}:0""#));
                self.start(&end);
            }
            Stmt::Break(condition) => {
                let Some(exit) = self.exits.last().cloned() else { return };
                let next = self.fresh();
                self.op(condition);
                self.op(&format!(r#"Branch ["b","{exit}:0","{next}:0"]"#));
                self.start(&next);
            }
            Stmt::Loop(item) => {
                let (head, body, end) = (self.fresh(), self.fresh(), self.fresh());
                let depth = self.exits.len();
                let counter = format!("{}{depth}", item.kind.prefix());
                let slot = |name: &str| format!("{}{name}{depth}", item.kind.prefix());
                let (limit, step) = (slot("l"), slot("s"));
                self.op(&format!(r#"Const ["{counter}",{}]"#, item.start));
                self.op(&format!(r#"Const ["{limit}",{}]"#, item.limit));
                self.op(&format!(r#"Const ["{step}",{}]"#, item.step));
                let (left, right) = if item.down { (&limit, &counter) } else { (&counter, &limit) };
                let test = if item.blind {
                    r#"Less ["b","v0","k64"]"#.to_owned()
                } else {
                    format!(r#"Numeric ["b","Lt","{left}","{right}"]"#)
                };
                let advance = format!(r#"Numeric ["{counter}","{}","{counter}","{step}"]"#, if item.down { "Sub" } else { "Add" });
                self.op(&format!(r#"Jump "{head}:0""#));
                self.start(&head);
                self.exits.push(end.clone());
                if item.bottom {
                    self.block(&item.body);
                    self.op(&advance);
                    self.op(&test);
                    self.op(&format!(r#"Branch ["b","{body}:0","{end}:0"]"#));
                    self.start(&body);
                } else {
                    self.op(&test);
                    self.op(&format!(r#"Branch ["b","{body}:0","{end}:0"]"#));
                    self.start(&body);
                    self.block(&item.body);
                    self.op(&advance);
                }
                self.op(&format!(r#"Back "{head}:0""#));
                self.exits.pop();
                self.start(&end);
            }
        }
    }
}

impl Source {
    pub fn text(&self) -> String {
        let cells = self.cells.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
        let fixed = (0..FIXED).map(|value| value.to_string()).collect::<Vec<_>>().join(",");
        let mut text = format!(
            r#"{{"session":"fuzz","entry":"main","layouts":{{"Ints":{{"Array":"i32"}},"Fixed":{{"FixedArray":["i32",{FIXED}]}},"Pair":{{"Record":{{"left":"i32","right":"i32"}}}},"Grid":{{"Record":{{"cells":"Ints","fixed":"Fixed","flag":"bool","pair":"Pair","seen":"Ints","total":"i32"}}}},"bool":"Bool","f64":{{"Number":"F64"}},"i32":"I32","narrow":{{"Number":{{"Integer":{{"bits":8,"signed":false,"overflow":"Check"}}}}}},"wrap":{{"Number":{{"Integer":{{"bits":8,"signed":false,"overflow":"Wrap"}}}}}},"unit":{{"Record":{{}}}}}},"resources":{{"grid":["Grid",{{"cells":[{cells}],"fixed":[{fixed}],"flag":false,"pair":{{"left":1,"right":2}},"seen":[],"total":0}}]}},"components":{{}},"installed":[],"before_resume":null,"budget":4096,"fuel":4096}}
"#
        );
        for (index, body) in self.helpers.iter().enumerate() {
            text += &region(&format!("f{index}"), true, self.owners[index], body);
        }
        text += &region("main", false, *self.owners.last().unwrap(), &self.main);
        text
    }
}

fn region(name: &str, params: bool, owner: Option<&str>, body: &[Stmt]) -> String {
    let mut slots = vec![];
    let mut slot = |name: String, ty: &str| slots.push(format!(r#""{name}":{ty}"#));
    let value = |layout: &str| format!(r#"{{"Value":"{layout}"}}"#);
    let inout = |layout: &str| format!(r#"{{"Inout":"{layout}"}}"#);
    let mut setup = vec![];
    for index in 0..VARS {
        slot(format!("v{index}"), &value("i32"));
        if params && index < 2 {
            setup.push(format!(r#"Copy ["v{index}","p{index}"]"#));
        } else {
            setup.push(format!(r#"Int ["v{index}",{index}]"#));
        }
    }
    for number in [0, 1, 2, 3, 7, 64] {
        slot(format!("k{number}"), &value("i32"));
        setup.push(format!(r#"Int ["k{number}",{number}]"#));
    }
    for (kind, layout) in [("x", "narrow"), ("y", "wrap")] {
        for index in 0..3 {
            slot(format!("{kind}{index}"), &value(layout));
            setup.push(format!(r#"Const ["{kind}{index}",{}]"#, index * 5 + 1));
        }
    }
    // 0.0、1.5、-0.0、NaN 的位模式；后两个只读不写。
    for (index, bits) in [0u64, 0x3ff8_0000_0000_0000, 1 << 63, 0x7ff8_0000_0000_0000].into_iter().enumerate() {
        slot(format!("d{index}"), &value("f64"));
        setup.push(format!(r#"Const ["d{index}",{bits}]"#));
    }
    for depth in 0..DEPTH {
        for (prefix, layout) in [("i", "i32"), ("n", "narrow"), ("w", "wrap")] {
            for part in ["", "l", "s"] {
                slot(format!("{prefix}{part}{depth}"), &value(layout));
                setup.push(format!(r#"Const ["{prefix}{part}{depth}",0]"#));
            }
        }
    }
    slot("b".into(), &value("bool"));
    slot("u".into(), &value("unit"));
    slot("pv".into(), &value("Pair"));
    for (name, layout) in [("g", "Grid"), ("cs", "Ints"), ("fs", "Fixed"), ("e", "i32"), ("tp", "i32"), ("lp", "i32"), ("bp", "bool"), ("pp", "Pair"), ("pl", "Pair")] {
        slot(name.into(), &inout(layout));
    }
    slot("cr".into(), r#"{"ReadOnly":"Ints"}"#);
    slot("fr".into(), r#"{"ReadOnly":"Fixed"}"#);
    let signature = if params { r#"[["p0",{"Value":"i32"}],["p1",{"Value":"i32"}]]"# } else { "[]" };
    let owner = owner.map_or("null".to_owned(), |owner| format!("{owner:?}"));
    let mut writer = Writer {
        text: format!(
            "region {name} {{\"signature\":{{\"params\":{signature},\"result\":\"i32\"}},\"slots\":{{{}}},\"owner\":{owner},\"lower\":null}}\n",
            slots.join(",")
        ),
        label: format!("{name}_in"),
        ordinal: 0,
        labels: 0,
        prefix: format!("{name}_"),
        exits: vec![],
    };
    setup.iter().for_each(|op| writer.op(op));
    writer.block(body);
    writer.op(r#"Return "v0""#);
    writer.text
}

/// 语句树的全部一步缩小：删一条语句、把结构换成它的内容、去掉一条直线操作组里的后半、减少圈数。
pub fn smaller(source: &Source) -> Vec<Source> {
    fn blocks(stmts: &[Stmt]) -> Vec<Vec<Stmt>> {
        let mut out = vec![];
        if stmts.len() > 3 {
            out.push(stmts[stmts.len() / 2..].to_vec());
            out.push(stmts[..stmts.len() / 2].to_vec());
        }
        for (index, stmt) in stmts.iter().enumerate() {
            let with = |new: Vec<Stmt>| {
                let mut next = stmts.to_vec();
                next.splice(index..=index, new);
                next
            };
            out.push(with(vec![]));
            match stmt {
                Stmt::Ops(ops) if ops.iter().all(|op| op == "@Charge") && ops.len() > 1 => {
                    out.push(with(vec![Stmt::Ops(ops[1..].to_vec())]));
                }
                Stmt::Ops(_) | Stmt::Break(_) => {}
                Stmt::If(condition, then, other) => {
                    out.push(with(then.clone()));
                    out.push(with(other.clone()));
                    out.extend(blocks(then).into_iter().map(|then| with(vec![Stmt::If(condition.clone(), then, other.clone())])));
                    out.extend(blocks(other).into_iter().map(|other| with(vec![Stmt::If(condition.clone(), then.clone(), other)])));
                }
                Stmt::Loop(item) => {
                    for body in blocks(&item.body) {
                        out.push(with(vec![Stmt::Loop(Loop { body, ..item.clone() })]));
                    }
                    if !item.down && item.limit > item.start + 1 {
                        for limit in [(item.start + item.limit) / 2, item.limit - 1] {
                            out.push(with(vec![Stmt::Loop(Loop { limit, ..item.clone() })]));
                        }
                    }
                }
            }
        }
        out
    }
    let mut out: Vec<Source> = blocks(&source.main).into_iter().map(|main| Source { main, ..source.clone() }).collect();
    for index in 0..source.helpers.len() {
        for body in blocks(&source.helpers[index]) {
            let mut next = source.clone();
            next.helpers[index] = body;
            out.push(next);
        }
    }
    if source.cells.len() > 1 {
        out.push(Source { cells: source.cells[..source.cells.len() / 2].to_vec(), ..source.clone() });
    }
    out
}
