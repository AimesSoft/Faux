use crate::abi::Id;
use crate::ir::{IntArithmetic, Op, Region, Site};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufWriter, Write};
use std::sync::OnceLock;

pub(crate) enum Code<'a> {
    Original,
    Store(&'a Id, Value),
    Reuse(&'a Id, &'a Id),
    AddProven,
}

fn flags() -> u8 {
    static FLAGS: OnceLock<u8> = OnceLock::new();
    *FLAGS.get_or_init(|| match std::env::var("C32_MODE").as_deref() {
        Ok("fold") => 1,
        Ok("range") => 2,
        Ok("cse") => 4,
        Ok("all") => 7,
        Ok("base") | Err(_) => 0,
        Ok(_) => panic!("未知的装载优化模式"),
    })
}

pub(crate) fn lower(region: &Region) -> Vec<Code<'_>> {
    use Op::*;
    let flags = flags();
    if flags == 0 {
        return Vec::new();
    }
    let mut entries = BTreeSet::<Site>::new();
    for step in &region.steps {
        let targets = match &step.op {
            Jump(end) | Back(end) | Row(_, _, end) | AdvanceQuery(_, _, end)
            | AdvanceArray(_, _, end) | AdvanceInput(_, _, end) | AdvanceFrozen(_, _, end)
            | ProbeComponentPlace(_, _, _, _, end) | ProbePlace(_, _, _, end) => vec![end],
            Branch(_, yes, no) => vec![yes, no],
            _ => vec![],
        };
        entries.extend(targets.into_iter().map(|target| target.parse::<Site>().unwrap()));
    }
    let mut constants = BTreeMap::<&Id, Value>::new();
    let mut ranges = BTreeMap::<&Id, (i64, i64)>::new();
    let mut expressions = BTreeMap::<(u8, &Id, &Id), &Id>::new();
    let full = (i64::from(i32::MIN), i64::from(i32::MAX));
    region.steps.iter().map(|step| {
        if entries.contains(&step.site) {
            constants.clear(); ranges.clear(); expressions.clear();
        }
        let integer = |slot| constants.get(slot).and_then(Value::as_i64).and_then(|n| i32::try_from(n).ok());
        let mut expression = None;
        let (dst, value, range, proven) = match &step.op {
            Int(dst, value) => (dst, Some(json!(value)), None, false),
            Add(dst, left, right) => {
                expression = Some((0, left, right));
                let (lo, hi) = ranges.get(left).copied().unwrap_or(full);
                let (other_lo, other_hi) = ranges.get(right).copied().unwrap_or(full);
                let sum = (lo + other_lo, hi + other_hi);
                let proven = sum.0 >= full.0 && sum.1 <= full.1;
                (dst, integer(left).zip(integer(right)).and_then(|(left,right)| left.checked_add(right)).map(|value| json!(value)), proven.then_some(sum), proven)
            }
            Less(dst, left, right) => {
                expression = Some((1, left, right));
                (dst, integer(left).zip(integer(right)).map(|(left,right)| json!(left < right)), None, false)
            }
            Arithmetic32(dst, IntArithmetic::Rem, left, right) => {
                expression = Some((2, left, right));
                let divisor = integer(right).filter(|value| *value != 0);
                let bound = divisor.map(|value| i64::from(value).abs() - 1);
                (dst, integer(left).zip(divisor).map(|(left,right)| json!(left.wrapping_rem(right))), bound.map(|bound| (-bound,bound)), false)
            }
            Copy(dst, src) => (dst, constants.get(src).cloned(), ranges.get(src).copied(), false),
            RegistryLookup(dst, key, rows) => (dst, constants.get(key).and_then(Value::as_str).and_then(|key| rows.get(key)).cloned(), None, false),
            _ => {
                constants.clear(); ranges.clear(); expressions.clear();
                return Code::Original;
            }
        };
        let previous = expression.and_then(|key| expressions.get(&key).copied());
        expressions.retain(|(_, left, right), result| left != &dst && right != &dst && result != &dst);
        if let Some(key @ (_, left, right)) = expression && left != dst && right != dst {
            expressions.insert(key, dst);
        }
        constants.remove(dst);
        ranges.remove(dst);
        if let Some(value) = &value {
            if let Some(number) = value.as_i64() {
                ranges.insert(dst, (number, number));
            }
            constants.insert(dst, value.clone());
        } else if let Some(range) = range {
            ranges.insert(dst, range);
        }
        if flags & 1 != 0 && !matches!(step.op, Int(..)) && let Some(value) = value {
            Code::Store(dst, value)
        } else if flags & 4 != 0 && let Some(previous) = previous {
            Code::Reuse(dst, previous)
        } else if flags & 2 != 0 && proven {
            Code::AddProven
        } else {
            Code::Original
        }
    }).collect()
}

pub(crate) fn record(frame: u64, segment: u64, activation: u64, region: &str, pc: usize, op: &Op) {
    use std::cell::RefCell;
    use std::fs::File;
    thread_local! {
        static TRACE: RefCell<Option<BufWriter<File>>> = RefCell::new(std::env::var_os("C32_TRACE").map(|path| BufWriter::new(File::create(path).unwrap())));
    }
    TRACE.with_borrow_mut(|trace| {
        if let Some(output) = trace {
            let tag = serde_json::to_value(op).unwrap();
            let name = tag.as_str().or_else(|| tag.as_object()?.keys().next().map(String::as_str)).unwrap();
            writeln!(output, "{frame}\t{segment}\t{activation}\t{region}\t{pc}\t{name}").unwrap();
        }
    });
}
