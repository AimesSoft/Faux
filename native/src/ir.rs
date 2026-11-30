use std::{
    collections::BTreeMap,
    fmt::{self, Write},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Ty {
    I(u16),
    F32,
    F64,
    Ptr,
}
impl fmt::Display for Ty {
    fn fmt(&self, out: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::I(n) => write!(out, "i{n}"),
            Self::F32 => out.write_str("float"),
            Self::F64 => out.write_str("double"),
            Self::Ptr => out.write_str("ptr"),
        }
    }
}
#[derive(Clone)]
pub struct Val {
    pub(crate) ty: Ty,
    name: String,
    origin: Option<(usize, usize)>,
    owner: usize,
}
pub fn int(width: u16, value: i128) -> Val {
    assert!(
        (1..=128).contains(&width)
            && (width == 128
                || if value < 0 {
                    value >= -(1i128 << (width - 1))
                } else {
                    (value as u128) < (1u128 << width)
                }),
        "整数字面量越界"
    );
    Val {
        ty: Ty::I(width),
        name: value.to_string(),
        origin: None,
        owner: 0,
    }
}
pub fn null() -> Val {
    Val {
        ty: Ty::Ptr,
        name: "null".into(),
        origin: None,
        owner: 0,
    }
}
#[derive(Default)]
struct Block {
    lines: Vec<String>,
    uses: Vec<(usize, usize, usize)>,
    edges: Option<Vec<usize>>,
}
pub struct Sig(pub Ty, pub Vec<Ty>);
pub struct Module {
    defs: Vec<Fun>,
    external: BTreeMap<String, (Ty, Vec<Ty>)>,
}
impl Default for Module {
    fn default() -> Self {
        Self {
            defs: vec![],
            external: BTreeMap::new(),
        }
    }
}
impl Module {
    pub fn add(&mut self, fun: Fun) {
        self.defs.push(fun);
    }
    pub fn declare(&mut self, name: &str, sig: Sig) {
        ident(name);
        let sig = (sig.0, sig.1);
        if let Some(old) = self.external.insert(name.into(), sig.clone()) {
            assert_eq!(old, sig, "外部签名冲突");
        }
    }
    pub fn finish(self) -> String {
        let mut symbols = self.external.clone();
        let mut text = String::new();
        for (name, (ret, args)) in self.external {
            writeln!(
                text,
                "declare {ret} @{name}({})",
                args.iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            )
            .unwrap();
        }
        for fun in &self.defs {
            assert!(
                symbols
                    .insert(fun.name.clone(), (fun.sig.0, fun.sig.1.clone()))
                    .is_none(),
                "重复定义"
            );
        }
        for fun in self.defs {
            for (name, sig) in &fun.calls {
                assert_eq!(symbols.get(name), Some(sig), "目标签名不符");
            }
            text += &fun.finish();
        }
        text
    }
}
pub struct Fun {
    name: String,
    sig: Sig,
    blocks: Vec<Block>,
    at: usize,
    next: usize,
    owner: usize,
    calls: BTreeMap<String, (Ty, Vec<Ty>)>,
    fault_fields: Vec<(Cell, Val)>,
    no_jump_tables: bool,
}
static IDS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(1);
fn ident(s: &str) {
    assert!(
        s.starts_with(|c: char| c.is_ascii_alphabetic())
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'.'),
        "非法符号名"
    );
}
impl Fun {
    pub fn new(name: &str, sig: Sig) -> Self {
        ident(name);
        Self {
            name: name.into(),
            sig,
            blocks: vec![Block::default()],
            at: 0,
            next: 0,
            owner: IDS.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            calls: BTreeMap::new(),
            fault_fields: Vec::new(),
            no_jump_tables: false,
        }
    }
    pub fn no_jump_tables(&mut self) {
        self.no_jump_tables = true;
    }
    pub fn arg(&self, index: usize) -> Val {
        Val {
            ty: self.sig.1[index],
            name: format!("%a{index}"),
            origin: None,
            owner: self.owner,
        }
    }
    pub fn block(&mut self) -> usize {
        self.blocks.push(Block::default());
        self.blocks.len() - 1
    }
    pub fn enter(&mut self, block: usize) {
        self.at = block;
    }
    fn line(&mut self, text: String, uses: &[&Val]) {
        let block = &mut self.blocks[self.at];
        assert!(block.edges.is_none(), "终结后仍有指令");
        for val in uses {
            assert!(val.owner == 0 || val.owner == self.owner, "跨函数的 SSA 值");
            if let Some((src, pos)) = val.origin {
                block.uses.push((src, pos, block.lines.len()));
            }
        }
        block.lines.push(text);
    }
    fn emit(&mut self, ty: Ty, text: String, uses: &[&Val]) -> Val {
        let name = format!("%v{}", self.next);
        self.next += 1;
        let origin = Some((self.at, self.blocks[self.at].lines.len()));
        self.line(format!("{name} = {text}"), uses);
        Val {
            ty,
            name,
            origin,
            owner: self.owner,
        }
    }
    pub fn bin(&mut self, op: &str, left: &Val, right: &Val) -> Val {
        assert_eq!(left.ty, right.ty, "运算类型不同");
        assert!(
            match left.ty {
                Ty::I(_) => matches!(
                    op,
                    "add"
                        | "sub"
                        | "mul"
                        | "sdiv"
                        | "udiv"
                        | "srem"
                        | "urem"
                        | "ashr"
                        | "lshr"
                        | "shl"
                        | "and"
                        | "or"
                        | "xor"
                ),
                Ty::F32 | Ty::F64 => matches!(op, "fadd" | "fsub" | "fmul" | "fdiv" | "frem"),
                _ => false,
            },
            "非法二元操作"
        );
        self.emit(
            left.ty,
            format!("{op} {} {}, {}", left.ty, left.name, right.name),
            &[left, right],
        )
    }
    pub fn cmp(&mut self, op: &str, left: &Val, right: &Val) -> Val {
        assert!(
            left.ty == right.ty
                && (left.ty == Ty::Ptr && matches!(op, "eq" | "ne")
                    || matches!(left.ty, Ty::I(_))
                        && matches!(
                            op,
                            "eq" | "ne"
                                | "slt"
                                | "sgt"
                                | "sle"
                                | "sge"
                                | "ult"
                                | "ugt"
                                | "ule"
                                | "uge"
                        )),
            "比较类型不符"
        );
        self.emit(
            Ty::I(1),
            format!("icmp {op} {} {}, {}", left.ty, left.name, right.name),
            &[left, right],
        )
    }
    pub fn float_cmp(&mut self, op: &str, left: &Val, right: &Val) -> Val {
        assert!(
            matches!(left.ty, Ty::F32 | Ty::F64)
                && left.ty == right.ty
                && matches!(op, "oeq" | "une" | "olt" | "ole" | "ogt" | "oge"),
            "浮点比较类型不符"
        );
        self.emit(
            Ty::I(1),
            format!("fcmp {op} {} {}, {}", left.ty, left.name, right.name),
            &[left, right],
        )
    }
    pub fn cast(&mut self, op: &str, val: &Val, to: Ty) -> Val {
        use Ty::*;
        assert!(
            match (val.ty, to) {
                (I(a), I(b)) => matches!(op, "sext" | "zext") && a < b || op == "trunc" && a > b,
                (F32, F64) => op == "fpext",
                (Ptr, I(64)) => op == "ptrtoint",
                (F64, F32) => op == "fptrunc",
                (I(_), F32 | F64) => matches!(op, "sitofp" | "uitofp"),
                (I(64), Ptr) => op == "inttoptr",
                _ => false,
            },
            "转换类型不符"
        );
        self.emit(to, format!("{op} {} {} to {to}", val.ty, val.name), &[val])
    }
    pub fn select(&mut self, cond: &Val, yes: &Val, no: &Val) -> Val {
        assert!(cond.ty == Ty::I(1) && yes.ty == no.ty, "选择类型不符");
        self.emit(
            yes.ty,
            format!(
                "select i1 {}, {} {}, {} {}",
                cond.name, yes.ty, yes.name, no.ty, no.name
            ),
            &[cond, yes, no],
        )
    }
    pub fn slot(&mut self, ty: Ty) -> Cell {
        Cell {
            ptr: self.emit(Ty::Ptr, format!("alloca {ty}"), &[]),
            ty,
        }
    }
    pub fn bits(&mut self, value: &Val, to: Ty) -> Val {
        assert!(
            matches!(
                (value.ty, to),
                (Ty::I(32), Ty::F32)
                    | (Ty::F32, Ty::I(32))
                    | (Ty::I(64), Ty::F64)
                    | (Ty::F64, Ty::I(64))
            ),
            "位转换宽度不同"
        );
        self.emit(
            to,
            format!("bitcast {} {} to {to}", value.ty, value.name),
            &[value],
        )
    }
    pub fn output(&self, index: usize, ty: Ty) -> Cell {
        let ptr = self.arg(index);
        assert_eq!(ptr.ty, Ty::Ptr, "输出不是指针");
        Cell { ptr, ty }
    }
    pub fn offset(&mut self, base: &Val, index: &Val) -> Cell {
        assert!(
            base.ty == Ty::Ptr && index.ty == Ty::I(64),
            "字槽地址类型不符"
        );
        Cell {
            ptr: self.emit(
                Ty::Ptr,
                format!("getelementptr i64, ptr {}, i64 {}", base.name, index.name),
                &[base, index],
            ),
            ty: Ty::I(64),
        }
    }
    pub fn byte_offset(&mut self, base: &Val, index: &Val, ty: Ty) -> Cell {
        assert!(base.ty == Ty::Ptr && index.ty == Ty::I(64), "字节地址类型不符");
        Cell {
            ptr: self.emit(
                Ty::Ptr,
                format!("getelementptr i8, ptr {}, i64 {}", base.name, index.name),
                &[base, index],
            ),
            ty,
        }
    }
    pub fn words(&mut self, count: usize) -> Val {
        self.emit(Ty::Ptr, format!("alloca i64, i64 {count}"), &[])
    }
    pub fn indirect(&mut self, target: &Val, sig: &Sig, args: &[&Val]) -> Val {
        assert!(
            target.ty == Ty::Ptr && sig.1 == args.iter().map(|arg| arg.ty).collect::<Vec<_>>(),
            "外部入口签名不符"
        );
        let mut uses = vec![target];
        uses.extend(args);
        self.emit(
            sig.0,
            format!(
                "call {} {}({})",
                sig.0,
                target.name,
                args.iter()
                    .map(|arg| format!("{} {}", arg.ty, arg.name))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            &uses,
        )
    }
    pub fn read(&mut self, cell: &Cell) -> Val {
        self.emit(
            cell.ty,
            format!("load {}, ptr {}", cell.ty, cell.ptr.name),
            &[&cell.ptr],
        )
    }
    pub fn store(&mut self, cell: &Cell, val: &Val) {
        assert_eq!(val.ty, cell.ty, "槽类型不符");
        self.line(
            format!("store {} {}, ptr {}", val.ty, val.name, cell.ptr.name),
            &[val, &cell.ptr],
        );
    }
    pub fn call(&mut self, name: &str, sig: &Sig, args: &[&Val]) -> Val {
        ident(name);
        assert_eq!(
            sig.1,
            args.iter().map(|v| v.ty).collect::<Vec<_>>(),
            "调用签名不符"
        );
        let ty = (sig.0, sig.1.clone());
        if let Some(old) = self.calls.insert(name.into(), ty.clone()) {
            assert_eq!(old, ty, "符号签名冲突");
        }
        self.emit(
            sig.0,
            format!(
                "call {} @{name}({})",
                sig.0,
                args.iter()
                    .map(|v| format!("{} {}", v.ty, v.name))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            args,
        )
    }
    pub fn jump(&mut self, to: usize) {
        self.line(format!("br label %b{to}"), &[]);
        self.blocks[self.at].edges = Some(vec![to]);
    }
    pub fn branch(&mut self, cond: &Val, yes: usize, no: usize) {
        assert_eq!(cond.ty, Ty::I(1), "分支条件不是布尔");
        self.line(
            format!("br i1 {}, label %b{yes}, label %b{no}", cond.name),
            &[cond],
        );
        self.blocks[self.at].edges = Some(vec![yes, no]);
    }
    pub fn fault_site(&mut self, fields: Vec<(Cell, Val)>) {
        self.fault_fields = fields;
    }
    pub fn fault_fields(&self) -> &[(Cell, Val)] {
        &self.fault_fields
    }
    pub fn fail(&mut self, status: i32) {
        for (cell, value) in self.fault_fields.clone() {
            self.store(&cell, &value);
        }
        self.ret(&int(32, status.into()));
    }
    pub fn ret(&mut self, val: &Val) {
        assert_eq!(val.ty, self.sig.0, "返回类型不符");
        self.line(format!("ret {} {}", val.ty, val.name), &[val]);
        self.blocks[self.at].edges = Some(vec![]);
    }
    pub fn finish(self) -> String {
        let n = self.blocks.len();
        let mut pred = vec![vec![]; n];
        for (idx, b) in self.blocks.iter().enumerate() {
            for &to in b.edges.as_ref().expect("块未终结") {
                assert!(to < n && to != 0, "非法后继");
                pred[to].push(idx);
            }
        }
        let mut seen = vec![false; n];
        let mut postorder = Vec::with_capacity(n);
        let mut stack = vec![(0usize, 0usize)];
        seen[0] = true;
        while let Some((i, next_edge)) = stack.last_mut() {
            let i = *i;
            let edges = self.blocks[i].edges.as_ref().unwrap();
            if *next_edge < edges.len() {
                let to = edges[*next_edge];
                *next_edge += 1;
                if !seen[to] {
                    seen[to] = true;
                    stack.push((to, 0));
                }
            } else {
                postorder.push(i);
                stack.pop();
            }
        }
        assert_eq!(postorder.len(), n, "存在不可达块");
        postorder.reverse();
        let rpo = postorder;
        let words = n.div_ceil(64);
        let mut dom = vec![vec![!0u64; words]; n];
        dom[0].fill(0);
        dom[0][0] = 1;
        let mut scratch = vec![0u64; words];
        loop {
            let mut changed = false;
            for &i in &rpo[1..] {
                let first = pred[i][0];
                scratch.copy_from_slice(&dom[first]);
                for &p in &pred[i][1..] {
                    for (dst, &src) in scratch.iter_mut().zip(&dom[p]) {
                        *dst &= src;
                    }
                }
                scratch[i / 64] |= 1u64 << (i % 64);
                if dom[i] != scratch {
                    dom[i].copy_from_slice(&scratch);
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        let mut text = format!(
            "define {} @{}({}){} {{\n",
            self.sig.0,
            self.name,
            self.sig
                .1
                .iter()
                .enumerate()
                .map(|(i, t)| format!("{t} %a{i}"))
                .collect::<Vec<_>>()
                .join(", "),
            if self.no_jump_tables {
                " \"no-jump-tables\"=\"true\""
            } else {
                ""
            },
        );
        for (i, block) in self.blocks.iter().enumerate() {
            for &(src, pos, use_pos) in &block.uses {
                assert!(
                    (dom[i][src / 64] & (1u64 << (src % 64))) != 0 && (src != i || pos < use_pos),
                    "定义不支配使用"
                );
            }
            writeln!(text, "b{i}:").unwrap();
            for line in &block.lines {
                writeln!(text, "  {line}").unwrap();
            }
        }
        text.push_str("}\n");
        text
    }
}
#[derive(Clone)]
pub struct Cell {
    ptr: Val,
    ty: Ty,
}
impl Cell {
    pub fn address(&self) -> &Val {
        &self.ptr
    }
}
