//! 原生区域同步调用解释执行的函数。模组只改了被调者时，调用者仍跑原生代码，
//! 到调用处经宿主桥回到解释器，返回后接着跑。

use super::*;
use crate::{code::{Register, WordLayout, word_layout}, opt::Shape};

/// 可从区域里进入的解释函数。参数和返回值能平铺成字的直接按字传，其余按执行形的值传。
pub struct MixedCode {
    session: Rc<()>,
    site: Site,
    target: usize,
    transfer: Rc<Transfer>,
    contiguous: bool,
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

// 此表仅供同一进程 ABI 下的同步、按值、原生到 VM 调用。两个计量入口
// 使用相同的 u64 窗口。目标、寄存器分配、预算和原始实参保存在各自的计划或帧中。
struct Transfer {
    params: Vec<Carry>,
    result: Carry,
    word_arity: Option<usize>,
}

impl Transfer {
    fn link(params: Vec<Carry>, result: Carry) -> Rc<Self> {
        let word_arity = params.iter().all(|p| matches!(p, Carry::Word(_))).then_some(params.len());
        let transfer = Self { params, result, word_arity };
        let (Some(_), &Carry::Word(result)) = (word_arity, &transfer.result) else {
            return Rc::new(transfer);
        };
        // 短表在链接时逐项核对参数和结果。弱引用不延长程序或描述符的寿命。
        thread_local! {
            static POOL: std::cell::RefCell<Vec<std::rc::Weak<Transfer>>> = const { std::cell::RefCell::new(Vec::new()) };
        }
        POOL.with_borrow_mut(|pool| {
            pool.retain(|entry| entry.strong_count() != 0);
            for entry in pool.iter().filter_map(std::rc::Weak::upgrade) {
                if matches!(entry.result, Carry::Word(layout) if layout == result)
                    && entry.word_arity == word_arity
                    && entry.params.iter().zip(&transfer.params).all(|(a, b)|
                        matches!((a,b), (Carry::Word(x), Carry::Word(y)) if x == y))
                {
                    return entry;
                }
            }
            let entry = Rc::new(transfer);
            if pool.len() == 64 { pool.remove(0); }
            pool.push(Rc::downgrade(&entry));
            entry
        })
    }

    fn prefix(&self, func: &Function) -> bool {
        self.word_arity == Some(func.params)
            && self.params.iter().enumerate().all(|(i, param)|
                matches!((param, func.registers.entries.get(i)),
                    (Carry::Word(x), Some(Register::Word(j, y))) if x == y && i == *j))
    }

    fn load_prefix(&self, frame: &mut Frame, words: &[u64]) {
        let banks = frame.regs.active();
        banks.words[..words.len()].copy_from_slice(words);
        let (whole, rest) = (words.len() / 64, words.len() % 64);
        banks.live[..whole].fill(!0);
        if rest != 0 { banks.live[whole] |= (1 << rest) - 1; }
        // next 需要原始窗口，不能让后来的寄存器写入影响它。
        if let Some(window) = &mut frame.window {
            let slots = Rc::make_mut(window);
            for ((slot, carry), bits) in slots.iter_mut().zip(&self.params).zip(words) {
                let Carry::Word(layout) = carry else { unreachable!() };
                *slot = layout.decode(*bits);
            }
        }
    }
}

pub enum MixedCodeArg<'a> {
    Words(&'a [u64]),
    Value(Value),
    /// 世界里的位置；被调者自己复验见证。
    Place(Place),
    /// 调用者的局部值：给被调者一份局部格，返回后从 [`MixedReturn::locals`] 取回。
    Local(Value),
    /// 与另一局部实参共享同一格，可指向它的记录字段或变体负载。
    /// `root` 是 Local 实参的序号，允许排在该投影之后。只回交一次整格。
    LocalAlias { root: usize, path: Vec<faux_runtime::Step> },
}

/// 一次调用交回的值。
pub struct MixedReturn {
    /// 不能按字传的返回值。
    pub value: Option<Value>,
    /// 各个 [`MixedCodeArg::Local`] 的新值，按参数次序。
    pub locals: Vec<Value>,
}

impl MixedCode {
    /// 只接受逐个按单字传入的标量。即使只占一个字，记录和位置也有各自的传法。
    pub fn word_arity(&self) -> Option<usize> {
        self.transfer.word_arity
    }

    /// 第 `index` 个参数是否按字传。
    pub fn flat(&self, index: usize) -> bool { !matches!(self.transfer.params[index], Carry::Value) }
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
        let transfer = Transfer::link(
            func.types[..func.params].iter().map(|ty| Carry::of(ty, cfg)).collect(),
            Carry::of(&Ty::Value(func.result.clone()), cfg),
        );
        // 两个域和两种计量方式可能重定向到不同函数。只有每种布局都连续时才能整段写入。
        let contiguous = [&self.driver.routes, &self.view_calls].into_iter().all(|routes| {
            [false, true].into_iter().all(|metered| {
                let index = routes.as_ref().map_or(target, |r| r.resolve(target, metered).0);
                transfer.prefix(&self.driver.code.funcs[index])
            })
        });
        let site = func.sites.first().cloned().unwrap_or_else(|| Site { node: region.into(), ordinal: 0 });
        Ok(MixedCode { session: self.identity.clone(), site, target, transfer, contiguous })
    }
}

impl MixedRegionContext<'_, '_> {
    /// 仅在调用时检查实际域的路由。同一通用桩也可能转入另一个原生入口。
    pub fn calls_vm(&self, code: &MixedCode, metered: bool) -> bool {
        Rc::ptr_eq(&code.session, self.driver.mixed_identity.as_ref().unwrap())
            && self.driver.resolve_call(code.target, metered.then_some(code.target)).1.is_none()
    }

    /// 同步调用期间借用原生标量窗口。寄存器顺序不同时仍按各自的槽号接收。
    pub fn interpret_words(&mut self, code: &MixedCode, metered: bool, words: &[u64],
        result: &mut [u64]) -> Result<MixedReturn, Failure>
    {
        if code.word_arity() != Some(words.len()) {
            return Err(self.failure(Fault::HostError, code.site.clone()));
        }
        let owner = metered.then(|| self.owner.unwrap_or(code.target));
        let (prefix, rest) = if code.contiguous { (Some(words), &[][..]) } else { (None, words) };
        self.driver.run_code(code, owner, prefix, rest.chunks_exact(1).map(MixedCodeArg::Words), result)
    }

    /// 执行到返回。调用者已计过这次调用的费，也查过可写实参互不重叠。能按字传的返回值写进 `result`，否则作为值交回。
    pub fn interpret<'a>(&mut self, code: &MixedCode, metered: bool, args: impl Iterator<Item = MixedCodeArg<'a>>,
        result: &mut [u64]) -> Result<MixedReturn, Failure>
    {
        let owner = metered.then(|| self.owner.unwrap_or(code.target));
        self.driver.run_code(code, owner, None, args, result)
    }
}

impl Driver<'_> {
    fn run_code<'a>(&mut self, code: &MixedCode, owner: Option<usize>, prefix: Option<&[u64]>, args: impl Iterator<Item = MixedCodeArg<'a>>,
        result: &mut [u64]) -> Result<MixedReturn, Failure>
    {
        // 借入的局部属于调用者，不能和被调者返回时清理的激活共用编号。
        // 实参、投影或执行失败时也立即收回这一组局部。
        let mut borrowed = None;
        let outcome = self.run_borrowed(code, owner, prefix, args, result, &mut borrowed);
        if let Some(activation) = borrowed { self.world.leave(activation); }
        outcome
    }

    fn run_borrowed<'a>(&mut self, code: &MixedCode, owner: Option<usize>, prefix: Option<&[u64]>, mut args: impl Iterator<Item = MixedCodeArg<'a>>,
        result: &mut [u64], borrowed: &mut Option<u64>) -> Result<MixedReturn, Failure>
    {
        let (frame, segment) = (self.frame - 1, self.segment);
        let invalid = || Failure { kind: Fault::HostError, frame, segment, site: code.site.clone() };
        // 传参描述可以跨版本共享。目标编号、路由与寄存器顺序只属于签发时的会话。
        if !Rc::ptr_eq(&code.session, self.mixed_identity.as_ref().unwrap())
            || match &code.transfer.result {
                Carry::Word(_) => result.len() != 1,
                Carry::Record(shape) => result.len() != shape.width(),
                _ => false,
            }
        {
            return Err(invalid());
        }
        let (target, native) = self.resolve_call(code.target, owner);
        self.serial += 1;
        let mut frame = self.reuse_frame(target, self.serial, owner, false);
        let func = &self.code.funcs[target];
        if let Some(words) = prefix { code.transfer.load_prefix(&mut frame, words); }
        let mut locals = Vec::new();
        let mut aliases = Vec::new();
        let remaining = if prefix.is_some() { &[][..] } else { &code.transfer.params[..] };
        for (reg, carry) in remaining.iter().enumerate() {
            let arg = args.next().ok_or_else(invalid)?;
            let slot = match (arg, carry) {
                (MixedCodeArg::Words(words), Carry::Word(layout)) if words.len() == 1 => {
                    if frame.window.is_none() && matches!(func.registers.entries[reg], Register::Word(_, own) if own == *layout) {
                        frame.regs.set_word(reg, words[0]);
                        continue;
                    }
                    layout.decode(words[0])
                }
                (MixedCodeArg::Words(words), Carry::Record(shape)) if words.len() == shape.width() =>
                    Slot::Flat(Rc::new(Flat { words: words.into(), shape: shape.clone(), value: Default::default() })),
                (MixedCodeArg::Value(value), Carry::Value) => {
                    let Ty::Value(layout) = &func.types[reg] else { return Err(invalid()) };
                    if !self.fits.internal(&value, layout, self.snapshots.len()) { return Err(invalid()); }
                    Slot::data(value, &func.types[reg])
                }
                (MixedCodeArg::Place(place), Carry::Place(_)) => Slot::Location(place),
                (MixedCodeArg::Local(value), Carry::Place(layout)) => {
                    let activation = *borrowed.get_or_insert_with(|| {
                        self.serial += 1;
                        self.serial
                    });
                    let place = native_local(self, activation, layout, &value).map_err(|_| invalid())?;
                    locals.push((reg, place.clone(), layout));
                    Slot::Location(place)
                }
                (MixedCodeArg::LocalAlias { root, path }, Carry::Place(layout)) => {
                    aliases.push((reg, layout, root, path));
                    continue;
                }
                _ => return Err(invalid()),
            };
            if let Some(window) = &mut frame.window { Rc::make_mut(window)[reg] = slot.clone(); }
            frame.regs.set(reg, slot);
        }
        if args.next().is_some() { return Err(invalid()); }
        // 先建立所有局部根，再沿运行时位置投影。投影和转发给 next 的
        // 原始窗口必须使用同样的见证，不能在返回时回写一份陈旧的副本。
        for (reg, layout, root, path) in aliases {
            let (_, base, root_layout) = locals.iter().find(|(arg, ..)| *arg == root).ok_or_else(invalid)?;
            let mut place = base.clone();
            let mut ty = *root_layout;
            for step in path {
                let ids = self.world.runtime_ids();
                ty = match (&self.code.cfg.layouts[ty], &step) {
                    (Layout::Record(fields), faux_runtime::Step::Field(id)) =>
                        ids.fields.identity(*id).and_then(|key| fields.get(key)),
                    (Layout::Sum(arms), faux_runtime::Step::Case(id)) =>
                        ids.variants.identity(*id).and_then(|key| arms.get(key)),
                    _ => None,
                }.ok_or_else(invalid)?;
                place = self.world.project(&place, step).map_err(|_| invalid())?;
            }
            if ty != layout { return Err(invalid()); }
            let slot = Slot::Location(place);
            if let Some(window) = &mut frame.window { Rc::make_mut(window)[reg] = slot.clone(); }
            frame.regs.set(reg, slot);
        }
        if native.is_none() { crate::count::crossing(false); }
        frame.native = native;
        let mut stack = self.stack_with(frame);
        let exit = self.execute::<false, true>(&mut stack)?;
        if stack.frames.capacity() != 0 { self.task_stacks.push(stack.frames); }
        let cfg = &self.code.cfg;
        let mut back = Vec::with_capacity(locals.len());
        for (_, place, layout) in &locals {
            back.push(self.world.take_local(borrowed.unwrap(), place, cfg, layout).map_err(|_| invalid())?);
        }
        let locals = back;
        // 沿用 Slot::value 和 WordLayout::encode 的截断、符号扩展与布尔规范化。
        if let (SegmentExit::Returned(Slot::Cell(bits), func, src), Carry::Word(word)) = (&exit, &code.transfer.result)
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
        if let (SegmentExit::Returned(Slot::Flat(flat), ..), Carry::Record(_)) = (&exit, &code.transfer.result) {
            result.copy_from_slice(&flat.words);
            return Ok(MixedReturn { value: None, locals });
        }
        let value = exit.value(self.code);
        match &code.transfer.result {
            Carry::Word(layout) => result[0] = layout.encode(value),
            Carry::Record(shape) => { opt::record_words(shape, &value, result); }
            Carry::Value => return Ok(MixedReturn { value: Some(value), locals }),
            Carry::Place(_) => unreachable!("返回值不是位置"),
        }
        Ok(MixedReturn { value: None, locals })
    }
}

#[cfg(test)]
mod tests;
