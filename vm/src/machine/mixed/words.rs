//! 同步区域直接借调用者的寄存器。按调用点链接参数顺序和两种计量入口，
//! 不建被调者的解释帧，也不改变可序列化的字节码和恢复点。

use super::*;

/// 与逻辑值入口执行同一段代码；只在实体号可直用时进入，不得挂起。
pub type MixedNativeWords = Rc<dyn Fn(&mut MixedNativeContext<'_, '_>, MixedWords<'_>) -> Result<(), Failure>>;

/// 参数和结果可能复用寄存器，先读完参数，正常返回后才写结果。
pub struct MixedWords<'a> {
    regs: &'a mut Registers,
    call: &'a Call,
}

impl MixedWords<'_> {
    pub fn params(&self, out: &mut [u64]) {
        let banks = self.regs.banks();
        assert_eq!(out.len(), self.call.params.len());
        for (word, &index) in out.iter_mut().zip(&self.call.params) {
            *word = banks.words[index];
        }
    }

    pub fn finish(self, result: &[u64]) {
        match &self.call.result {
            Output::Word(index) => self.regs.active().write_word(*index, result[0]),
            Output::Unit(reg, empty) => self.regs.set(*reg, Slot::Shared(empty.clone())),
        }
    }
}

enum Output {
    Word(usize),
    Unit(Reg, Rc<Value>),
}

struct Call {
    target: usize,
    entries: [Option<MixedNativeWords>; 2],
    charge: bool,
    layer: bool,
    params: Vec<usize>,
    result: Output,
}

impl Call {
    fn link(code: &Code, func: &Function, op: &Ins, routes: &[[Option<Route>; 2]]) -> Option<Self> {
        let (dst, target, layer, args, charge) = match op {
            Ins::Invoke { dst, target, layer, args } => (*dst, *target, *layer, args, false),
            Ins::Enter { dst, target, layer, args } => (*dst, *target, *layer, args, true),
            _ => return None,
        };
        let routes = &routes[target];
        let entries = std::array::from_fn(|i| match routes[i].as_ref().or(routes[0].as_ref()) {
            Some(Route::Native(_, words)) => words.clone(),
            _ => None,
        });
        let callee = &code.funcs[target];
        // 未补全的下层窗口、位置互斥检查和可挂起调用仍需完整解释帧。
        if entries.iter().all(Option::is_none) || callee.suspendable || args.len() != callee.params {
            return None;
        }
        let mut params = vec![0; callee.params];
        for &(param, src) in args {
            let Register::Word(index, _) = func.registers.entries[src] else { return None };
            params[param] = index;
        }
        let result = match func.registers.entries[dst] {
            Register::Word(index, _) => Output::Word(index),
            Register::Side(_) if matches!(&code.cfg.layouts[&callee.result], Layout::Record(fields) if fields.is_empty()) =>
                Output::Unit(dst, Rc::new(json!({}))),
            _ => return None,
        };
        Some(Self { target, entries, charge, layer, params, result })
    }
}

pub(super) struct Calls(Vec<Vec<Option<Rc<Call>>>>);

impl Calls {
    pub(super) fn link(code: &Code, routes: &[[Option<Route>; 2]]) -> Self {
        Self(code.funcs.iter().map(|func| {
            func.ops.iter().map(|op| Call::link(code, func, op, routes).map(Rc::new)).collect()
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
        let target = call.target;
        let owner = self.code.funcs[target].owner.as_ref().map(|_| target).or(frame.owner);
        let activation = if call.layer { frame.activation } else {
            self.serial += 1;
            self.serial
        };
        self.copied += call.params.len() as u64 * 8;
        let mut context = MixedNativeContext { driver: self, activation, owner, target };
        crate::count::native_call();
        let previous = crate::count::switch(crate::count::Owner::Native);
        let result = entry(&mut context, MixedWords { regs: &mut frame.regs, call: &call });
        crate::count::switch(previous);
        result?;
        if !call.layer { self.world.leave(activation); }
        frame.pc += 1;
        Ok(true)
    }
}
