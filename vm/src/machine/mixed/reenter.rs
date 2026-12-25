//! 原生区域同步调用解释执行的函数。模组只改了被调者时，调用者仍跑原生代码，
//! 到调用处经宿主桥回到解释器，返回后接着跑。

use super::*;
use crate::{code::{Register, WordLayout, word_layout}, opt::Shape};

/// 可从区域里进入的解释函数。参数和返回值能平铺成字的直接按字传，其余按执行形的值传。
pub struct MixedCode {
    target: usize,
    params: Vec<Carry>,
    result: Carry,
}

enum Carry {
    Word(WordLayout),
    Record(Rc<Shape>),
    Value,
}

impl Carry {
    fn of(ty: &Ty, cfg: &faux_exec::ir::Config) -> Self {
        let Ty::Value(layout) = ty else { unreachable!("区域只传值参数") };
        if let Some(word) = word_layout(ty, cfg) { return Self::Word(word); }
        Shape::record(layout, cfg).map_or(Self::Value, |shape| Self::Record(Rc::new(shape)))
    }
}

pub enum MixedCodeArg<'a> {
    Words(&'a [u64]),
    Value(Value),
}

impl MixedCode {
    /// 第 `index` 个参数是否按字传。
    pub fn flat(&self, index: usize) -> bool { !matches!(self.params[index], Carry::Value) }
}

impl MixedSession<'_> {
    /// 链接一个不可挂起、只有值参数的函数。
    pub fn link_code(&self, region: &str) -> Result<MixedCode, String> {
        let target = self.target(region)?;
        let func = &self.driver.code.funcs[target];
        let cfg = &self.driver.code.cfg;
        if func.suspendable { return Err(format!("区域里不能调用可挂起的函数：{region}")); }
        if func.types[..func.params].iter().any(|ty| !matches!(ty, Ty::Value(_))) {
            return Err(format!("区域里调用解释函数只传值：{region}"));
        }
        Ok(MixedCode {
            target,
            params: func.types[..func.params].iter().map(|ty| Carry::of(ty, cfg)).collect(),
            result: Carry::of(&Ty::Value(func.result.clone()), cfg),
        })
    }
}

impl MixedRegionContext<'_, '_> {
    /// 执行到返回。调用者已计过这次调用的费。能按字传的返回值写进 `result`，否则作为值交回。
    pub fn interpret<'a>(&mut self, code: &MixedCode, metered: bool, args: impl Iterator<Item = MixedCodeArg<'a>>,
        result: &mut [u64]) -> Result<Option<Value>, Failure>
    {
        let owner = metered.then(|| self.owner.unwrap_or(code.target));
        self.driver.run_code(code, owner, args, result)
    }
}

impl Driver<'_> {
    fn run_code<'a>(&mut self, code: &MixedCode, owner: Option<usize>, args: impl Iterator<Item = MixedCodeArg<'a>>,
        result: &mut [u64]) -> Result<Option<Value>, Failure>
    {
        let (target, native) = self.resolve_call(code.target, owner);
        self.serial += 1;
        let mut frame = self.reuse_frame(target, self.serial, owner, false);
        let func = &self.code.funcs[target];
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
                _ => unreachable!("实参的传法与链接不符"),
            };
            if let Some(window) = &mut frame.window { Rc::make_mut(window)[reg] = slot.clone(); }
            frame.regs.set(reg, slot);
        }
        frame.native = native;
        let mut stack = self.stack_with(frame);
        let exit = self.execute::<false, true>(&mut stack)?;
        if stack.frames.capacity() != 0 { self.task_stacks.push(stack.frames); }
        if let (SegmentExit::Returned(Slot::Flat(flat), ..), Carry::Record(_)) = (&exit, &code.result) {
            result.copy_from_slice(&flat.words);
            return Ok(None);
        }
        let value = exit.value(self.code);
        match &code.result {
            Carry::Word(layout) => result[0] = layout.encode(value),
            Carry::Record(shape) => { opt::record_words(shape, &value, result); }
            Carry::Value => return Ok(Some(value)),
        }
        Ok(None)
    }
}
