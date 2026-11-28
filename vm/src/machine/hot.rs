use super::*;

#[derive(Clone, Copy)]
enum WordOp {
    Leaf(Reg, Reg, usize, i32, i32, i32),
    MulAdd(Reg, Reg, i32, Reg),
    MulRem(Reg, Reg, i32, i32),
    MapGet(Reg, Reg, Reg),
    MapPut(Reg, Reg, Reg),
    Exit,
    Int(Reg, i32),
    Add(Reg, Reg, Reg),
    Less(Reg, Reg, Reg, usize, usize),
    Step(Reg, Reg, Reg, usize),
    Mix(Reg, Reg, i32, Reg, i32),
    MixConst(Reg, Reg, i32, Reg, i32, i32),
    Field(Reg, Reg, usize),
    Index(Reg, Reg, Reg),
    Read(Reg, Reg),
    Write(Reg, Reg),
    FieldRead(Reg, Reg, usize, Reg),
    IndexRead(Reg, Reg, Reg, Reg),
    ArrayUpdate {
        fold: Option<Reg>,
        root: Reg,
        key: Reg,
        dst: Reg,
        tmp: Reg,
        acc: Reg,
        rhs: Reg,
        mul: i32,
        div: i32,
    },
    FieldUpdate {
        root: Reg,
        dst: Reg,
        tmp: Reg,
        acc: Reg,
        rhs: Reg,
        left: usize,
        right: usize,
        div: i32,
    },
    FieldAdd {
        root: Reg,
        dst: Reg,
        tmp: Reg,
        val: Reg,
        acc: Reg,
        rhs: Reg,
        left: usize,
        right: usize,
        div: i32,
    },
    AddRem(Reg, Reg, Reg, i32),
    Fixed(Fixed, Reg, Reg, Reg),
    QuarterAdd(Reg, Reg, Reg),
    Enter(Reg, usize, Reg, bool),
    Return(Reg),
}
#[derive(Clone, Copy)]
struct Link {
    base: usize,
    func: usize,
    pc: usize,
    dst: Reg,
    metered: bool,
}
pub(super) struct Engine {
    pub(super) columns: Vec<Vec<Option<Column>>>,
    ops: Vec<Vec<WordOp>>,
    words: Vec<u64>,
    links: Vec<Link>,
    offsets: Vec<Option<usize>>,
}
pub(super) struct Column {
    pub key: String,
    pub left: String,
    pub right: String,
    pub lhs: Reg,
    pub rhs: Reg,
    pub total: Reg,
    pub end: usize,
}
fn unused(func: &Function, entry: usize, reg: Reg) -> bool {
    use Ins::*;
    let mut seen = vec![false; func.ops.len()];
    let mut work = vec![entry];
    while let Some(pc) = work.pop() {
        if seen[pc] {
            continue;
        }
        seen[pc] = true;
        let op = &func.ops[pc];
        match op {
            Open(dst, _) if *dst == reg => continue,
            Field(dst, src, _) if *dst == reg && *src != reg => continue,
            Row(dst, cur, end) if *dst == reg && *cur != reg => {
                work.push(*end);
                continue;
            }
            _ if uses(op, reg) => return false,
            Jump(target) | Back(target) | Yield(target) => work.push(*target),
            Branch(_, yes, no) => work.extend([*yes, *no]),
            Return(_) => {}
            Row(_, _, end) => work.extend([pc + 1, *end]),
            _ => work.push(pc + 1),
        }
    }
    true
}
fn column(func: &Function, pc: usize) -> Option<Column> {
    use Ins::*;
    let [
        Open(cursor, key),
        Row(row, cur, end),
        Field(x, root, left),
        Read(lhs, read_x),
        Field(y, other, right),
        Read(rhs, read_y),
        Add(sum, a, b),
        Write(write_x, val),
        Field(again, parent, field),
        Read(update, src),
        Add(total, old, add),
        Back(target),
        ..,
    ] = &func.ops[pc..]
    else {
        return None;
    };
    if cur != cursor
        || root != row
        || other != row
        || parent != row
        || left != field
        || x != read_x
        || y != read_y
        || x != write_x
        || x != again
        || x != src
        || lhs != sum
        || lhs != a
        || rhs != b
        || val != lhs
        || update != lhs
        || old != total
        || add != lhs
        || target != &(pc + 1)
        || end != &(pc + 12)
        || x == y
        || lhs == rhs
        || lhs == total
        || rhs == total
        || ![cursor, row, x, y]
            .into_iter()
            .all(|reg| unused(func, *end, *reg))
    {
        return None;
    }
    Some(Column {
        key: key.clone(),
        left: left.clone(),
        right: right.clone(),
        lhs: *lhs,
        rhs: *rhs,
        total: *total,
        end: *end,
    })
}
fn select(func: &Function, pc: usize) -> WordOp {
    use Ins::*;
    use WordOp as W;
    match &func.ops[pc..] {
        [
            Index(dst, root, key),
            Index(tmp, parent, index),
            Read(acc, ptr),
            MulImm(product, src, mul),
            Add(sum, lhs, rhs),
            RemImm(out, rem, div),
            Write(target, value),
            ..,
        ] if root == parent
            && key == index
            && tmp == ptr
            && [product, src, sum, lhs, out, rem, value]
                .iter()
                .all(|reg| *reg == acc)
            && dst == target
            && rhs != acc
            && func.direct[pc].is_some()
            && func.direct[pc + 1].is_some() =>
        {
            W::ArrayUpdate {
                fold: match &func.ops[pc + 7..] {
                    [
                        Index(ptr, other, index),
                        Read(val, src),
                        Add(total, old, add),
                        ..,
                    ] if ptr == tmp
                        && other == root
                        && index == key
                        && src == tmp
                        && val == acc
                        && old == total
                        && add == acc
                        && key != acc
                        && total != acc
                        && func.direct[pc + 7].is_some() =>
                    {
                        Some(*total)
                    }
                    _ => None,
                },
                root: *root,
                key: *key,
                dst: *dst,
                tmp: *tmp,
                acc: *acc,
                rhs: *rhs,
                mul: *mul,
                div: *div,
            }
        }
        [
            Field(dst, root, _),
            Field(tmp, parent, _),
            Read(acc, ptr),
            Field(other, parent2, _),
            Read(rhs, ptr2),
            Add(sum, lhs, add),
            RemImm(out, rem, div),
            Write(target, value),
            ..,
        ] if root == parent
            && root == parent2
            && dst != tmp
            && tmp == ptr
            && tmp == other
            && tmp == ptr2
            && acc != rhs
            && acc == lhs
            && add == rhs
            && [sum, out, rem, value].iter().all(|reg| *reg == acc)
            && dst == target
            && func.direct[pc].is_some()
            && func.direct[pc] == func.direct[pc + 1]
            && func.direct[pc + 3].is_some() =>
        {
            W::FieldUpdate {
                root: *root,
                dst: *dst,
                tmp: *tmp,
                acc: *acc,
                rhs: *rhs,
                left: func.direct[pc].unwrap(),
                right: func.direct[pc + 3].unwrap(),
                div: *div,
            }
        }
        [
            Field(dst, root, _),
            Field(tmp, parent, _),
            Read(val, ptr),
            Add(acc, lhs, rhs),
            RemImm(out, rem, div),
            Write(target, value),
            ..,
        ] if root == parent
            && dst != tmp
            && tmp == ptr
            && lhs == val
            && acc == out
            && acc == rem
            && dst == target
            && acc == value
            && func.direct[pc].is_some()
            && func.direct[pc + 1].is_some() =>
        {
            W::FieldAdd {
                root: *root,
                dst: *dst,
                tmp: *tmp,
                val: *val,
                acc: *acc,
                rhs: *rhs,
                left: func.direct[pc].unwrap(),
                right: func.direct[pc + 1].unwrap(),
                div: *div,
            }
        }
        [Less(dst, lhs, rhs), Branch(test, yes, no), ..] if test == dst => {
            W::Less(*dst, *lhs, *rhs, *yes, *no)
        }
        [Add(dst, lhs, rhs), Back(target), ..] => W::Step(*dst, *lhs, *rhs, *target),
        [
            MulImm(dst, src, mul),
            Int(tmp, num),
            Add(out, left, right),
            RemImm(last, rem, div),
            ..,
        ] if dst == out
            && dst == left
            && tmp == right
            && dst != tmp
            && last == dst
            && rem == dst =>
        {
            W::MixConst(*dst, *src, *mul, *tmp, *num, *div)
        }
        [
            MulImm(dst, src, mul),
            Add(out, left, right),
            RemImm(last, rem, div),
            ..,
        ] if dst == out && dst == left && last == dst && rem == dst => {
            W::Mix(*dst, *src, *mul, *right, *div)
        }
        [Add(dst, lhs, rhs), RemImm(out, src, div), ..] if dst == out && src == dst => {
            W::AddRem(*dst, *lhs, *rhs, *div)
        }
        [Field(dst, root, _), Read(out, src), ..] if src == dst && func.direct[pc].is_some() => {
            W::FieldRead(*dst, *root, func.direct[pc].unwrap(), *out)
        }
        [Index(dst, root, idx), Read(out, src), ..] if src == dst && func.direct[pc].is_some() => {
            W::IndexRead(*dst, *root, *idx, *out)
        }
        [Field(dst, root, _), ..] if func.direct[pc].is_some() => {
            W::Field(*dst, *root, func.direct[pc].unwrap())
        }
        [Index(dst, root, idx), ..] if func.direct[pc].is_some() => W::Index(*dst, *root, *idx),
        [MulImm(dst, src, mul), Add(out, left, right), ..]
            if dst == out && dst == left && right != dst =>
        {
            W::MulAdd(*dst, *src, *mul, *right)
        }
        [MulImm(dst, src, mul), RemImm(out, left, div), ..] if dst == out && dst == left => {
            W::MulRem(*dst, *src, *mul, *div)
        }
        [Int(dst, num), ..] => W::Int(*dst, *num),
        [Add(dst, lhs, rhs), ..] => W::Add(*dst, *lhs, *rhs),
        [
            Fixed(crate::code::Fixed::FromInt, tmp, src, _),
            Fixed(crate::code::Fixed::Quarter, part, base, _),
            Fixed(crate::code::Fixed::Add, dst, left, right),
            ..,
        ] if tmp == part && tmp == base && dst == left && right == tmp && dst != tmp => {
            W::QuarterAdd(*dst, *tmp, *src)
        }
        [Fixed(kind, dst, lhs, rhs), ..] => W::Fixed(*kind, *dst, *lhs, *rhs),
        _ => W::Exit,
    }
}
impl Engine {
    pub(super) fn new(code: &Code) -> Self {
        let mut ops:Vec<Vec<_>>=code.funcs.iter().map(|func|{
            let direct=|reg:Reg|func.ops.iter().enumerate().any(|(pc,op)|matches!(op,Ins::Field(dst,..)|Ins::Index(dst,..) if *dst==reg && func.direct[pc].is_some()));
            (0..func.ops.len()).map(|pc|match func.ops[pc] {
                Ins::Key(ptr,root,key) if matches!(func.ops.get(pc+1),Some(Ins::Read(out,src)) if *src==ptr && matches!(&func.types[*out],Ty::Value(id) if id=="i32")) && func.ops.iter().enumerate().all(|(at,op)|at==pc||at==pc+1||!uses(op,ptr)) && !func.ops.iter().any(|op|matches!(op,Ins::Branch(_,yes,no) if *yes==pc+1||*no==pc+1)||matches!(op,Ins::Row(_,_,target)|Ins::Back(target)|Ins::Jump(target)|Ins::Yield(target) if *target==pc+1))=>{let Ins::Read(out,_)=func.ops[pc+1]else{unreachable!()};WordOp::MapGet(out,root,key)},
                Ins::Put(root,key,src) if matches!(&func.types[src],Ty::Value(id) if id=="i32")=>WordOp::MapPut(root,key,src),
                Ins::Read(dst,src) if direct(src)=>WordOp::Read(dst,src),
                Ins::Write(dst,src) if direct(dst)=>WordOp::Write(dst,src),
                _=>select(func,pc),
            }).collect()
        }).collect();
        let mut pure = vec![false; ops.len()];
        loop {
            let mut changed = false;
            for (index, func) in code.funcs.iter().enumerate() {
                if pure[index]
                    || func.params != 1
                    || !func
                        .types
                        .iter()
                        .all(|ty| matches!(ty,Ty::Value(id) if id=="i32"))
                {
                    continue;
                }
                let mut pc = 0;
                while pc < func.ops.len() {
                    pc += match (&func.ops[pc], ops[index][pc]) {
                        (Ins::Enter { args, target, .. }, _)
                            if pure[*target] && matches!(args.as_slice(), [(0, _)]) =>
                        {
                            1
                        }
                        (Ins::Return(_), _) => 1,
                        (_, WordOp::MixConst(..)) => 4,
                        (_, WordOp::Mix(..)) => 3,
                        (_, WordOp::AddRem(..)) => 2,
                        (_, WordOp::Add(..) | WordOp::Int(..)) => 1,
                        _ => break,
                    };
                }
                if pc == func.ops.len() {
                    pure[index] = true;
                    changed = true
                }
            }
            if !changed {
                break;
            }
        }
        for (index, func) in code.funcs.iter().enumerate() {
            for (pc, op) in func.ops.iter().enumerate() {
                match op {
                    Ins::Enter {
                        dst,
                        target,
                        args,
                        layer,
                    } if pure[*target] && matches!(args.as_slice(), [(0, _)]) => {
                        let callee = &code.funcs[*target];
                        ops[index][pc] = match (ops[*target][0], callee.ops.as_slice()) {
                            (
                                WordOp::MixConst(result, 0, mul, _, add, div),
                                [_, _, _, _, Ins::Return(ret)],
                            ) if !layer && result == *ret => {
                                WordOp::Leaf(*dst, args[0].1, *target, mul, add, div)
                            }
                            _ => WordOp::Enter(*dst, *target, args[0].1, *layer),
                        }
                    }
                    Ins::Return(src) if pure[index] => ops[index][pc] = WordOp::Return(*src),
                    _ => {}
                }
            }
        }
        Self {
            columns: code
                .funcs
                .iter()
                .map(|func| (0..func.ops.len()).map(|pc| column(func, pc)).collect())
                .collect(),
            ops,
            words: vec![],
            links: vec![],
            offsets: vec![],
        }
    }
    pub(super) fn active(&self, func: usize, pc: usize) -> bool {
        matches!(self.ops[func][pc], WordOp::Less(..))
            && matches!(
                self.ops[func].get(pc + 2),
                Some(
                    WordOp::ArrayUpdate { .. }
                        | WordOp::MulAdd(..)
                        | WordOp::MulRem(..)
                        | WordOp::FieldUpdate { .. }
                        | WordOp::FieldAdd { .. }
                        | WordOp::Index(..)
                        | WordOp::Field(..)
                        | WordOp::Enter(..)
                        | WordOp::Leaf(..)
                        | WordOp::Mix(..)
                )
            )
    }
    #[allow(clippy::too_many_arguments)]
    pub(super) fn run(
        &mut self,
        code: &Code,
        frame: &mut Frame,
        world: &mut World,
        budget: &mut u64,
        fuel: &mut u64,
        serial: &mut u64,
        count: &mut u64,
        copied: &mut u64,
    ) -> Result<(), (Fault, Site)> {
        let mut func = frame.func;
        let mut pc = frame.pc;
        let mut base = 0;
        let mut metered = frame.owner.is_some();
        let mut map: Option<(Reg, faux_runtime::Packed)> = None;
        self.links.clear();
        let len = frame.regs.len();
        if self.words.len() < len {
            self.words.resize(len, 0)
        }
        self.offsets.clear();
        self.offsets.resize(len, None);
        for (reg, slot) in frame.regs.iter().enumerate() {
            match slot {
                Slot::Cell(num) => {
                    self.words[reg] = *num;
                    *copied += 8
                }
                Slot::Block(block) => self.words[reg] = *block as u64,
                Slot::Offset(block, index) => {
                    self.words[reg] = *index as u64;
                    self.offsets[reg] = Some(*block)
                }
                _ => {}
            }
        }
        loop {
            macro_rules! word {
                ($reg:expr) => {
                    self.words[base + $reg]
                };
            }
            macro_rules! fail {
                ($kind:expr,$delta:expr,$phase:expr) => {{
                    let mut site = code.funcs[func].sites[pc + $delta].clone();
                    site.ordinal += $phase;
                    ($kind, site)
                }};
            }
            macro_rules! checked {
                ($expr:expr,$delta:expr) => {
                    $expr.ok_or_else(|| fail!(Fault::Overflow, $delta, 0))?
                };
            }
            macro_rules! charge {
                ($delta:expr,$phase:expr) => {{
                    *budget = budget
                        .checked_sub(1)
                        .ok_or_else(|| fail!(Fault::Abandoned, $delta, $phase))?;
                    if metered {
                        *fuel = fuel
                            .checked_sub(1)
                            .ok_or_else(|| fail!(Fault::FuelExhausted, $delta, $phase))?
                    }
                }};
            }
            use WordOp as W;
            *count += 1;
            match self.ops[func][pc] {
                W::MulAdd(dst, src, mul, rhs) => {
                    let val = checked!((word!(src) as i32).checked_mul(mul), 0);
                    word!(dst) = checked!(val.checked_add(word!(rhs) as i32), 1) as u64;
                    pc += 2
                }
                W::MulRem(dst, src, mul, div) => {
                    word!(dst) = (checked!((word!(src) as i32).checked_mul(mul), 0) % div) as u64;
                    pc += 2
                }
                W::MapGet(dst, root, key) => {
                    if map.as_ref().is_none_or(|(reg, _)| *reg != root) {
                        map = Some((
                            root,
                            world
                                .map_snapshot(frame.regs[root].place())
                                .map_err(|kind| fail!(kind, 0, 0))?,
                        ))
                    }
                    word!(dst) = map
                        .as_ref()
                        .unwrap()
                        .1
                        .map_word(word!(key) as i32)
                        .map_err(|_| fail!(Fault::InvalidLocation, 0, 0))?;
                    pc += 2
                }
                W::MapPut(root, key, src) => {
                    map = None;
                    world
                        .put_word(frame.regs[root].place(), word!(key) as i32, word!(src))
                        .map_err(|kind| fail!(kind, 0, 0))?;
                    pc += 1
                }
                W::Exit => {
                    *count -= 1;
                    break;
                }
                W::Return(_) if self.links.is_empty() => {
                    *count -= 1;
                    break;
                }
                W::Int(dst, num) => {
                    word!(dst) = num as u64;
                    pc += 1
                }
                W::Add(dst, lhs, rhs) | W::AddRem(dst, lhs, rhs, _) | W::Step(dst, lhs, rhs, _) => {
                    let val = checked!((word!(lhs) as i32).checked_add(word!(rhs) as i32), 0);
                    match self.ops[func][pc] {
                        W::AddRem(_, _, _, div) => {
                            word!(dst) = (val % div) as u64;
                            pc += 2
                        }
                        W::Step(_, _, _, target) => {
                            word!(dst) = val as u64;
                            charge!(1, 0);
                            pc = target;
                            if let W::Less(test, left, right, yes, no) = self.ops[func][pc] {
                                let taken = (word!(left) as i32) < (word!(right) as i32);
                                word!(test) = taken as u64;
                                pc = if taken { yes } else { no }
                            }
                        }
                        _ => {
                            word!(dst) = val as u64;
                            pc += 1
                        }
                    }
                }
                W::Less(dst, lhs, rhs, yes, no) => {
                    let test = (word!(lhs) as i32) < (word!(rhs) as i32);
                    word!(dst) = test as u64;
                    pc = if test { yes } else { no }
                }
                W::MixConst(dst, src, mul, tmp, num, div) => {
                    let val = checked!((word!(src) as i32).checked_mul(mul), 0);
                    word!(tmp) = num as u64;
                    word!(dst) = (checked!(val.checked_add(num), 2) % div) as u64;
                    pc += 4
                }
                W::Mix(dst, src, mul, rhs, div) => {
                    let val = checked!((word!(src) as i32).checked_mul(mul), 0);
                    let add = if rhs == dst { val } else { word!(rhs) as i32 };
                    word!(dst) = (checked!(val.checked_add(add), 1) % div) as u64;
                    pc += 3
                }
                W::Fixed(kind, dst, lhs, rhs) => {
                    let val = word!(lhs) as i64;
                    word!(dst) = match kind {
                        Fixed::FromInt => (val as i32 as i64) << 32,
                        Fixed::ToInt => val / (1i64 << 32),
                        Fixed::Quarter => val / 4,
                        Fixed::Add => checked!(val.checked_add(word!(rhs) as i64), 0),
                    } as u64;
                    pc += 1
                }
                W::QuarterAdd(dst, tmp, src) => {
                    let part = (word!(src) as i32 as i64) << 30;
                    word!(tmp) = part as u64;
                    word!(dst) = checked!((word!(dst) as i64).checked_add(part), 2) as u64;
                    pc += 3
                }
                W::ArrayUpdate {
                    fold,
                    root,
                    key,
                    dst,
                    tmp,
                    acc,
                    rhs,
                    mul,
                    div,
                } => {
                    let block = word!(root) as usize;
                    let index = word!(key) as i32 as usize;
                    let cell = frame.blocks[block]
                        .get_mut(index)
                        .ok_or_else(|| fail!(Fault::InvalidLocation, 0, 0))?;
                    let product = checked!((*cell as i32).checked_mul(mul), 3);
                    let result = (checked!(product.checked_add(word!(rhs) as i32), 4) % div) as u64;
                    *cell = result;
                    word!(acc) = result;
                    for reg in [dst, tmp] {
                        self.offsets[reg] = Some(block);
                        word!(reg) = index as u64
                    }
                    if let Some(total) = fold {
                        word!(total) =
                            checked!((word!(total) as i32).checked_add(result as i32), 9) as u64;
                        pc += 10
                    } else {
                        pc += 7
                    }
                }
                W::FieldUpdate {
                    root,
                    dst,
                    tmp,
                    acc,
                    rhs,
                    left,
                    right,
                    div,
                } => {
                    let block = word!(root) as usize;
                    let data = &mut frame.blocks[block];
                    let add = data[right];
                    let result =
                        (checked!((data[left] as i32).checked_add(add as i32), 5) % div) as u64;
                    data[left] = result;
                    word!(acc) = result;
                    word!(rhs) = add;
                    for (reg, index) in [(dst, left), (tmp, right)] {
                        self.offsets[reg] = Some(block);
                        word!(reg) = index as u64
                    }
                    pc += 8
                }
                W::FieldAdd {
                    root,
                    dst,
                    tmp,
                    val,
                    acc,
                    rhs,
                    left,
                    right,
                    div,
                } => {
                    let block = word!(root) as usize;
                    let data = &mut frame.blocks[block];
                    word!(val) = data[right];
                    let result = (checked!((word!(val) as i32).checked_add(word!(rhs) as i32), 3)
                        % div) as u64;
                    data[left] = result;
                    word!(acc) = result;
                    for (reg, index) in [(dst, left), (tmp, right)] {
                        self.offsets[reg] = Some(block);
                        word!(reg) = index as u64
                    }
                    pc += 6
                }
                W::Field(dst, root, index) | W::FieldRead(dst, root, index, _) => {
                    let block = word!(root) as usize;
                    self.offsets[dst] = Some(block);
                    word!(dst) = index as u64;
                    if let W::FieldRead(_, _, _, out) = self.ops[func][pc] {
                        word!(out) = frame.blocks[block][index];
                        pc += 1
                    }
                    pc += 1
                }
                W::Index(dst, root, key) | W::IndexRead(dst, root, key, _) => {
                    let block = word!(root) as usize;
                    let index = word!(key) as i32 as usize;
                    if index >= frame.blocks[block].len() {
                        return Err(fail!(Fault::InvalidLocation, 0, 0));
                    }
                    self.offsets[dst] = Some(block);
                    word!(dst) = index as u64;
                    if let W::IndexRead(_, _, _, out) = self.ops[func][pc] {
                        word!(out) = frame.blocks[block][index];
                        pc += 1
                    }
                    pc += 1
                }
                W::Read(dst, src) => {
                    let Some(block) = self.offsets[src] else {
                        *count -= 1;
                        break;
                    };
                    word!(dst) = frame.blocks[block][word!(src) as usize];
                    pc += 1
                }
                W::Write(dst, src) => {
                    let Some(block) = self.offsets[dst] else {
                        *count -= 1;
                        break;
                    };
                    frame.blocks[block][word!(dst) as usize] = word!(src);
                    pc += 1
                }
                W::Leaf(dst, src, target, mul, add, div) => {
                    charge!(0, 1);
                    *serial += 1;
                    let overflow =
                        |at: usize| (Fault::Overflow, code.funcs[target].sites[at].clone());
                    let product = (word!(src) as i32)
                        .checked_mul(mul)
                        .ok_or_else(|| overflow(0))?;
                    word!(dst) =
                        (product.checked_add(add).ok_or_else(|| overflow(2))? % div) as u64;
                    pc += 1
                }
                W::Enter(dst, target, src, layer) => {
                    charge!(0, 1);
                    if !layer {
                        *serial += 1
                    }
                    let arg = word!(src);
                    self.links.push(Link {
                        base,
                        func,
                        pc: pc + 1,
                        dst,
                        metered,
                    });
                    base += code.funcs[func].types.len();
                    func = target;
                    metered |= code.funcs[func].owner.is_some();
                    pc = 0;
                    let end = base + code.funcs[func].types.len();
                    if end > self.words.len() {
                        self.words.resize(end, 0)
                    }
                    word!(0) = arg;
                    *copied += 8
                }
                W::Return(src) => {
                    let value = word!(src);
                    let link = self.links.pop().unwrap();
                    base = link.base;
                    func = link.func;
                    pc = link.pc;
                    metered = link.metered;
                    word!(link.dst) = value;
                    *copied += 8
                }
            }
        }
        for (reg, slot) in frame.regs.iter_mut().enumerate() {
            if let Some(block) = self.offsets[reg] {
                *slot = Slot::Offset(block, self.words[reg] as usize)
            } else if matches!(&code.funcs[func].types[reg],Ty::Value(id) if id=="bool" || id=="i32" || id=="Q32.32")
            {
                *slot = Slot::Cell(self.words[reg]);
                *copied += 8
            }
        }
        frame.pc = pc;
        Ok(())
    }
}
