use crate::ir::*;
use Ty::I;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mode {
    Check,
    Wrap,
    Sat,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Num {
    Int(u16, bool, Mode),
    Fix,
    F32,
    F64,
}
impl Num {
    pub fn ty(self) -> Ty {
        match self {
            Self::Int(bits, ..) => I(bits),
            Self::Fix => I(64),
            Self::F32 => Ty::F32,
            Self::F64 => Ty::F64,
        }
    }
}
pub fn guard(fun: &mut Fun, bad: &Val, status: i32) {
    let fail = fun.block();
    let good = fun.block();
    fun.branch(bad, fail, good);
    fun.enter(fail);
    fun.fail(status);
    fun.enter(good);
}
fn extend(fun: &mut Fun, val: &Val, signed: bool) -> Val {
    fun.cast(if signed { "sext" } else { "zext" }, val, I(128))
}
fn fit(
    fun: &mut Fun,
    val: Val,
    bits: u16,
    signed: bool,
    mode: Mode,
    unsigned_product: bool,
) -> Val {
    let low = int(128, if signed { -(1 << (bits - 1)) } else { 0 });
    let high = int(128, (1i128 << (bits - u16::from(signed))) - 1);
    let mut result = val;
    if mode != Mode::Wrap {
        let below = fun.cmp(if unsigned_product { "ult" } else { "slt" }, &result, &low);
        let above = fun.cmp(if unsigned_product { "ugt" } else { "sgt" }, &result, &high);
        match mode {
            Mode::Check => {
                let bad = fun.bin("or", &below, &above);
                guard(fun, &bad, 1);
            }
            Mode::Sat => {
                result = fun.select(&below, &low, &result);
                result = fun.select(&above, &high, &result);
            }
            _ => unreachable!(),
        }
    }
    fun.cast("trunc", &result, I(bits))
}
pub fn binary(fun: &mut Fun, num: Num, op: &str, left: &Val, right: &Val) -> Val {
    assert!(
        left.ty == num.ty() && right.ty == num.ty(),
        "数值操作类型不符"
    );
    if matches!(num, Num::F32 | Num::F64) {
        return fun.bin(&format!("f{op}"), left, right);
    }
    let (bits, signed, mode) = match num {
        Num::Int(b, s, m) => (b, s, m),
        Num::Fix => (64, true, Mode::Check),
        _ => unreachable!(),
    };
    let mut lhs = extend(fun, left, signed);
    let rhs = extend(fun, right, signed);
    if matches!(op, "shl" | "shr") && matches!(num, Num::Int(..)) {
        let last = int(128, 127);
        let zero = int(128, 0);
        if op == "shr" {
            let below = fun.cmp("slt", &rhs, &zero);
            let positive = fun.select(&below, &zero, &rhs);
            let above = fun.cmp("ugt", &positive, &last);
            let count = fun.select(&above, &last, &positive);
            let result = fun.bin("ashr", &lhs, &count);
            return fun.cast("trunc", &result, I(bits));
        }
        let count = fun.bin("and", &rhs, &last);
        let shifted = fun.bin("shl", &lhs, &count);
        if mode == Mode::Wrap {
            return fun.cast("trunc", &shifted, I(bits));
        }
        let back = fun.bin("ashr", &shifted, &count);
        let lost = fun.cmp("ne", &back, &lhs);
        let invalid = fun.cmp("ugt", &rhs, &last);
        let bad = fun.bin("or", &lost, &invalid);
        let exact = if mode == Mode::Check {
            guard(fun, &bad, 1);
            shifted
        } else {
            fun.select(
                &bad,
                &int(128, (1i128 << (bits - u16::from(signed))) - 1),
                &shifted,
            )
        };
        return fit(fun, exact, bits, signed, mode, false);
    }
    if matches!(op, "div" | "rem") {
        let zero = fun.cmp("eq", &rhs, &int(128, 0));
        guard(fun, &zero, 2);
    }
    if num == Num::Fix && op == "div" {
        lhs = fun.bin("shl", &lhs, &int(128, 32));
    }
    let opcode = match op {
        "div" if signed => "sdiv",
        "rem" if signed => "srem",
        "div" => "udiv",
        "rem" => "urem",
        "add" | "sub" | "mul" => op,
        _ => panic!("未知算术操作"),
    };
    let mut result = fun.bin(opcode, &lhs, &rhs);
    if num == Num::Fix && op == "mul" {
        result = fun.bin("ashr", &result, &int(128, 32));
    }
    fit(fun, result, bits, signed, mode, !signed && op == "mul")
}
pub fn shift(
    fun: &mut Fun,
    num: Num,
    rhs_num: Num,
    leftward: bool,
    left: &Val,
    right: &Val,
) -> Val {
    let Num::Int(bits, signed, mode) = num else {
        unreachable!("移位左侧不是整数")
    };
    let Num::Int(_, rhs_signed, _) = rhs_num else {
        unreachable!("移位右侧不是整数")
    };
    let lhs = extend(fun, left, signed);
    let rhs = extend(fun, right, rhs_signed);
    let zero = int(128, 0);
    let last = int(128, 127);
    let above = fun.cmp("sgt", &rhs, &last);
    let below = fun.cmp("slt", &rhs, &zero);
    if !leftward {
        let nonnegative = fun.select(&below, &zero, &rhs);
        let count = fun.select(&above, &last, &nonnegative);
        let shifted = fun.bin("ashr", &lhs, &count);
        return fun.cast("trunc", &shifted, I(bits));
    }
    let count = fun.bin("and", &rhs, &last);
    let shifted = fun.bin("shl", &lhs, &count);
    if mode == Mode::Wrap {
        return fun.cast("trunc", &shifted, I(bits));
    }
    let restored = fun.bin("ashr", &shifted, &count);
    let lost = fun.cmp("ne", &restored, &lhs);
    let out_of_range = fun.bin("or", &above, &below);
    let bad = fun.bin("or", &out_of_range, &lost);
    let exact = if mode == Mode::Check {
        guard(fun, &bad, 1);
        shifted
    } else {
        fun.select(
            &bad,
            &int(128, (1i128 << (bits - u16::from(signed))) - 1),
            &shifted,
        )
    };
    fit(fun, exact, bits, signed, mode, false)
}
pub fn convert(fun: &mut Fun, module: &mut Module, from: Num, to: Num, value: &Val) -> Val {
    assert_eq!(value.ty, from.ty(), "转换源类型不符");
    if from == to {
        return value.clone();
    }
    let floating = |n| matches!(n, Num::F32 | Num::F64);
    if floating(from) && floating(to) {
        return fun.cast(
            if from == Num::F32 { "fpext" } else { "fptrunc" },
            value,
            to.ty(),
        );
    }
    if floating(to) {
        let signed = !matches!(from, Num::Int(_, false, _));
        if from == Num::Fix {
            let float = fun.cast("sitofp", value, Ty::F64);
            let scale = fun.cast("sitofp", &int(64, 1 << 32), Ty::F64);
            let result = fun.bin("fdiv", &float, &scale);
            return if to == Num::F32 {
                fun.cast("fptrunc", &result, Ty::F32)
            } else {
                result
            };
        }
        return fun.cast(if signed { "sitofp" } else { "uitofp" }, value, to.ty());
    }
    let mut exact = if floating(from) {
        let mut fp = if from == Num::F32 {
            fun.cast("fpext", value, Ty::F64)
        } else {
            value.clone()
        };
        if to == Num::Fix {
            let scale = fun.cast("sitofp", &int(64, 1 << 32), Ty::F64);
            fp = fun.bin("fmul", &fp, &scale);
            module.declare("llvm.round.f64", Sig(Ty::F64, vec![Ty::F64]));
            fp = fun.call("llvm.round.f64", &Sig(Ty::F64, vec![Ty::F64]), &[&fp]);
        }
        let bits = if to == Num::Fix { 64 } else { 128 };
        let name = format!("llvm.fptosi.sat.i{bits}.f64");
        module.declare(&name, Sig(I(bits), vec![Ty::F64]));
        let result = fun.call(&name, &Sig(I(bits), vec![Ty::F64]), &[&fp]);
        if to == Num::Fix {
            return result;
        }
        result
    } else {
        extend(fun, value, !matches!(from, Num::Int(_, false, _)))
    };
    if from == Num::Fix {
        exact = fun.bin("sdiv", &exact, &int(128, 1 << 32));
    }
    match to {
        Num::Fix => {
            exact = fun.bin("shl", &exact, &int(128, 32));
            fit(fun, exact, 64, true, Mode::Check, false)
        }
        Num::Int(b, s, m) => fit(fun, exact, b, s, m, false),
        _ => unreachable!(),
    }
}
