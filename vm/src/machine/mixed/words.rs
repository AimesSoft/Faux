//! 同步区域直接借调用者的寄存器，平铺的记录按字传。按调用点链接参数顺序和两种计量入口，
//! 不建被调者的解释帧，也不改变可序列化的字节码和恢复点。

use super::*;
use crate::opt::Shape;

/// 与逻辑值入口执行同一段代码；只在实体号可直用时进入，不得挂起。
pub type MixedNativeWords = Rc<dyn Fn(&mut MixedRegionContext<'_, '_>, MixedWords<'_>) -> Result<(), Failure>>;

/// 区域没有 VM 局部位置，不借出激活号，也不能从这里进入解释器。
/// 局部值随原生调用栈退出，无需到世界里查找并释放局部根。
pub struct MixedRegionContext<'frame, 'code> {
    pub(super) driver: &'frame mut Driver<'code>,
    pub(super) metered: bool,
    /// 计量归属的补丁函数；解释器从区域里再进入时沿用。
    pub(super) owner: Option<usize>,
}

impl MixedRegionContext<'_, '_> {
    pub fn metered(&self) -> bool { self.metered }
    pub fn meter(&mut self) -> (&mut u64, &mut u64) { (&mut self.driver.budget, &mut self.driver.fuel) }
    pub fn symbol(&self, name: &str) -> u32 { self.driver.world.resource_id(name) }
    pub fn world(&mut self) -> MixedWorld<'_> {
        MixedWorld { world: &mut self.driver.world, cfg: &self.driver.code.cfg, session: self.driver.mixed_identity.as_ref().unwrap() }
    }
    pub fn inputs(&self, layout: &str) -> impl Iterator<Item = &Value> {
        self.driver.inputs.iter().filter(move |(name, _)| name == layout).flat_map(|(_, values)| values.iter())
    }
    pub fn failure(&self, kind: Fault, site: Site) -> Failure {
        Failure { kind, frame: self.driver.frame - 1, segment: self.driver.segment, site }
    }
}

/// 参数和结果可能复用寄存器，先读完参数，正常返回后才写结果。
pub struct MixedWords<'a> {
    regs: &'a mut Registers,
    call: &'a Call,
    state: &'a Cell<WindowState>,
}

#[derive(Clone, Copy, PartialEq)]
enum WindowState { Open, Invalid, Returned }

impl MixedWords<'_> {
    pub fn params(&self, out: &mut [u64]) {
        if out.len() != self.call.width {
            self.state.set(WindowState::Invalid);
            return;
        }
        let mut rest = out;
        for param in &self.call.params {
            let (here, after) = rest.split_at_mut(param.width());
            match param {
                Param::Word(index) => here[0] = self.regs.banks().words[*index],
                Param::Record(reg, ty, shape) => {
                    let slot = self.regs.get(*reg);
                    match &*slot {
                        Slot::Flat(flat) => here.copy_from_slice(&flat.words),
                        slot => {
                            let value = slot.borrowed().map_or_else(|| std::borrow::Cow::Owned(slot.value(ty)), std::borrow::Cow::Borrowed);
                            super::super::opt::record_words(shape, &value, here);
                        }
                    }
                }
            }
            rest = after;
        }
    }

    pub fn finish(self, result: &[u64]) {
        if self.state.get() != WindowState::Open || result.len() != self.call.result_width { return; }
        match &self.call.result {
            Output::Word(index) => self.regs.active().write_word(*index, result[0]),
            Output::Unit(reg, empty) => self.regs.set(*reg, Slot::Shared(empty.clone())),
            Output::Record(reg, shape) => self.regs.set(*reg, Slot::Flat(Rc::new(Flat {
                words: result.into(), shape: shape.clone(), value: Default::default(),
            }))),
        }
        self.state.set(WindowState::Returned);
    }
}

enum Param {
    Word(usize),
    Record(Reg, Ty, Rc<Shape>),
}

impl Param {
    fn width(&self) -> usize {
        match self {
            Self::Word(_) => 1,
            Self::Record(_, _, shape) => shape.width(),
        }
    }
}

enum Output {
    Word(usize),
    Unit(Reg, Rc<Value>),
    Record(Reg, Rc<Shape>),
}

impl Output {
    fn width(&self) -> usize {
        match self {
            Self::Word(_) => 1,
            Self::Unit(..) => 0,
            Self::Record(_, shape) => shape.width(),
        }
    }
}

struct Call {
    target: usize,
    owned: bool,
    entries: [Option<MixedNativeWords>; 2],
    charge: bool,
    layer: bool,
    /// 按签名次序。
    params: Vec<Param>,
    /// 全部参数的字数。
    width: usize,
    result: Output,
    result_width: usize,
    bridge: crate::count::Bridge,
}

impl Call {
    fn link(code: &Code, func: &Function, pc: usize, op: &Ins, routes: &[[Option<Route>; 2]]) -> Option<Self> {
        let (dst, target, layer, args, charge) = match op {
            Ins::Invoke { dst, target, layer, args } => (*dst, *target, *layer, args, false),
            Ins::Enter { dst, target, layer, args } => (*dst, *target, *layer, args, true),
            _ => return None,
        };
        // 链接会遍历不可达指令；流检查只为可达操作数背书。
        let routes = routes.get(target)?;
        let entries = std::array::from_fn(|i| match routes[i].as_ref().or(routes[0].as_ref()) {
            Some(Route::Native(_, words)) => words.clone(),
            _ => None,
        });
        let callee = &code.funcs[target];
        // 未补全的下层窗口、位置互斥检查和可挂起调用仍需完整解释帧。
        if entries.iter().all(Option::is_none) || callee.suspendable || args.len() != callee.params {
            return None;
        }
        let mut params: Vec<Option<Param>> = (0..callee.params).map(|_| None).collect();
        for &(param, src) in args {
            // 优化函数可用字寄存器存中间结果。能否按字传递由被调签名决定。
            params[param] = Some(match (*func.registers.entries.get(src)?, *callee.registers.entries[..callee.params].get(param)?) {
                (Register::Word(index, layout), Register::Word(_, expected)) if layout == expected => Param::Word(index),
                (Register::Side(_), Register::Side(_)) => {
                    let ty @ Ty::Value(layout) = &callee.types[param] else { return None };
                    if func.types.get(src) != Some(ty) { return None; }
                    Param::Record(src, ty.clone(), Rc::new(Shape::record(layout, &code.cfg)?))
                }
                _ => return None,
            });
        }
        let params = params.into_iter().collect::<Option<Vec<_>>>()?;
        let width = params.iter().map(Param::width).sum();
        let result = match *func.registers.entries.get(dst)? {
            Register::Word(index, layout) if word_layout(&Ty::Value(callee.result.clone()), &code.cfg) == Some(layout) =>
                Output::Word(index),
            Register::Side(_) if matches!(&code.cfg.layouts[&callee.result], Layout::Record(fields) if fields.is_empty()) =>
                Output::Unit(dst, Rc::new(json!({}))),
            Register::Side(_) if func.types.get(dst).is_some_and(|ty| matches!(ty, Ty::Value(layout) if *layout == callee.result)) =>
                Output::Record(dst, Rc::new(Shape::record(&callee.result, &code.cfg)?)),
            _ => return None,
        };
        use crate::count::{Bridge, Direction};
        let result_width = result.width();
        let words = Some((width, result_width));
        let bridge = if charge {
            Bridge::link_call(&func.name, func.sites.get(pc)?, &callee.name, Direction::VmToNative, words)
        } else {
            Bridge::link(&func.name, func.sites.get(pc), &callee.name, Direction::VmToNative, words)
        };
        Some(Self { target, owned: callee.owner.is_some(), entries, charge, layer, params, width, result, result_width, bridge })
    }
}

pub(super) struct Calls(Vec<Vec<Option<Rc<Call>>>>);

impl Calls {
    pub(super) fn link(code: &Code, routes: &[[Option<Route>; 2]]) -> Self {
        Self(code.funcs.iter().map(|func| {
            func.ops.iter().enumerate().map(|(pc, op)| Call::link(code, func, pc, op, routes).map(Rc::new)).collect()
        }).collect())
    }
}

impl Driver<'_> {
    pub(in crate::machine) fn call_words(&mut self, frame: &mut Frame, func: &Function) -> Result<bool, Failure> {
        let calls = &self.routes.as_ref().unwrap().words;
        let Some(call) = &calls.0[frame.func][frame.pc] else { return Ok(false) };
        let inherited = frame.owner.is_some();
        let Some(entry) = &call.entries[usize::from(inherited)] else { return Ok(false) };
        if !self.world.direct_entities() { return Ok(false); }

        self.count += 1;
        if call.charge {
            // Enter 的第一相为位置互斥（全是值），第二相才计费；Invoke 已在前序指令计过。
            let failure = |kind| {
                let mut site = func.sites[frame.pc].clone();
                site.ordinal += 1;
                Failure { kind, frame: self.frame - 1, segment: self.segment, site }
            };
            self.budget = self.budget.checked_sub(1).ok_or_else(|| failure(Fault::Abandoned))?;
            if inherited {
                self.fuel = self.fuel.checked_sub(1).ok_or_else(|| failure(Fault::FuelExhausted))?;
            }
        }
        let entry = entry.clone();
        let call = call.clone();
        // 普通调用依旧占用一个激活号，进入下层则沿用原号。
        if !call.layer { self.serial += 1; }
        self.copied += call.width as u64 * 8;
        let mut context = MixedRegionContext { driver: self, metered: call.owned || inherited, owner: if call.owned { Some(call.target) } else { frame.owner } };
        let _bridge = call.bridge.enter();
        crate::count::crossing(true);
        let previous = crate::count::enter_native(context.driver.count);
        let state = Cell::new(WindowState::Open);
        let result = entry(&mut context, MixedWords { regs: &mut frame.regs, call: &call, state: &state });
        crate::count::switch(previous);
        result?;
        // 结果可能与调用前的参数共用寄存器。缺失或错宽不能读回旧字。
        if state.get() != WindowState::Returned {
            let callee = &context.driver.code.funcs[call.target];
            let site = callee.sites.first().cloned().unwrap_or_else(|| Site { node: callee.name.clone(), ordinal: 0 });
            return Err(context.failure(Fault::HostError, site));
        }
        frame.pc += 1;
        Ok(true)
    }
}

#[test]
fn link_checks_both_ends_of_the_word_window() {
    let code = crate::compile_text(include_str!("../../../../exec/samples/default.exec")).unwrap();
    let target = code.funcs.iter().position(|f| f.name == "echo").unwrap();
    let mut routes: Vec<_> = code.funcs.iter().map(|_| [None, None]).collect();
    routes[target][0] = Some(Route::Native(Rc::new(|_, _| unreachable!()), Some(Rc::new(|_, _| unreachable!()))));
    let mut caller = code.funcs[code.root].clone();
    // 模拟优化函数中的中间字：物理宽度相同，但字的解释不是签名所需的整数。
    caller.registers = Rc::new(RegisterLayout {
        entries: vec![Register::Word(0, WordLayout::Int), Register::Word(1, WordLayout::Bool)],
        words: 2, sides: 0,
    });
    let linked = |dst, target, src| {
        let op = Ins::Invoke { dst, target, args: vec![(0, src)], layer: false };
        Call::link(&code, &caller, 0, &op, &routes).is_some()
    };
    assert!(linked(0, target, 0));
    assert!(!linked(1, target, 0));
    assert!(!linked(0, target, 1));
    assert!(!linked(0, routes.len(), 0));
    assert!(!linked(0, target, 2));
}
