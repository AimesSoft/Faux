//! 原生区域同步调用解释执行的函数。模组只改了被调者时，调用者仍跑原生代码，
//! 到调用处经宿主桥回到解释器，返回后接着跑。

use super::*;
use crate::{code::{Register, WordLayout, word_layout}, opt::Shape};

/// 可从区域里进入的解释函数。参数和返回值能平铺成字的直接按字传，其余按执行形的值传。
pub struct MixedCode {
    target: usize,
    params: Vec<Carry>,
    result: Carry,
    #[cfg(feature = "count")]
    vm: [bool; 2],
}

enum Carry {
    Word(WordLayout),
    Record(Rc<Shape>),
    Value,
    /// 可写或只读位置。
    Place(String),
}

impl Carry {
    fn of(ty: &Ty, cfg: &faux_exec::ir::Config) -> Self {
        let layout = match ty {
            Ty::Value(layout) => layout,
            Ty::Inout(layout) | Ty::ReadOnly(layout) => return Self::Place(layout.clone()),
            _ => unreachable!("区域只传值和位置"),
        };
        if let Some(word) = word_layout(ty, cfg) { return Self::Word(word); }
        Shape::record(layout, cfg).map_or(Self::Value, |shape| Self::Record(Rc::new(shape)))
    }
}

pub enum MixedCodeArg<'a> {
    Words(&'a [u64]),
    Value(Value),
    /// 世界里的位置；被调者自己复验见证。
    Place(Place),
    /// 调用者的局部值：给被调者一份局部格，返回后从 [`MixedReturn::locals`] 取回。
    Local(Value),
}

/// 一次调用交回的值。
pub struct MixedReturn {
    /// 不能按字传的返回值。
    pub value: Option<Value>,
    /// 各个 [`MixedCodeArg::Local`] 的新值，按参数次序。
    pub locals: Vec<Value>,
}

impl MixedCode {
    /// 同步桩也能进入原生执行形。仅统计真正切换到解释指令的入口。
    pub fn counted_vm(&self, _metered: bool) -> bool {
        #[cfg(feature = "count")]
        { self.vm[usize::from(_metered)] }
        #[cfg(not(feature = "count"))]
        { false }
    }

    /// 只接受逐个按单字传入的标量。即使只占一个字，记录和位置也有各自的传法。
    pub fn word_arity(&self) -> Option<usize> {
        self.params.iter().all(|p| matches!(p, Carry::Word(_))).then_some(self.params.len())
    }

    /// 第 `index` 个参数是否按字传。
    pub fn flat(&self, index: usize) -> bool { !matches!(self.params[index], Carry::Value) }
}

impl MixedSession<'_> {
    /// 链接一个不可挂起、参数都是值或位置的函数。
    pub fn link_code(&self, region: &str) -> Result<MixedCode, String> {
        let target = self.target(region)?;
        let func = &self.driver.code.funcs[target];
        let cfg = &self.driver.code.cfg;
        if func.suspendable { return Err(format!("区域里不能调用可挂起的函数：{region}")); }
        if func.types[..func.params].iter().any(|ty| !matches!(ty, Ty::Value(_) | Ty::Inout(_) | Ty::ReadOnly(_))) {
            return Err(format!("区域里调用解释函数只传值和位置：{region}"));
        }
        Ok(MixedCode {
            target,
            #[cfg(feature = "count")]
            vm: std::array::from_fn(|i| self.driver.resolve_call(target, (i != 0).then_some(target)).1.is_none()),
            params: func.types[..func.params].iter().map(|ty| Carry::of(ty, cfg)).collect(),
            result: Carry::of(&Ty::Value(func.result.clone()), cfg),
        })
    }
}

impl MixedRegionContext<'_, '_> {
    /// 执行到返回。调用者已计过这次调用的费，也查过可写实参互不重叠。能按字传的返回值写进 `result`，否则作为值交回。
    pub fn interpret<'a>(&mut self, code: &MixedCode, metered: bool, args: impl Iterator<Item = MixedCodeArg<'a>>,
        result: &mut [u64]) -> Result<MixedReturn, Failure>
    {
        let owner = metered.then(|| self.owner.unwrap_or(code.target));
        self.driver.run_code(code, owner, args, result)
    }
}

impl Driver<'_> {
    fn run_code<'a>(&mut self, code: &MixedCode, owner: Option<usize>, args: impl Iterator<Item = MixedCodeArg<'a>>,
        result: &mut [u64]) -> Result<MixedReturn, Failure>
    {
        let (target, native) = self.resolve_call(code.target, owner);
        if native.is_none() { crate::count::crossing(false); }
        self.serial += 1;
        let mut frame = self.reuse_frame(target, self.serial, owner, false);
        let func = &self.code.funcs[target];
        let mut locals = Vec::new();
        for (reg, (arg, carry)) in args.zip(&code.params).enumerate() {
            let slot = match (arg, carry) {
                (MixedCodeArg::Words(words), Carry::Word(layout)) => {
                    if frame.window.is_none() && matches!(func.registers.entries[reg], Register::Word(_, own) if own == *layout) {
                        frame.regs.set_word(reg, words[0]);
                        continue;
                    }
                    layout.decode(words[0])
                }
                (MixedCodeArg::Words(words), Carry::Record(shape)) =>
                    Slot::Flat(Rc::new(Flat { words: words.into(), shape: shape.clone(), value: Default::default() })),
                (MixedCodeArg::Value(value), Carry::Value) => Slot::data(value, &func.types[reg]),
                (MixedCodeArg::Place(place), Carry::Place(_)) => Slot::Location(place),
                (MixedCodeArg::Local(value), Carry::Place(layout)) => {
                    if locals.is_empty() { self.serial += 1; }
                    let activation = self.serial;
                    let place = native_local(self, activation, layout, &value).expect("区域交来的局部值不合布局");
                    locals.push((activation, place.clone(), layout));
                    Slot::Location(place)
                }
                _ => unreachable!("实参的传法与链接不符"),
            };
            if let Some(window) = &mut frame.window { Rc::make_mut(window)[reg] = slot.clone(); }
            frame.regs.set(reg, slot);
        }
        frame.native = native;
        let mut stack = self.stack_with(frame);
        let exit = self.execute::<false, true>(&mut stack)?;
        if stack.frames.capacity() != 0 { self.task_stacks.push(stack.frames); }
        let cfg = &self.code.cfg;
        let mut back = Vec::with_capacity(locals.len());
        for (activation, place, layout) in &locals {
            // 局部格由本次调用独占，返回时一定还在。
            back.push(self.world.take_local(*activation, place, cfg, layout).expect("局部格不见了"));
        }
        if let Some((activation, ..)) = locals.first() { self.world.leave(*activation); }
        let locals = back;
        // 沿用 Slot::value 和 WordLayout::encode 的截断、符号扩展与布尔规范化。
        if let (SegmentExit::Returned(Slot::Cell(bits), func, src), Carry::Word(word)) = (&exit, &code.result)
            && let Ty::Value(ty) = &self.code.funcs[*func].types[*src]
        {
            let scalar = match (word, ty.as_str()) {
                (WordLayout::Int, "i32") => Some(*bits as i32 as u64),
                (WordLayout::Bool, "bool") => Some(u64::from(*bits != 0)),
                _ => None,
            };
            if let Some(bits) = scalar {
                result[0] = bits;
                return Ok(MixedReturn { value: None, locals });
            }
        }
        if let (SegmentExit::Returned(Slot::Flat(flat), ..), Carry::Record(_)) = (&exit, &code.result) {
            result.copy_from_slice(&flat.words);
            return Ok(MixedReturn { value: None, locals });
        }
        let value = exit.value(self.code);
        match &code.result {
            Carry::Word(layout) => result[0] = layout.encode(value),
            Carry::Record(shape) => { opt::record_words(shape, &value, result); }
            Carry::Value => return Ok(MixedReturn { value: Some(value), locals }),
            Carry::Place(_) => unreachable!("返回值不是位置"),
        }
        Ok(MixedReturn { value: None, locals })
    }
}
