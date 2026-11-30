use faux::{
    ast::BinOp,
    code::{self, Float, Instr, Value},
    vm::{Machine, Outcome, Trouble},
};
use faux_native::{ir::*, number::*};
use serde_json::json;
use std::{fs, process::Command, rc::Rc};
fn vm_num(num: Num) -> code::Num {
    match num {
        Num::Fix => code::Num::Fix,
        Num::F32 => code::Num::F32,
        Num::F64 => code::Num::F64,
        Num::Int(bits, signed, mode) => code::Num::Int {
            bits: bits as u8,
            signed,
            over: match mode {
                Mode::Check => code::Over::Fault,
                Mode::Wrap => code::Over::Wrap,
                Mode::Sat => code::Over::Saturate,
            },
        },
    }
}
fn type_key(num: Num) -> u64 {
    match num {
        Num::Fix => 1,
        Num::F32 => 2,
        Num::F64 => 3,
        Num::Int(width, signed, mode) => u64::from(width) * 8 + u64::from(signed) * 4 + mode as u64,
    }
}
fn unpack(fun: &mut Fun, raw: &Val, num: Num) -> Val {
    match num.ty() {
        Ty::I(64) => raw.clone(),
        Ty::I(bits) => fun.cast("trunc", raw, Ty::I(bits)),
        Ty::F64 => fun.bits(raw, Ty::F64),
        Ty::F32 => {
            let low = fun.cast("trunc", raw, Ty::I(32));
            fun.bits(&low, Ty::F32)
        }
        _ => unreachable!(),
    }
}
fn pack(fun: &mut Fun, value: &Val, num: Num) -> Val {
    let value = match num {
        Num::F64 => return fun.bits(value, Ty::I(64)),
        Num::F32 => fun.bits(value, Ty::I(32)),
        _ => value.clone(),
    };
    if num.ty() == Ty::I(64) {
        value
    } else {
        fun.cast("zext", &value, Ty::I(64))
    }
}
fn data(num: Num) -> Vec<Value> {
    match num {
        Num::Int(bits, signed, _) => {
            let high = (1i128 << (bits - u16::from(signed))) - 1;
            let low = if signed { -high - 1 } else { 0 };
            [
                low,
                low + 1,
                0,
                1,
                2,
                high - 1,
                high,
                if signed { -1 } else { 3 },
                i128::from(bits),
            ]
            .map(Value::Int)
            .to_vec()
        }
        Num::Fix => [
            i64::MIN,
            i64::MAX,
            -(1 << 32) - 1,
            -1,
            0,
            1,
            1 << 31,
            1 << 32,
        ]
        .map(Value::Fix)
        .to_vec(),
        Num::F32 | Num::F64 => [
            -3.75,
            -0.,
            0.,
            1.,
            1.5,
            2147483648.,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NAN,
        ]
        .map(|v| Value::Float(Float(v)))
        .to_vec(),
    }
}
fn raw(value: &Value, num: Num) -> u64 {
    match (value, num) {
        (Value::Fix(x), _) => *x as u64,
        (Value::Int(x), Num::Int(bits, ..)) => (*x as u64) & (u64::MAX >> (64 - bits)),
        (Value::Float(x), Num::F32) => (x.0 as f32).to_bits().into(),
        (Value::Float(x), Num::F64) => x.0.to_bits(),
        _ => unreachable!(),
    }
}
#[test]
fn compare_vm() {
    let mut types = vec![Num::Fix, Num::F32, Num::F64];
    for bits in [8, 16, 32, 64] {
        for signed in [false, true] {
            for mode in [Mode::Check, Mode::Wrap, Mode::Sat] {
                types.push(Num::Int(bits, signed, mode));
            }
        }
    }
    let mut module = Module::default();
    let mut cases = vec![];
    let mut func_to = std::collections::HashMap::<String, Num>::new();
    let mut serial = 0;
    for &from in &types {
        let mut operations = vec![
            ("add", BinOp::Add),
            ("sub", BinOp::Sub),
            ("mul", BinOp::Mul),
            ("div", BinOp::Div),
            ("rem", BinOp::Rem),
        ];
        if matches!(from, Num::Int(..)) {
            operations.extend([("shl", BinOp::Shl), ("shr", BinOp::Shr)]);
        }
        let mut work: Vec<_> = operations
            .into_iter()
            .map(|(name, op)| (name, Some(op), from))
            .collect();
        work.extend(types.iter().map(|&to| ("convert", None, to)));
        for (op, vm_op, to) in work {
            let name = format!("numeric{serial}");
            func_to.insert(name.clone(), to);
            serial += 1;
            let word = Ty::I(64);
            let ptr = Ty::Ptr;
            let mut fun = Fun::new(
                &name,
                Sig(
                    Ty::I(32),
                    vec![word, word, ptr, word, word, ptr, ptr, ptr, ptr],
                ),
            );
            let source = match op {
                "add" => 1,
                "sub" => 2,
                "mul" => 3,
                "div" => 4,
                "rem" => 5,
                "shl" => 6,
                "shr" => 7,
                "convert" => 8,
                _ => unreachable!(),
            };
            let node = (source << 24) | (type_key(from) << 12) | type_key(to);
            let ordinal = if vm_op.is_some() { 2 } else { 1 };
            fun.fault_site(vec![
                (fun.output(5, word), fun.arg(3)),
                (fun.output(6, word), fun.arg(4)),
                (fun.output(7, word), int(64, node.into())),
                (fun.output(8, word), int(64, ordinal)),
            ]);
            let a = fun.arg(0);
            let b = fun.arg(1);
            let left = unpack(&mut fun, &a, from);
            let right = unpack(&mut fun, &b, from);
            let result = if vm_op.is_some() {
                binary(&mut fun, from, op, &left, &right)
            } else {
                convert(&mut fun, &mut module, from, to, &left)
            };
            let bits = pack(&mut fun, &result, to);
            fun.store(&fun.output(2, Ty::I(64)), &bits);
            fun.ret(&int(32, 0));
            module.add(fun);
            let instr = if let Some(code) = vm_op {
                Instr::Bin(code, Some(vm_num(from)), 2, 0, 1)
            } else {
                Instr::Convert(2, 0, vm_num(to))
            };
            let mut program = code::Program::default();
            program.funcs.push(code::Func {
                name: name.clone(),
                module: "base".into(),
                slots: 3,
                code: vec![instr, Instr::Ret(2)],
                origin: vec![],
                sites: vec![],
            });
            let mut vm = Machine::new(Rc::new(program), &[]);
            let values = data(from);
            for left in &values {
                for right in values
                    .iter()
                    .take(if vm_op.is_some() { values.len() } else { 1 })
                {
                    let task = vm.task(0, vec![left.clone(), right.clone()]);
                    let (status, out) = match vm.run(task) {
                        Ok(Outcome::Done(value)) => (0, raw(&value, to)),
                        Err(fault) => {
                            assert_eq!((fault.func, fault.pc), (0, 0));
                            (
                                match fault.trouble {
                                    Trouble::Overflow => 1,
                                    Trouble::DivideByZero => 2,
                                    _ => panic!("意外故障"),
                                },
                                0xfeedface,
                            )
                        }
                        _ => panic!("意外挂起"),
                    };
                    let frame = 17 + cases.len() % 73;
                    let segment = cases.len() % 6;
                    let fault = if status == 0 {
                        None
                    } else {
                        Some(json!([frame, segment, node, ordinal]))
                    };
                    cases.push(json!([
                        name,
                        raw(left, from),
                        raw(right, from),
                        frame,
                        segment,
                        [status, out, fault]
                    ]));
                }
            }
        }
    }
    let dir = std::path::Path::new("generated/numeric");
    fs::create_dir_all(dir).unwrap();
    let ll_path = dir.join("numeric.ll");
    let lib_path = dir.join(format!("numeric.{}", std::env::consts::DLL_EXTENSION));
    fs::write(&ll_path, module.finish()).unwrap();
    fs::write(
        dir.join("vectors.json"),
        serde_json::to_vec(&cases).unwrap(),
    )
    .unwrap();
    let mut clang = Command::new(faux_native::aot::find_clang().unwrap());
    clang.args([
        "-O2",
        if cfg!(target_vendor = "apple") { "-dynamiclib" } else { "-shared" },
        "-Wno-override-module",
    ]);
    if cfg!(windows) {
        if cfg!(target_env = "msvc") {
            clang.arg("-rtlib=compiler-rt");
        }
        let def_path = dir.join("numeric.def");
        let mut def = String::from("EXPORTS\n");
        for i in 0..serial {
            def.push_str(&format!("  numeric{i}\n"));
        }
        fs::write(&def_path, def).unwrap();
        clang.arg("-Xlinker").arg(format!("/DEF:{}", def_path.display()));
    } else {
        clang.arg("-fPIC");
    }
    assert!(
        clang
            .arg(&ll_path)
            .arg("-o")
            .arg(&lib_path)
            .status()
            .unwrap()
            .success()
    );
    type NumericFn = unsafe extern "C" fn(
        u64,
        u64,
        *mut u64,
        u64,
        u64,
        *mut u64,
        *mut u64,
        *mut u64,
        *mut u64,
    ) -> u32;
    let library = unsafe { faux_native::program::run::Library::open(&lib_path).unwrap() };
    let mut funcs = std::collections::HashMap::<String, NumericFn>::new();
    for row in &cases {
        let arr = row.as_array().unwrap();
        let name = arr[0].as_str().unwrap();
        let left = arr[1].as_u64().unwrap();
        let right = arr[2].as_u64().unwrap();
        let frame = arr[3].as_u64().unwrap();
        let segment = arr[4].as_u64().unwrap();
        let expected = arr[5].as_array().unwrap();
        let exp_status = expected[0].as_u64().unwrap() as u32;
        let exp_out = expected[1].as_u64().unwrap();
        let exp_fault = expected[2].as_array().map(|f| {
            [
                f[0].as_u64().unwrap(),
                f[1].as_u64().unwrap(),
                f[2].as_u64().unwrap(),
                f[3].as_u64().unwrap(),
            ]
        });
        let func = *funcs.entry(name.to_string()).or_insert_with(|| unsafe {
            std::mem::transmute::<*mut std::ffi::c_void, NumericFn>(library.symbol(name).unwrap())
        });
        let mut result = 0xfeedfaceu64;
        let mut fields = [u64::MAX; 4];
        let status = unsafe {
            func(
                left,
                right,
                &mut result,
                frame,
                segment,
                &mut fields[0],
                &mut fields[1],
                &mut fields[2],
                &mut fields[3],
            )
        };
        let fault = if status == 0 {
            assert_eq!(fields, [u64::MAX; 4], "{name} ({left}, {right})");
            None
        } else {
            Some(fields)
        };
        let same_out = result == exp_out
            || (status == 0
                && match func_to[name] {
                    Num::F32 => {
                        f32::from_bits(result as u32).is_nan()
                            && f32::from_bits(exp_out as u32).is_nan()
                    }
                    Num::F64 => f64::from_bits(result).is_nan() && f64::from_bits(exp_out).is_nan(),
                    _ => false,
                });
        assert!(
            status == exp_status && same_out && fault == exp_fault,
            "{name} ({left}, {right}): got ({status}, {result}, {fault:?}), expected ({exp_status}, {exp_out}, {exp_fault:?})"
        );
    }
}
