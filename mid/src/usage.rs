//! 执行形操作对槽的读写：读哪些槽，每个出口写哪些槽。构形、结构校验和求值共用这一张表。
//!
//! 写的槽按参考执行器写入的顺序列出、不重复；原地推进的游标既是读也是写。调用和进入下层的
//! 正常出口写的是返回时落下的结果槽。

use faux_exec::{
    abi::Id,
    ir::{Op, PlaceProjection},
};

/// 一个执行形操作的槽用法。
pub struct Usage<'a> {
    pub reads: Vec<&'a Id>,
    /// 正常出口写的槽：只有一个出口的操作就是它唯一的出口。
    pub writes: Vec<&'a Id>,
    /// 带第二个出口的操作的耗尽出口。
    pub second: Option<Second<'a>>,
}

/// 耗尽出口：去向的位点，及这条边上写的槽。
pub struct Second<'a> {
    pub target: &'a Id,
    pub writes: Vec<&'a Id>,
}

/// 控制操作：在优化形里是专门的终结指令，不能作原样指令。
pub fn control(op: &Op) -> bool {
    use Op::*;
    matches!(
        op,
        Call(..) | Next(..) | Yield | Return(_) | Jump(_) | Back(_) | Branch(..)
    )
}

/// 执行形操作的槽用法。
pub fn usage(op: &Op) -> Usage<'_> {
    use Op::*;
    match op {
        Int(dst, _)
        | Const(dst, _)
        | Snapshot(dst)
        | Events(dst, _)
        | Spawn(dst)
        | OpenEntities(dst, _)
        | OpenQuery(dst, ..)
        | OpenInputs(dst, _)
        | OpenFrozen(dst, ..)
        | Resource(dst, _)
        | Component(dst, ..)
        | Open(dst, _) => one(vec![], vec![dst]),
        Adjust { dst, src, conditional, .. } => one(std::iter::once(src)
            .chain(conditional.iter().map(|(flag, _)| flag)).collect(), vec![dst]),
        Convert(dst, src)
        | ProbeComponent(dst, src, _)
        | EntityComponent(dst, src, ..)
        | OpenArray(dst, src, _)
        | RegistryLookup(dst, src, _)
        | Copy(dst, src)
        | PackSum(dst, _, src)
        | IsCase(dst, src, _)
        | Local(dst, src)
        | ReadOnlyLocal(dst, src)
        | BorrowRead(dst, src)
        | IntegerRepr(dst, src)
        | TakeLocal(dst, src)
        | Field(dst, src, _)
        | Case(dst, src, _)
        | Read(dst, src)
        | TryRead(dst, src) => one(vec![src], vec![dst]),
        Add(dst, left, right)
        | Add64(dst, left, right)
        | Arithmetic32(dst, _, left, right)
        | Numeric(dst, _, left, right)
        | Equal(dst, left, right, _)
        | Less(dst, left, right)
        | ProbeIndex(dst, left, right)
        | Index(dst, left, right)
        | Key(dst, left, right)
        | KeyPlace(dst, left, right) => one(vec![left, right], vec![dst]),
        Builtin(dst, _, args, _) | ExternCall(dst, _, args, _) => {
            one(args.iter().collect(), vec![dst])
        }
        PackRecord(dst, fields) => one(fields.values().collect(), vec![dst]),
        Mark | Charge(_) | ChargeNext | Todo | Detach(..) | Yield | Jump(_) | Back(_) => {
            one(vec![], vec![])
        }
        GuardInout(slots, _) => one(slots.iter().collect(), vec![]),
        Start(_, args) => one(args.values().collect(), vec![]),
        Schedule(_, args, delay) => one(args.values().chain([delay]).collect(), vec![]),
        Emit(_, src)
        | Install(_, _, src)
        | Destroy(src)
        | DetachEntity(src, _)
        | Sort(src)
        | Clear(src)
        | Return(src)
        | Branch(src, ..) => one(vec![src], vec![]),
        Attach(entity, _, src) => one(vec![entity, src], vec![]),
        Write(dst, src) | Remove(dst, src) | Erase(dst, src) => one(vec![dst, src], vec![]),
        Put(dst, key, src) | Insert(dst, key, src) => one(vec![dst, key, src], vec![]),
        AdvanceEntity(dst, cursor) => one(vec![cursor], vec![cursor, dst]),
        Call(dst, _, args) | Next(dst, args) => one(args.values().collect(), vec![dst]),
        ProbeComponentPlace(dst, entity, .., end) => two(vec![entity], vec![dst], end, vec![]),
        ProbePlace(dst, base, projection, end) => {
            let mut reads = vec![base];
            if let PlaceProjection::Index(slot) | PlaceProjection::Key(slot) = projection {
                reads.push(slot);
            }
            two(reads, vec![dst], end, vec![])
        }
        AdvanceQuery(cursor, bindings, end) => {
            let mut writes = vec![cursor];
            for binding in bindings.iter().flatten() {
                if !writes.contains(&binding) {
                    writes.push(binding);
                }
            }
            two(vec![cursor], writes, end, vec![cursor])
        }
        AdvanceInput(cursor, dst, end) | AdvanceFrozen(cursor, dst, end) => two(
            vec![cursor],
            [cursor].into_iter().chain(dst).collect(),
            end,
            vec![],
        ),
        AdvanceArray(cursor, dst, end) => two(vec![cursor], vec![cursor, dst], end, vec![]),
        Row(dst, cursor, end) => two(vec![cursor], vec![cursor, dst], end, vec![cursor]),
    }
}

fn one<'a>(reads: Vec<&'a Id>, writes: Vec<&'a Id>) -> Usage<'a> {
    Usage {
        reads,
        writes,
        second: None,
    }
}

fn two<'a>(
    reads: Vec<&'a Id>,
    writes: Vec<&'a Id>,
    target: &'a Id,
    second: Vec<&'a Id>,
) -> Usage<'a> {
    Usage {
        reads,
        writes,
        second: Some(Second {
            target,
            writes: second,
        }),
    }
}
