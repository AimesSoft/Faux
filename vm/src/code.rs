mod transfer;
pub use transfer::PreparedCode;
use faux_exec::{
    abi::{Names, QueryAccess, Ty},
    ir::{Builtin, Config, IntArithmetic, Op, Program, Site},
    number::NumericOp,
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, rc::Rc};

pub(crate) type Reg = usize;
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) enum Register {
    Word(usize, WordLayout),
    Side(usize),
}
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) enum WordLayout {
    Int,
    Bool,
    BoolObject,
    Signed32,
    Signed,
    Unsigned,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct RegisterLayout {
    pub entries: Vec<Register>,
    pub words: usize,
    pub sides: usize,
}
/// 执行形槽类型在字节码里是否放进字寄存器，及字的解释。
pub(crate) fn word_layout(ty: &Ty, cfg: &Config) -> Option<WordLayout> {
    use faux_exec::{abi::Layout, number::Number};
    match ty {
        Ty::Value(key) => match &cfg.layouts[key] {
            Layout::I32 if key == "i32" => Some(WordLayout::Int),
            Layout::I32 => Some(WordLayout::Signed32),
            Layout::Bool if key == "bool" => Some(WordLayout::Bool),
            Layout::Bool => Some(WordLayout::BoolObject),
            Layout::I64 | Layout::Number(Number::Fix | Number::Integer { signed: true, .. }) => Some(WordLayout::Signed),
            Layout::Entity | Layout::Snapshot | Layout::Number(_) => Some(WordLayout::Unsigned),
            _ => None,
        },
        _ => None,
    }
}
impl RegisterLayout {
    fn new(slots: &[(&String, &Ty)], cfg: &Config) -> Self {
        let (mut words, mut sides) = (0, 0);
        let entries = slots.iter().map(|(_, ty)| {
            let word = word_layout(ty, cfg);
            if let Some(word) = word {
                words += 1;
                Register::Word(words - 1, word)
            } else {
                sides += 1;
                Register::Side(sides - 1)
            }
        }).collect();
        Self { entries, words, sides }
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) enum Project {
    Identity,
    Field(String),
    Case(String),
    Index(Reg),
    Key(Reg),
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) enum Ins {
    Literal(Reg, serde_json::Value),
    Record(Reg, Vec<(String, Reg)>),
    MulImm(Reg, Reg, i32),
    RemImm(Reg, Reg, i32),
    Spawn(String, Reg),
    SpawnEntity(Reg),
    DestroyEntity(Reg),
    Attach(Reg, String, Reg),
    DetachEntity(Reg, String),
    EntityComponent(Reg, Reg, String, bool, Option<usize>),
    ProbeComponent(Reg, Reg, String),
    OpenEntities(Reg, Vec<String>),
    AdvanceEntity(Reg, Reg),
    OpenQuery(Reg, Vec<(String, QueryAccess)>, bool),
    AdvanceQuery(Reg, Vec<Option<Reg>>, usize),
    ProbeIndex(Reg, Reg, Reg),
    OpenArray(Reg, Reg, bool),
    AdvanceArray(Reg, Reg, usize),
    OpenFrozen(Reg, String, std::rc::Rc<[serde_json::Value]>),
    AdvanceFrozen(Reg, Option<Reg>, usize),
    OpenInputs(Reg, String),
    AdvanceInput(Reg, Option<Reg>, usize),
    Emit(String, Reg),
    Events(Reg, String),
    RegistryLookup(Reg, Reg, Names<serde_json::Value>),
    DestroyRow(Reg),
    Fixed(Fixed, Reg, Reg, Reg),
    Start {
        dst: Reg,
        target: usize,
        args: Vec<(Reg, Reg)>,
    },
    Queue(usize, Vec<(Reg, Reg)>, Option<Reg>),
    Int(Reg, i32),
    /// 执行形常量：值按目标槽的布局解释，装载时已由执行形校验检查过。
    Const(Reg, serde_json::Value),
    Add(Reg, Reg, Reg),
    Add64(Reg, Reg, Reg),
    Adjust(Reg, Reg, [Option<String>; 4], #[serde(default)] Vec<(Reg, faux_exec::number::Adjustment<String>)>),
    Arithmetic32(Reg, IntArithmetic, Reg, Reg),
    Numeric(Reg, NumericOp, Reg, Reg),
    Convert(Reg, Reg),
    Equal(Reg, Reg, Reg, bool),
    Mark,
    Charge,
    ChargeNext,
    GuardInout(Vec<Reg>, bool),
    Builtin(Reg, Builtin, Vec<Reg>, bool),
    ExternCall(Reg, String, Vec<Reg>, bool),
    Todo,
    Snapshot(Reg),
    PackSum(Reg, String, Reg),
    IsCase(Reg, Reg, String),
    ReadOnlyLocal(Reg, Reg),
    TakeLocal(Reg, Reg),
    BorrowRead(Reg, Reg),
    IntegerRepr(Reg, Reg),
    ProbePlace(Reg, Reg, Project, usize),
    Less(Reg, Reg, Reg),
    Copy(Reg, Reg),
    Move(Reg, Reg),
    Local(Reg, Reg),
    Resource(Reg, String),
    Component(Reg, u64, String),
    Field(Reg, Reg, String),
    Case(Reg, Reg, String),
    Index(Reg, Reg, Reg),
    Key(Reg, Reg, Reg),
    KeyPlace(Reg, Reg, Reg),
    Read(Reg, Reg),
    TryRead(Reg, Reg),
    Write(Reg, Reg),
    Put(Reg, Reg, Reg),
    Remove(Reg, Reg),
    Insert(Reg, Reg, Reg),
    Erase(Reg, Reg),
    Sort(Reg),
    Clear(Reg),
    Install(u64, String, Reg),
    Detach(u64, String),
    Open(Reg, String),
    Row(Reg, Reg, usize),
    Enter {
        dst: Reg,
        target: usize,
        layer: bool,
        args: Vec<(Reg, Reg)>,
    },
    Yield(usize),
    Return(Reg),
    Jump(usize),
    Back(usize),
    Branch(Reg, usize, usize),
    /// 优化代码的字层面指令，见 `opt.rs`。
    Opt(crate::opt::OptOp),
    /// 优化代码里未内联的调用或进入下层：重叠门禁和计费已由前面的指令做过，这里只建帧。
    /// 进入下层时 `args` 是替换后的完整窗口。
    Invoke {
        dst: Reg,
        target: usize,
        layer: bool,
        args: Vec<(Reg, Reg)>,
    },
}
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) enum Fixed {
    FromInt,
    ToInt,
    Quarter,
    Add,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Function {
    pub result: String,
    pub lower: Option<usize>,
    pub name: String,
    pub owner: Option<String>,
    pub params: usize,
    pub names: Vec<String>,
    pub types: Vec<Ty>,
    pub registers: Rc<RegisterLayout>,
    pub sites: Vec<Site>,
    pub labels: Vec<String>,
    pub ops: Vec<Ins>,
    pub direct: Vec<Option<usize>>,
    /// 每个恢复位点要保存的规范活槽；入口恢复点由参数窗口覆盖。
    pub resume_slots: Vec<Vec<String>>,
    pub resume_points: Vec<bool>,
    pub suspendable: bool,
    /// 由中端优化后降级的函数：寄存器不再与执行形的槽一一对应，挂起时按 `resume` 换成规范帧。
    #[serde(default)]
    pub optimized: bool,
    /// 优化函数的恢复表：每个挂起后继对应的规范恢复点和活槽所在的寄存器。
    #[serde(default)]
    pub resume: Vec<crate::opt::Resume>,
}
impl Function {
    pub(crate) fn signature(&self) -> faux_exec::abi::Signature {
        faux_exec::abi::Signature {
            params: self.names.iter().cloned().zip(self.types.iter().cloned()).take(self.params).collect(),
            result: self.result.clone(),
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Code {
    #[serde(skip)]
    pub(crate) leaf_cache: bool,
    #[serde(skip)]
    pub(crate) direct_calls: Vec<Vec<Option<crate::machine::DirectCall>>>,
    #[cfg(feature = "portable")]
    #[serde(skip)]
    pub(crate) portable_enabled: bool,
    #[cfg(feature = "portable")]
    #[serde(skip)]
    pub(crate) whole: Vec<Option<crate::machine::whole::Linked>>,
    /// 本体程序的身份编号；有值时会话编号表先放本体段、再放模组新增段。
    #[serde(skip)]
    pub(crate) base_ids: Option<faux_runtime::RuntimeIds>,
    /// 原生入口的固定对象身份不能从解释指令恢复。
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub(crate) fixed: BTreeSet<u64>,
    pub(crate) cfg: Config,
    pub(crate) funcs: Vec<Function>,
    pub(crate) schemas: Names<String>,
    pub(crate) root: usize,
    pub(crate) before: Option<usize>,
    pub(crate) version: u32,
}
impl PartialEq for Code {
    fn eq(&self, other: &Self) -> bool {
        #[cfg(feature = "portable")]
        if self.portable_enabled != other.portable_enabled { return false; }
        self.leaf_cache == other.leaf_cache && self.base_ids == other.base_ids && self.fixed == other.fixed && self.cfg == other.cfg && self.funcs == other.funcs && self.schemas == other.schemas
            && self.root == other.root && self.before == other.before && self.version == other.version
    }
}
impl Code {
    /// 给装了模组的会话指定本体编号：本体身份在各编号表里占前段、编号与模组无关，
    /// 原生本体镜像把它们当常量；模组新增的身份排在后段。只影响随后创建的世界。
    pub fn set_base_ids(&mut self, base: faux_runtime::RuntimeIds) {
        self.base_ids = Some(base);
    }
    /// 从序列化映像恢复 `Code` 后，重建所有 `#[serde(skip)]` 运行时元数据（直调表、本体编号等）。
    pub fn finish_deserialize(&mut self, base_ids: Option<faux_runtime::RuntimeIds>) {
        if let Some(base) = base_ids {
            self.set_base_ids(base);
        }
        #[cfg(feature = "portable")]
        {
            self.portable_enabled = true;
            self.whole.clear();
        }
        self.link_direct_calls();
    }
    /// 关闭生成式标量引擎，让同一份执行形走 Rust 快路径。
    #[cfg(feature = "portable")]
    pub fn disable_portable(&mut self) {
        self.portable_enabled = false;
    }
    /// 仅影响随后创建的驱动；缓存不随字节码或续体传递。
    pub fn set_leaf_cache(&mut self, enabled: bool) {
        self.leaf_cache = enabled;
    }
    /// 只列实际生成解释指令的函数。原生入口只有调用窗口和签名。
    pub fn bytecode_entries(&self) -> impl Iterator<Item = (&str, usize)> {
        self.funcs.iter().filter(|f| !f.ops.is_empty()).map(|f| (f.name.as_str(), f.ops.len()))
    }

    /// 装载时优化过的区域。
    pub fn optimized(&self) -> impl Iterator<Item = &str> {
        self.funcs.iter().filter(|func| func.optimized).map(|func| func.name.as_str())
    }
    pub fn bytes(&self) -> Vec<u8> {
        serde_json::to_vec(self).unwrap()
    }
}

/// 私有文本扩展：两种立即数算术的读写集合与整数加法相同，共用其控制流类型检查。
pub fn compile_text(text: &str) -> Result<Code, String> {
    if let Ok(source) = text.parse::<Program>() {
        return compile(&source);
    }
    let mut base = String::new();
    let mut declarations = String::new();
    let mut constructors = Names::new();
    let lines = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'));
    let cfg: Config = serde_json::from_str(lines.clone().next().ok_or("缺会话头")?)
        .map_err(|err| format!("会话头错误：{err}"))?;
    let mut extension = std::collections::BTreeMap::new();
    let mut region = "";
    for raw in lines {
        let line = raw.trim();
        if let Some(head) = line.strip_prefix("region ") {
            region = head.split_once(' ').ok_or("缺区域头")?.0;
        }
        let parts: Vec<_> = line.splitn(4, ' ').collect();
        match parts.as_slice() {
            [site, "-", opcode @ ("Literal" | "Record"), args] => {
                let (dst, pool, fields): (String, String, Names<String>) =
                    serde_json::from_str(args).map_err(|_| "构造操作数错误")?;
                let (ty, initial) = cfg.resources.get(&pool).ok_or("构造的常量池项不存在")?;
                let mut params = vec![];
                if *opcode == "Record" {
                    let Some(faux_exec::abi::Layout::Record(shape)) = cfg.layouts.get(ty) else {
                        return Err("构造要求记录布局".into());
                    };
                    if fields.len() != shape.len() || !shape.keys().all(|key| fields.contains_key(key)) {
                        return Err("记录构造字段不全".into());
                    }
                    for (field, layout) in shape {
                        params.push((field.clone(), Ty::Value(layout.clone())));
                    }
                } else if !fields.is_empty() {
                    return Err("字面量没有实参".into());
                }
                let helper = format!("$construct{}", constructors.len());
                let header = faux_exec::ir::Header {
                    signature: faux_exec::abi::Signature {
                        params,
                        result: ty.clone(),
                    },
                    slots: Names::from([
                        ("$root".into(), Ty::Inout(ty.clone())),
                        ("$value".into(), Ty::Value(ty.clone())),
                    ]),
                    lower: None,
                    owner: None,
                };
                declarations += &format!(
                    "region {helper} {}\n{helper}:0 - Resource {}\n{helper}:1 ! Read [\"$value\",\"$root\"]\n{helper}:2 - Return \"$value\"\n",
                    serde_json::to_string(&header).unwrap(),
                    serde_json::json!(["$root", pool])
                );
                base += &format!(
                    "{site} ! Call {}\n",
                    serde_json::json!([dst, helper, fields])
                );
                constructors.insert(helper, initial.clone());
                extension.insert((region.to_owned(), site.to_string()), *opcode);
            }
            [
                site,
                "!",
                op @ ("ToFix" | "FromFix" | "Quarter" | "FixAdd"),
                args,
            ] => {
                let mut names: Vec<String> =
                    serde_json::from_str(args).map_err(|_| "定点操作数格式错误")?;
                if names.len() != if *op == "FixAdd" { 3 } else { 2 } {
                    return Err("定点操作数数量不符".into());
                }
                if names.len() == 2 {
                    names.push(names[1].clone());
                }
                base += &format!("{site} ! Add {}\n", serde_json::json!(names));
                extension.insert((region.to_owned(), site.to_string()), *op);
            }
            [site, "!", "Start", args]
                if serde_json::from_str::<(String, String, Names<String>)>(args).is_ok() =>
            {
                base += &format!("{site} ! Call {args}\n");
                extension.insert((region.to_owned(), site.to_string()), "Start");
            }
            _ => {
                base += line;
                base.push('\n');
            }
        }
    }
    base += &declarations;
    let mut lines = base.lines();
    let mut cfg: faux_exec::ir::Config =
        serde_json::from_str(lines.next().ok_or("缺会话头")?).map_err(|_| "会话头不合法")?;
    let before = cfg.before_resume.take();
    let checked = format!(
        "{}\n{}",
        serde_json::to_string(&cfg).unwrap(),
        lines.collect::<Vec<_>>().join("\n")
    );
    let mut code = compile_base(&checked)?;
    for index in 0..code.funcs.len() {
        let func = &code.funcs[index];
        let mut fixed = std::collections::BTreeSet::new();
        let mut changes = vec![];
        for (pc, site) in func.sites.iter().enumerate() {
            if let Some(&name) = extension.get(&(func.name.clone(), site.to_string())) {
                let new = match &func.ops[pc] {
                    Ins::Enter {
                        dst, target, args, ..
                    } if name == "Record" || name == "Literal" => {
                        let helper = &code.funcs[*target];
                        if name == "Record" {
                            Ins::Record(
                                *dst,
                                args.iter()
                                    .map(|(param, src)| (helper.names[*param].clone(), *src))
                                    .collect(),
                            )
                        } else {
                            Ins::Literal(*dst, constructors[&helper.name].clone())
                        }
                    }
                    Ins::Enter {
                        dst, target, args, ..
                    } => {
                        let callee = &code.funcs[*target];
                        if !callee.types[..callee.params]
                            .iter()
                            .all(|ty| matches!(ty, Ty::Value(_)))
                        {
                            return Err("任务只能接收值参数".into());
                        }
                        Ins::Start {
                            dst: *dst,
                            target: *target,
                            args: args.clone(),
                        }
                    }
                    Ins::Add(dst, left, right) => {
                        let kind = match name {
                            "ToFix" => Fixed::FromInt,
                            "FromFix" => Fixed::ToInt,
                            "Quarter" => Fixed::Quarter,
                            "FixAdd" => Fixed::Add,
                            _ => unreachable!(),
                        };
                        if !matches!(kind, Fixed::ToInt) {
                            fixed.insert(*dst);
                        }
                        if !matches!(kind, Fixed::FromInt) {
                            fixed.insert(*left);
                            fixed.insert(*right);
                        }
                        Ins::Fixed(kind, *dst, *left, *right)
                    }
                    _ => unreachable!(),
                };
                changes.push((pc, name, new));
            }
        }
        let func = &mut code.funcs[index];
        for (pc, name, op) in changes {
            func.ops[pc] = op;
            func.labels[pc] = name.into();
        }
        for reg in fixed {
            if reg < func.params
                || func.ops.iter().any(|op| match op {
                    Ins::Fixed(kind, dst, left, _) => {
                        matches!(kind, Fixed::ToInt) && *dst == reg
                            || matches!(kind, Fixed::FromInt) && *left == reg
                    }
                    _ => uses(op, reg),
                })
            {
                return Err("定点寄存器用于不同类型的操作".into());
            }
            func.types[reg] = Ty::Value("Q32.32".into());
        }
    }
    // 扩展操作也在全会话共享的节点内序号空间分配位点。
    let mut sites = std::collections::BTreeSet::new();
    for func in &code.funcs {
        for (site, op) in func.sites.iter().zip(&func.ops) {
            let phases = match op {
                Ins::Enter { .. }
                | Ins::ChargeNext
                | Ins::GuardInout(_, true)
                | Ins::Builtin(_, _, _, true)
                | Ins::ExternCall(_, _, _, true) => 3,
                Ins::Start { .. }
                | Ins::Queue(_, _, None)
                | Ins::Spawn(..)
                | Ins::SpawnEntity(_)
                | Ins::Back(_) => 2,
                _ => 1,
            };
            for phase in 0..phases {
                let ordinal = site.ordinal.checked_add(phase).ok_or("节点内序号溢出")?;
                if !sites.insert((&site.node, ordinal)) {
                    return Err("扩展操作的语义位点重叠".into());
                }
            }
        }
    }
    if let Some(name) = before {
        let entry = code
            .funcs
            .iter()
            .position(|func| func.name == name && func.params == 0)
            .ok_or("帧首入口不存在或需要参数")?;
        let mut pending = vec![entry];
        let mut seen = std::collections::BTreeSet::new();
        while let Some(index) = pending.pop() {
            if seen.insert(index) {
                for op in &code.funcs[index].ops {
                    match op {
                        Ins::Yield(_) => return Err("帧首系统不能让出".into()),
                        Ins::Enter { target, .. } => pending.push(*target),
                        _ => {}
                    }
                }
            }
        }
        code.before = Some(entry);
        code.cfg.before_resume = Some(name);
    }
    code.link_direct_calls();
    Ok(code)
}
fn compile_base(text: &str) -> Result<Code, String> {
    let mut core = String::new();
    let mut extras = Names::new();
    let mut world_ops = Names::new();
    let mut region = "";
    for raw in text.lines() {
        let line = raw.trim();
        if let Some(header) = line.strip_prefix("region ") {
            region = header.split_once(' ').ok_or("缺区域头")?.0;
        }
        let parts: Vec<_> = line.splitn(4, ' ').collect();
        if let [site, "!", op @ ("Spawn" | "DestroyRow"), args] = parts.as_slice()
            && (*op == "DestroyRow" || args.starts_with('['))
        {
            let (key, src): (String, String) =
                serde_json::from_str(args).map_err(|_| "世界操作数错误")?;
            world_ops.insert(format!("{region} {site}"), *op);
            if *op == "Spawn" {
                core += &format!("{site} ! Install {}\n", serde_json::json!([0, key, src]));
            } else {
                core += &format!("{site} ! Read {}\n", serde_json::json!([key, src]));
            }
        } else if let [site, "!", op @ ("MulImm" | "RemImm"), args] = parts.as_slice() {
            let (dst, src, imm): (String, String, i32) =
                serde_json::from_str(args).map_err(|_| "立即数运算格式错误")?;
            if *op == "RemImm" && imm <= 0 {
                return Err("取余的立即数须为正数".into());
            }
            extras.insert(format!("{region} {site}"), (*op, imm));
            core += &format!("{site} ! Add {}\n", serde_json::json!([dst, src, src]));
        } else {
            core += line;
            core.push('\n');
        }
    }
    let mut code = compile_inner(&core.parse()?, false, &BTreeSet::new())?;
    for func in &mut code.funcs {
        for (pc, site) in func.sites.iter().enumerate() {
            let key = format!("{} {site}", func.name);
            if let Some((name, imm)) = extras.get(&key) {
                let Ins::Add(dst, src, _) = func.ops[pc] else {
                    unreachable!()
                };
                func.ops[pc] = if *name == "RemImm" {
                    Ins::RemImm(dst, src, *imm)
                } else {
                    Ins::MulImm(dst, src, *imm)
                };
                func.labels[pc] = name.to_string();
            }
            if let Some(name) = world_ops.get(&key) {
                func.ops[pc] = match &func.ops[pc] {
                    Ins::Install(_, key, src) => Ins::Spawn(key.clone(), *src),
                    Ins::Read(dst, src) => {
                        if !matches!(func.types[*src], Ty::Inout(_))
                            || func
                                .ops
                                .iter()
                                .filter(|op| matches!(op,Ins::Row(reg,..) if reg==src))
                                .count()
                                != 1
                        {
                            return Err("销毁需要独占查询行".into());
                        }
                        if func
                            .ops
                            .iter()
                            .enumerate()
                            .any(|(other, op)| other != pc && uses(op, *dst))
                        {
                            return Err("销毁行的类型检查暂存不得复用".into());
                        }
                        Ins::DestroyRow(*src)
                    }
                    _ => unreachable!(),
                };
                func.labels[pc] = name.to_string();
            }
        }
    }
    Ok(code)
}
pub(crate) fn uses(op: &Ins, reg: Reg) -> bool {
    let mut found = false;
    mentions(op, &mut |other| found |= other == reg);
    found
}

/// 指令提到的每个寄存器，不分读写。
pub(crate) fn mentions(op: &Ins, each: &mut impl FnMut(Reg)) {
    use Ins::*;
    match op {
        Mark | Todo | Charge | ChargeNext | Detach(..) | Yield(_) | Back(_) | Jump(_) => {}
        Literal(reg, _)
        | Int(reg, _)
        | Const(reg, _)
        | Resource(reg, _)
        | Component(reg, ..)
        | Open(reg, _)
        | Clear(reg)
        | Sort(reg)
        | Return(reg)
        | DestroyRow(reg)
        | SpawnEntity(reg)
        | DestroyEntity(reg)
        | DetachEntity(reg, _)
        | OpenEntities(reg, _)
        | OpenQuery(reg, ..)
        | OpenFrozen(reg, ..)
        | OpenInputs(reg, _)
        | Events(reg, _)
        | Emit(_, reg)
        | Snapshot(reg)
        | Spawn(_, reg)
        | Install(_, _, reg)
        | Branch(reg, ..) => each(*reg),
        Record(dst, args) => {
            each(*dst);
            args.iter().for_each(|(_, src)| each(*src));
        }
        GuardInout(slots, _) => slots.iter().for_each(|reg| each(*reg)),
        Builtin(dst, _, args, _) | ExternCall(dst, _, args, _) => {
            each(*dst);
            args.iter().for_each(|reg| each(*reg));
        }
        AdvanceQuery(cursor, bindings, _) => {
            each(*cursor);
            bindings.iter().flatten().for_each(|reg| each(*reg));
        }
        AdvanceFrozen(cursor, dst, _) | AdvanceInput(cursor, dst, _) => {
            each(*cursor);
            dst.iter().for_each(|reg| each(*reg));
        }
        ProbePlace(dst, src, step, _) => {
            each(*dst);
            each(*src);
            if let Project::Index(key) | Project::Key(key) = step {
                each(*key);
            }
        }
        Adjust(left, right, _, conditional) => {
            each(*left);
            each(*right);
            for (test, _) in conditional { each(*test); }
        }
        EntityComponent(left, right, ..)
        | ProbeComponent(left, right, _)
        | AdvanceEntity(left, right)
        | Attach(left, _, right)
        | OpenArray(left, right, _)
        | AdvanceArray(left, right, _)
        | RegistryLookup(left, right, _)
        | Convert(left, right)
        | Copy(left, right)
        | Move(left, right)
        | Local(left, right)
        | TakeLocal(left, right)
        | ReadOnlyLocal(left, right)
        | BorrowRead(left, right)
        | IntegerRepr(left, right)
        | PackSum(left, _, right)
        | IsCase(left, right, _)
        | Field(left, right, _)
        | Case(left, right, _)
        | Read(left, right)
        | TryRead(left, right)
        | Write(left, right)
        | Remove(left, right)
        | Erase(left, right)
        | Row(left, right, _)
        | MulImm(left, right, _)
        | RemImm(left, right, _) => {
            each(*left);
            each(*right);
        }
        Fixed(_, dst, left, right)
        | Numeric(dst, _, left, right)
        | Arithmetic32(dst, _, left, right)
        | Equal(dst, left, right, _)
        | Add64(dst, left, right)
        | Add(dst, left, right)
        | Less(dst, left, right)
        | Index(dst, left, right)
        | Key(dst, left, right)
        | KeyPlace(dst, left, right)
        | Put(dst, left, right)
        | Insert(dst, left, right)
        | ProbeIndex(dst, left, right) => {
            each(*dst);
            each(*left);
            each(*right);
        }
        Start { dst, args, .. } | Enter { dst, args, .. } | Invoke { dst, args, .. } => {
            each(*dst);
            args.iter().for_each(|(_, src)| each(*src));
        }
        Queue(_, args, delay) => {
            delay.iter().for_each(|reg| each(*reg));
            args.iter().for_each(|(_, src)| each(*src));
        }
        Opt(op) => op.reads().into_iter().chain(op.writes()).for_each(each),
    }
}

impl Ins {
    pub(crate) fn branches_to(&self, pc: usize) -> bool {
        use Ins::*;
        match self {
            Branch(_, left, right) => *left == pc || *right == pc,
            Row(_, _, target)
            | ProbePlace(_, _, _, target)
            | EntityComponent(_, _, _, _, Some(target))
            | AdvanceQuery(_, _, target)
            | AdvanceFrozen(_, _, target)
            | AdvanceInput(_, _, target)
            | AdvanceArray(_, _, target)
            | Back(target)
            | Jump(target)
            | Yield(target) => *target == pc,
            _ => false,
        }
    }
}

/// 缓存不可信；以会话给出的执行形重新降级，不用缓存中的任何字段驱动降级。
/// ① 执行形校验保证布局、读写权限、各入边初始化和返回类型；游标不能复制。
/// ② 每个寄存器编号唯一对应参数或槽，窗口搬运两端同型，未覆盖的下层参数来自原窗口。
/// ③ 跳转和恢复后继属于本区域；只有显式回边收费，操作位点和首错顺序不变。
/// ④ 层目标、返回槽、恢复图及降级版本均与重新生成的内容一致。
/// ⑤ Move 只在直线区域的最后一次使用处产生，源和目标不同；旧窗口不被消耗。
/// ⑥ 直接偏移只涉及不逃逸的局部纯整数记录或定长数组；无整体替换、结构编辑或挂起。
/// ⑦ 不可信缓存不能构造 Code；只执行会话重新生成并逐字节核对过的映像。
pub fn verify(source: &Program, bytes: &[u8]) -> Result<Code, String> {
    let code = compile(source)?;
    verify_image(code, bytes)
}
pub fn verify_text(source: &str, bytes: &[u8]) -> Result<Code, String> {
    verify_image(compile_text(source)?, bytes)
}
impl Code {
    /// 读入不可信的优化字节码：契约与流检查都过了才用；不序列化的运行时元数据取自本会话的执行形降级。
    pub(crate) fn adopt(self, bytes: &[u8]) -> Result<Code, String> {
        let mut image: Code = serde_json::from_slice(bytes).map_err(|_| "字节码编码损坏")?;
        self.check_stream(&image)?;
        image.leaf_cache = self.leaf_cache;
        image.base_ids = self.base_ids;
        #[cfg(feature = "portable")]
        {
            image.portable_enabled = self.portable_enabled;
            image.whole = self
                .whole
                .into_iter()
                .zip(&image.funcs)
                .map(|(whole, func)| if func.optimized { None } else { whole })
                .collect();
        }
        image.link_direct_calls();
        Ok(image)
    }
}

fn verify_image(code: Code, bytes: &[u8]) -> Result<Code, String> {
    let mut image: Code = serde_json::from_slice(bytes).map_err(|_| "字节码编码损坏")?;
    code.check_stream(&image)?;
    image.leaf_cache = code.leaf_cache;
    #[cfg(feature = "portable")]
    { image.portable_enabled = code.portable_enabled; }
    if code != image {
        return Err("字节码与本会话执行形不符".into());
    }
    image.direct_calls = code.direct_calls;
    #[cfg(feature = "portable")]
    { image.whole = code.whole; }
    Ok(image)
}
pub fn compile(source: &Program) -> Result<Code, String> {
    compile_inner(source, true, &BTreeSet::new())
}
/// 构造共享世界和 ABI 元数据。冻结的原生函数不降级为指令。
pub fn prepare_entries(source: &Program, native: &BTreeSet<String>) -> Result<Code, String> {
    compile_inner(source, true, native)
}

fn compile_inner(source: &Program, _canonical: bool, native: &BTreeSet<String>) -> Result<Code, String> {
    source.check()?;
    let entries: Names<_> = source.regions.keys().cloned().zip(0..).collect();
    // 恢复表只需挂起点上的槽。普通函数不构造全区域的活跃槽和到达定义。
    let suspending = faux_exec::live::suspending(source);
    let mut funcs = Vec::new();
    for (name, region) in &source.regions {
        let header = &region.header;
        let params = &header.signature.params;
        let slots: Vec<_> = params
            .iter()
            .map(|(key, ty)| (key, ty))
            .chain(header.slots.iter())
            .collect();
        let count = if native.contains(name) { 0 } else { region.steps.len() };
        let mut resume_slots = vec![vec![]; count];
        let mut resume_points = vec![false; count];
        let suspendable = suspending.contains(name);
        if suspendable && count != 0 {
            let live = faux_exec::live::analyze(source, region);
            for pc in 0..count {
                if live.suspends(pc) {
                    resume_points[pc + 1] = true;
                    resume_slots[pc + 1] = live.saved(pc).iter().cloned().collect();
                }
            }
        }
        let mut function = Function {
            result: header.signature.result.clone(),
            lower: header.lower.as_ref().map(|key| entries[key]),
            name: name.clone(),
            owner: header.owner.clone(),
            names: slots.iter().map(|(key, _)| (*key).clone()).collect(),
            types: slots.iter().map(|(_, ty)| (*ty).clone()).collect(),
            registers: Rc::new(RegisterLayout::new(&slots, &source.config)),
            params: params.len(),
            sites: vec![],
            labels: vec![],
            ops: vec![],
            direct: vec![None; count],
            resume_slots,
            resume_points,
            suspendable,
            optimized: false,
            resume: vec![],
        };
        if count == 0 {
            funcs.push(function);
            continue;
        }
        let regs: Names<_> = slots
            .iter()
            .map(|(key, _)| (*key).clone())
            .zip(0..)
            .collect();
        let targets: Names<_> = region
            .steps
            .iter()
            .map(|step| step.site.to_string())
            .zip(0..)
            .collect();
        for (pc, step) in region.steps.iter().enumerate() {
            let reg = |key: &String| regs[key];
            let addr = |key: &String| targets[key];
            let ins = instruction(source, &entries, header.lower.as_ref(), &step.op, pc, &reg, &addr);
            let repr = serde_json::to_value(&step.op).unwrap();
            function.labels.push(match repr {
                serde_json::Value::Object(map) => map.into_iter().next().unwrap().0,
                serde_json::Value::String(key) => key,
                _ => unreachable!(),
            });
            function.sites.push(step.site.clone());
            function.ops.push(ins);
        }
        plan_direct(&mut function, &source.config);
        if !function.ops.iter().any(|op| {
            matches!(
                op,
                Ins::Branch(..)
                    | Ins::Row(..)
                    | Ins::ProbePlace(..)
                    | Ins::EntityComponent(_, _, _, _, Some(_))
                    | Ins::AdvanceQuery(..)
                    | Ins::AdvanceArray(..)
                    | Ins::AdvanceFrozen(..)
                    | Ins::AdvanceInput(..)
                    | Ins::Jump(..)
                    | Ins::Back(..)
                    | Ins::Yield(_)
            )
        }) {
            for pc in 0..function.ops.len() {
                if let Ins::Copy(dst, src) = function.ops[pc]
                    && dst != src
                    && !function.ops[pc + 1..].iter().any(|op| uses(op, src))
                {
                    function.ops[pc] = Ins::Move(dst, src);
                }
            }
        }
        funcs.push(function);
    }
    if funcs
        .iter()
        .any(|func| func.ops.iter().any(|op| matches!(op, Ins::Yield(_))))
    {
        for func in &mut funcs {
            func.direct.fill(None);
        }
    }
    let mut code = Code {
        leaf_cache: false,
        direct_calls: vec![],
        #[cfg(feature = "portable")]
        portable_enabled: true,
        #[cfg(feature = "portable")]
        whole: if _canonical && native.is_empty() { crate::machine::whole::link(source) } else { vec![] },
        base_ids: None,
        root: entries[&source.config.entry],
        before: source.config.before_resume.as_ref().map(|key| entries[key]),
        fixed: source.regions.iter().filter(|(name, _)| native.contains(*name))
            .flat_map(|(_, region)| region.steps.iter().filter_map(|step| match &step.op {
                Op::Install(id, ..) | Op::Component(_, id, _) | Op::Detach(id, _) => Some(*id),
                _ => None,
            })).collect(),
        cfg: source.config.clone(),
        funcs,
        schemas: source
            .regions
            .iter()
            .map(|(id, region)| (id.clone(), faux_exec::resume::region_schema(region)))
            .collect(),
        version: 9,
    };
    if _canonical {
        code.link_direct_calls();
    }
    Ok(code)
}
/// 把一个执行形操作换成字节码指令：`reg` 给出槽所在的寄存器，`addr` 给出跳转目标的位置。
pub(crate) fn instruction(
    source: &Program,
    entries: &Names<usize>,
    lower: Option<&String>,
    op: &Op,
    pc: usize,
    reg: &dyn Fn(&String) -> Reg,
    addr: &dyn Fn(&String) -> usize,
) -> Ins {
    use Op::*;
    match op {
        Int(dst, num) => Ins::Int(reg(dst), *num),
        Const(dst, value) => Ins::Const(reg(dst), value.clone()),
        Add(dst, left, right) => Ins::Add(reg(dst), reg(left), reg(right)),
        Add64(dst, left, right) => Ins::Add64(reg(dst), reg(left), reg(right)),
        Adjust {
            dst,
            src,
            delta,
            scale,
            floor,
            cap,
            conditional,
        } => Ins::Adjust(
            reg(dst),
            reg(src),
            [
                Some(delta.clone()),
                Some(scale.clone()),
                floor.clone(),
                cap.clone(),
            ],
            conditional.iter().map(|(flag, term)| (reg(flag),term.clone())).collect(),
        ),
        Arithmetic32(dst, kind, left, right) => {
            Ins::Arithmetic32(reg(dst), *kind, reg(left), reg(right))
        }
        Numeric(dst, kind, left, right) => {
            Ins::Numeric(reg(dst), *kind, reg(left), reg(right))
        }
        Convert(dst, src) => Ins::Convert(reg(dst), reg(src)),
        Equal(dst, left, right, negate) => {
            Ins::Equal(reg(dst), reg(left), reg(right), *negate)
        }
        Mark => Ins::Mark,
        Todo => Ins::Todo,
        Snapshot(dst) => Ins::Snapshot(reg(dst)),
        PackSum(dst, tag, src) => Ins::PackSum(reg(dst), tag.clone(), reg(src)),
        IsCase(dst, src, tag) => Ins::IsCase(reg(dst), reg(src), tag.clone()),
        PackRecord(dst, fields) => Ins::Record(
            reg(dst),
            fields
                .iter()
                .map(|(key, src)| (key.clone(), reg(src)))
                .collect(),
        ),
        Less(dst, left, right) => Ins::Less(reg(dst), reg(left), reg(right)),
        Copy(dst, src) => Ins::Copy(reg(dst), reg(src)),
        Local(dst, src) => Ins::Local(reg(dst), reg(src)),
        ReadOnlyLocal(dst, src) => Ins::ReadOnlyLocal(reg(dst), reg(src)),
        BorrowRead(dst, src) => Ins::BorrowRead(reg(dst), reg(src)),
        IntegerRepr(dst, src) => Ins::IntegerRepr(reg(dst), reg(src)),
        ProbePlace(dst, src, step, end) => {
            use faux_exec::ir::PlaceProjection as P;
            let step = match step {
                P::Identity => Project::Identity,
                P::Field(key) => Project::Field(key.clone()),
                P::Case(key) => Project::Case(key.clone()),
                P::Index(key) => Project::Index(reg(key)),
                P::Key(key) => Project::Key(reg(key)),
            };
            Ins::ProbePlace(reg(dst), reg(src), step, addr(end))
        }
        Resource(dst, key) => Ins::Resource(reg(dst), key.clone()),
        Component(dst, born, key) => Ins::Component(reg(dst), *born, key.clone()),
        Field(dst, src, key) => Ins::Field(reg(dst), reg(src), key.clone()),
        Case(dst, src, key) => Ins::Case(reg(dst), reg(src), key.clone()),
        Index(dst, src, key) => Ins::Index(reg(dst), reg(src), reg(key)),
        Key(dst, src, key) => Ins::Key(reg(dst), reg(src), reg(key)),
        KeyPlace(dst, src, key) => Ins::KeyPlace(reg(dst), reg(src), reg(key)),
        Read(dst, src) => Ins::Read(reg(dst), reg(src)),
        TryRead(dst, src) => Ins::TryRead(reg(dst), reg(src)),
        Write(dst, src) => Ins::Write(reg(dst), reg(src)),
        Put(dst, key, src) => Ins::Put(reg(dst), reg(key), reg(src)),
        Remove(dst, key) => Ins::Remove(reg(dst), reg(key)),
        Insert(dst, key, src) => Ins::Insert(reg(dst), reg(key), reg(src)),
        Erase(dst, key) => Ins::Erase(reg(dst), reg(key)),
        Sort(dst) => Ins::Sort(reg(dst)),
        Clear(dst) => Ins::Clear(reg(dst)),
        Install(born, key, src) => Ins::Install(*born, key.clone(), reg(src)),
        Detach(born, key) => Ins::Detach(*born, key.clone()),
        Open(dst, key) => Ins::Open(reg(dst), key.clone()),
        Row(dst, cur, end) => Ins::Row(reg(dst), reg(cur), addr(end)),
        Call(dst, _, args) | Next(dst, args) => {
            let layer = matches!(op, Next(..));
            let target = if let Call(_, key, _) = op {
                key
            } else {
                lower.unwrap()
            };
            let args = source.regions[target]
                .header
                .signature
                .params
                .iter()
                .enumerate()
                .filter_map(|(index, (key, _))| args.get(key).map(|src| (index, reg(src))))
                .collect();
            Ins::Enter {
                dst: reg(dst),
                target: entries[target],
                args,
                layer,
            }
        }
        Yield => Ins::Yield(pc + 1),
        Return(src) => Ins::Return(reg(src)),
        Jump(key) => Ins::Jump(addr(key)),
        Back(key) => Ins::Back(addr(key)),
        Branch(test, yes, no) => Ins::Branch(reg(test), addr(yes), addr(no)),
        Spawn(dst) => Ins::SpawnEntity(reg(dst)),
        Destroy(src) => Ins::DestroyEntity(reg(src)),
        Attach(entity, key, src) => Ins::Attach(reg(entity), key.clone(), reg(src)),
        DetachEntity(entity, key) => Ins::DetachEntity(reg(entity), key.clone()),
        EntityComponent(dst, entity, key, writable) => {
            Ins::EntityComponent(reg(dst), reg(entity), key.clone(), *writable, None)
        }
        ProbeComponentPlace(dst, entity, key, writable, end) => Ins::EntityComponent(
            reg(dst),
            reg(entity),
            key.clone(),
            *writable,
            Some(addr(end)),
        ),
        ProbeComponent(dst, entity, key) => {
            Ins::ProbeComponent(reg(dst), reg(entity), key.clone())
        }
        OpenEntities(dst, keys) => Ins::OpenEntities(reg(dst), keys.clone()),
        AdvanceEntity(dst, cursor) => Ins::AdvanceEntity(reg(dst), reg(cursor)),
        OpenQuery(dst, terms, pairs) => Ins::OpenQuery(reg(dst), terms.clone(), *pairs),
        AdvanceQuery(cursor, bindings, end) => Ins::AdvanceQuery(
            reg(cursor),
            bindings
                .iter()
                .map(|binding| binding.as_ref().map(&reg))
                .collect(),
            addr(end),
        ),
        ProbeIndex(dst, base, key) => Ins::ProbeIndex(reg(dst), reg(base), reg(key)),
        OpenArray(dst, src, writable) => Ins::OpenArray(reg(dst), reg(src), *writable),
        AdvanceArray(cursor, dst, end) => {
            Ins::AdvanceArray(reg(cursor), reg(dst), addr(end))
        }
        OpenFrozen(dst, ty, rows) => {
            Ins::OpenFrozen(reg(dst), ty.clone(), rows.clone().into())
        }
        AdvanceFrozen(cursor, dst, end) => {
            Ins::AdvanceFrozen(reg(cursor), dst.as_ref().map(&reg), addr(end))
        }
        OpenInputs(dst, ty) => Ins::OpenInputs(reg(dst), ty.clone()),
        AdvanceInput(cursor, dst, end) => {
            Ins::AdvanceInput(reg(cursor), dst.as_ref().map(&reg), addr(end))
        }
        Emit(ty, src) => Ins::Emit(ty.clone(), reg(src)),
        Events(dst, ty) => Ins::Events(reg(dst), ty.clone()),
        RegistryLookup(dst, key, rows) => {
            Ins::RegistryLookup(reg(dst), reg(key), rows.clone())
        }
        Charge(_) => Ins::Charge,
        ChargeNext => Ins::ChargeNext,
        GuardInout(slots, charge) => Ins::GuardInout(slots.iter().map(reg).collect(), *charge),
        TakeLocal(dst, src) => Ins::TakeLocal(reg(dst), reg(src)),
        Builtin(dst, kind, args, charge) => {
            Ins::Builtin(reg(dst), *kind, args.iter().map(&reg).collect(), *charge)
        }
        ExternCall(dst, name, args, charge) => Ins::ExternCall(
            reg(dst),
            name.clone(),
            args.iter().map(&reg).collect(),
            *charge,
        ),
        Start(target, args) | Schedule(target, args, _) => {
            let delay = if let Schedule(_, _, delay) = op {
                Some(reg(delay))
            } else {
                None
            };
            let args = source.regions[target]
                .header
                .signature
                .params
                .iter()
                .enumerate()
                .map(|(param, (key, _))| (param, reg(&args[key])))
                .collect();
            Ins::Queue(entries[target], args, delay)
        }
    }
}
pub(crate) fn plan_direct(func: &mut Function, cfg: &Config) {
    use Ins::*;
    use faux_exec::abi::Layout;
    if func
        .ops
        .iter()
        .any(|op| matches!(op, Yield(_) | Enter { layer: true, .. }))
    {
        return;
    }
    for (pc, op) in func.ops.iter().enumerate() {
        let Local(root, src) = op else { continue };
        let Ty::Value(ty) = &func.types[*src] else {
            continue;
        };
        let shape = &cfg.layouts[ty];
        if !matches!(shape,Layout::Array(key) if key=="i32")
            && !matches!(shape,Layout::Record(fields) if fields.values().all(|key|key=="i32"))
        {
            continue;
        }
        let mut changes = vec![(pc, 0)];
        let mut valid = true;
        for (offset, other) in func.ops.iter().enumerate() {
            if offset == pc || !uses(other, *root) {
                continue;
            }
            let (dst, field) = match other {
                Field(dst, parent, field) if parent == root => {
                    let Layout::Record(fields) = shape else {
                        valid = false;
                        break;
                    };
                    (*dst, fields.keys().position(|key| key == field).unwrap())
                }
                Index(dst, parent, key)
                    if parent == root && func.types[*key] == Ty::Value("i32".into()) =>
                {
                    (*dst, 0)
                }
                _ => {
                    valid = false;
                    break;
                }
            };
            if func.ops.iter().any(|op| {
                uses(op, dst)
                    && !matches!(op,Read(_,key)|Write(key,_) if *key==dst)
                    && !matches!(op,Index(key,..)|Field(key,..) if *key==dst)
            }) {
                valid = false;
                break;
            }
            changes.push((offset, field))
        }
        if valid {
            for (at, field) in changes {
                func.direct[at] = Some(field);
            }
        }
    }
}
