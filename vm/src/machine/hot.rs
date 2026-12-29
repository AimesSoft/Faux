use super::*;

#[derive(Clone, Copy)]
struct Divisor {
    multiplier: i64,
    shift: u32,
    divisor: i32,
}
impl Divisor {
    fn new(divisor: i32) -> Self {
        assert!(divisor > 0, "取余的立即数须为正数");
        let shift = 32 + (divisor as u32).ilog2();
        Self {
            multiplier: (1u64 << shift).div_ceil(divisor as u64) as i64,
            shift,
            divisor,
        }
    }

    #[inline(always)]
    fn remainder(self, value: i32) -> i32 {
        let signed = i64::from(value);
        let bias = ((1i64 << self.shift) - 1) & (signed >> 63);
        let quotient = ((signed * self.multiplier + bias) >> self.shift) as i32;
        value.wrapping_sub(quotient.wrapping_mul(self.divisor))
    }

    #[inline(always)]
    fn remainder_near(self, value: i32) -> i32 {
        if value >= 0 && (value as u32) < (self.divisor as u32) * 2 {
            if value >= self.divisor { value - self.divisor } else { value }
        } else {
            self.remainder(value)
        }
    }
}

#[derive(Clone, Copy)]
enum WordOp {
    Leaf(Reg, Reg, usize, i32, i32, Divisor),
    LeafPair(Reg, Reg, usize),
    LayerLeaf(Reg, Reg, usize),
    MulAdd(Reg, Reg, i32, Reg),
    MulRem(Reg, Reg, i32, Divisor),
    MapGet(Reg, Reg, Reg),
    MapFold(Reg, Reg, Reg, Reg, i32, Divisor, i32, Reg),
    MapFill(Reg, Reg, Reg, i32, Reg, Reg, Reg, usize),
    MapPut(Reg, Reg, Reg),
    Exit,
    Int(Reg, i32),
    Add(Reg, Reg, Reg),
    Less(Reg, Reg, Reg, usize, usize),
    Step(Reg, Reg, Reg, usize),
    Mix(Reg, Reg, i32, Reg, Divisor),
    MixQuarter(Reg, Reg, i32, Reg, Divisor, Reg, Option<Reg>),
    MixConst(Reg, Reg, i32, Reg, i32, Divisor),
    Field(Reg, Reg, usize),
    Index(Reg, Reg, Reg),
    Read(Reg, Reg),
    Write(Reg, Reg),
    FieldRead(Reg, Reg, usize, Reg),
    IndexRead(Reg, Reg, Reg, Reg),
    ArrayInit(Reg, Reg, Reg, Reg, Reg, Option<Reg>),
    ArrayUpdate {
        fold: Option<Reg>,
        root: Reg,
        key: Reg,
        save: [Option<Reg>; 3],
        rhs: Reg,
        mul: i32,
        div: Divisor,
    },
    FieldUpdate {
        root: Reg,
        save: [Option<Reg>; 4],
        left: usize,
        right: usize,
        div: Divisor,
    },
    FieldAdd {
        root: Reg,
        save: [Option<Reg>; 4],
        rhs: Option<Reg>,
        left: usize,
        right: usize,
        div: Divisor,
    },
    AddRem(Reg, Reg, Reg, Divisor),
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
type LoopStep = (Reg, Reg, Reg, Reg, Reg, Reg, usize);

fn leaf_loop(ops: &[WordOp], pc: usize, dst: Reg, src: Reg) -> Option<LoopStep> {
    let step @ (out, old, stride, test, index, limit, _) = loop_step(ops, pc, 1)?;
    if dst != src || out != index || old != index || [dst, test, stride, limit].contains(&index)
        || [stride, limit, test].contains(&dst) || [stride, limit].contains(&test)
    {
        return None;
    }
    Some(step)
}

fn loop_step(ops: &[WordOp], body: usize, width: usize) -> Option<LoopStep> {
    let WordOp::Step(out, left, right, target) = ops[body + width] else {
        return None;
    };
    let WordOp::Less(test, index, limit, yes, no) = ops[target] else {
        return None;
    };
    (yes == body).then_some((out, left, right, test, index, limit, no))
}

#[derive(Clone, Copy)]
struct FieldLoop {
    index: Reg,
    stride: Reg,
    limit: Reg,
    test: Reg,
    exit: usize,
    first: Divisor,
    second: Divisor,
    rhs: Option<Reg>,
    save: [Option<Reg>; 4],
}

fn field_loop(ops: &[WordOp], pc: usize) -> Option<FieldLoop> {
    let WordOp::FieldUpdate {root, left, right, div: first, save: writes} = ops[pc] else { return None };
    let Some(&WordOp::FieldAdd {root: other, left: second_left, right: second_right,
        rhs, div: second, save}) = ops.get(pc + 8) else { return None };
    if ops.get(pc + 14).is_none()
        || [writes[0], writes[1], writes[3], save[0], save[1]].into_iter().any(|reg| reg.is_some())
    { return None; }
    let (out, source, stride, test, index, limit, exit) = loop_step(ops, pc, 14)?;
    let altered = |reg| writes.into_iter().chain(save).flatten().any(|dst| dst == reg);
    if root != other || left == right || second_left != right || second_right != left
        || out != index || source != index || stride == index || limit == index
        || [root, index, stride, limit, test].into_iter().any(altered)
        || [root, index, stride, limit].contains(&test)
        || rhs.is_some_and(|reg| reg == test || altered(reg))
    { return None; }
    Some(FieldLoop { index, stride, limit, test, exit, first, second, rhs, save })
}

impl FieldLoop {
    fn run(self, mut left: i32, mut right: i32, mut index: i32, stride: i32,
        limit: i32, rhs: i32, budget: &mut u64, fuel: &mut u64, metered: bool,
    ) -> Result<(i32, i32, i32), (Fault, usize)> {
        let (mut remaining, mut balance) = (*budget, *fuel);
        let result = loop {
            let Some(sum) = left.checked_add(right) else { break Err((Fault::Overflow, 5)); };
            left = self.first.remainder_near(sum);
            let addend = match self.rhs {
                None => left,
                Some(reg) if reg == self.index => index,
                Some(_) => rhs,
            };
            let Some(sum) = left.checked_add(addend) else { break Err((Fault::Overflow, 11)); };
            right = self.second.remainder_near(sum);
            let Some(next) = index.checked_add(stride) else { break Err((Fault::Overflow, 14)); };
            index = next;
            if remaining == 0 { break Err((Fault::Abandoned, 15)); }
            remaining -= 1;
            if metered {
                if balance == 0 { break Err((Fault::FuelExhausted, 15)); }
                balance -= 1;
            }
            if index >= limit { break Ok((left, right, index)); }
        };
        (*budget, *fuel) = (remaining, balance);
        result
    }
}

#[cfg(feature = "portable")]
fn array_loop(ops: &[WordOp], pc: usize, root: Reg, key: Reg, rhs: Reg, total: Reg,
    save: [Option<Reg>; 3],
) -> Option<LoopStep> {
    let step @ (out, old, stride, test, index, limit, _) = loop_step(ops, pc, 10)?;
    let invariant = [root, rhs, stride, limit];
    if out != key || old != key || index != key || key == total || key == test || total == test
        || invariant.iter().any(|reg| [key, total, test].contains(reg))
        || save.iter().any(Option::is_some)
    { return None; }
    Some(step)
}

struct LeafPlan {
    layers: Vec<usize>,
    core: usize,
    mul: i32,
    add: i32,
    div: Divisor,
}
pub(super) struct Engine {
    pub(super) entries: Vec<Vec<Entry>>,
    pub(super) locations: Vec<Vec<Option<Rc<FieldLocation>>>>,
    pub(super) flat_leaves: Vec<Option<flat_leaf::Leaf>>,
    pub(super) leaf_words: [i64;128],
    pub(super) field_reads: Vec<Vec<Option<(Reg, Option<(u32, faux_runtime::FieldSpan)>)>>>,
    pub(super) field_stores: Vec<Vec<Option<(Reg, u32, faux_runtime::FieldSpan)>>>,
    pub(super) resource_words: Vec<Vec<Option<(faux_runtime::ResourceWordPlan, u64)>>>,
    pub(super) resource_adds: Vec<Vec<Option<ResourceAdd>>>,
    pub(super) entity_loops: Vec<Vec<Option<EntityLoop>>>,
    pub(super) memo: Vec<Option<Vec<Option<Memo>>>>,
    pub(super) probes: u64,
    pub(super) hits: u64,
    pub(super) pairs: Vec<Vec<Option<Rc<[String; 2]>>>>,
    pub(super) wide_pairs: Vec<Vec<Option<Rc<[String; 2]>>>>,
    pub(super) pair_shifts: Vec<Vec<u8>>,
    pub(super) constant_reads: Vec<Vec<Option<(Reg, Slot)>>>,
    pub(super) literal_blocks: Vec<Vec<Option<(Reg, Box<[u64]>)>>>,
    pub(super) frame_locals: Vec<Vec<bool>>,
    pub(super) numbers: Vec<Vec<Option<faux_exec::number::Number>>>,
    pub(super) symbols: Vec<Vec<u32>>,
    /// 外调参数的实例化布局。每个调用点只链接一次，出箱请求可跨会话持有。
    pub(super) external_params: Vec<Arc<[String]>>,
    /// 整条读写平铺记录的指令，`symbols` 里是它在这里的下标加一。
    pub(super) spans: Vec<crate::runtime::Span>,
    /// 优化函数的紧凑映像，第一次执行时译；里面为空表示这个函数译不了。
    pub(super) images: Vec<Option<Rc<Option<super::compact::Image>>>>,
    pub(super) queries: Vec<Vec<Option<crate::runtime::LinkedQuery>>>,
    pub(super) query_steps: Vec<Vec<Option<QueryStep>>>,
    pub(super) columns: Vec<Vec<Option<Column>>>,
    pub(super) spawns: Vec<Vec<Option<SpawnRecord>>>,
    ops: Vec<Vec<WordOp>>,
    map_plans: Vec<faux_runtime::WordMapPlan>,
    field_loops: Vec<Vec<Option<FieldLoop>>>,
    words: Vec<u64>,
    links: Vec<Link>,
    offsets: Vec<Option<usize>>,
    leaves: Vec<Option<LeafPlan>>,
}
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Entry {
    Ordinary, Spawn, Column, Words, ResourceAdd,
    #[cfg(feature = "portable")]
    Portable,
}
#[derive(Clone, Copy)]
pub(super) struct ResourceAdd {
    pub prefix: usize,
    pub loaded: Reg,
    pub result: Reg,
    pub other: Reg,
    pub save_loaded: bool,
    pub save_result: bool,
}
pub(super) struct FieldLocation {
    pub component: u32,
    pub field: u32,
    pub span: faux_runtime::FieldSpan,
    pub bound: Option<crate::runtime::BoundWordPlan>,
    pub bound_check: Option<faux_runtime::BoundFieldCheck>,
}
pub(super) struct QueryStep {
    pub pairs: bool,
    pub rows: Vec<QueryRow>,
}
pub(super) struct QueryRow {
    pub entity: Option<Reg>,
    pub bindings: Vec<QueryBinding>,
}
pub(super) enum QueryBinding {
    Required(Reg, usize),
    Optional(Reg, u32, String),
}
#[derive(Clone, Copy)]
pub(super) struct EntityLoop {
    pub writes: [Option<Reg>; 5],
    pub none: usize,
    pub some: usize,
    pub inverted: bool,
}
#[derive(Clone)]
pub(super) struct Memo {
    pub key: [u64; 4],
    pub budget: u64,
    pub value: Slot,
}
pub(super) fn memo_key(regs: &Registers, args: &[(Reg, Reg)]) -> Option<([u64; 4], usize)> {
    let mut key = [0; 4];
    let mut hash = 0u64;
    for &(arg, src) in args {
        let words = match &*regs.get(src) {
            Slot::Cell(word) | Slot::Pair(word, _) => [*word, 0],
            Slot::WidePair(words, _) => [words[0] as u64, words[1] as u64],
            _ => return None,
        };
        key[arg*2..arg*2+2].copy_from_slice(&words);
        for word in words { hash = hash.rotate_left(21) ^ word.wrapping_mul(0x9e3779b97f4a7c15); }
    }
    Some((key, ((hash ^ (hash >> 32)) >> 54) as usize))
}
pub(super) struct SpawnRecord {
    pub install: faux_runtime::InstallPlan,
    pub inputs: Vec<Reg>,
}
pub(super) struct Column {
    pub query: faux_runtime::Query,
    pub offsets: (usize, usize),
    pub lhs: Reg,
    pub rhs: Reg,
    pub total: Reg,
    pub end: usize,
    #[cfg(feature = "portable")]
    pub pages: Option<(faux_runtime::FieldSpan, faux_runtime::FieldSpan)>,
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
            Open(dst, _) | Int(dst, _) | Const(dst, _) | Resource(dst, _) if *dst == reg => continue,
            Add(dst, left, right) if *dst == reg && *left != reg && *right != reg => continue,
            Field(dst, src, _) | Case(dst, src, _) | Read(dst, src) if *dst == reg && *src != reg => continue,
            Record(dst, inputs) if *dst == reg && inputs.iter().all(|(_, src)| *src != reg) => continue,
            Index(dst, src, key) if *dst == reg && *src != reg && *key != reg => continue,
            Row(dst, cur, end) if *dst == reg && *cur != reg => {
                work.push(*end);
                continue;
            }
            _ if uses(op, reg) => return false,
            Jump(target) | Back(target) | Yield(target) => work.push(*target),
            Branch(_, yes, no) => work.extend([*yes, *no]),
            Return(_) | Todo => {}
            Row(_, _, end)
            | ProbePlace(_, _, _, end)
            | EntityComponent(_, _, _, _, Some(end))
            | AdvanceQuery(_, _, end)
            | AdvanceFrozen(_, _, end)
            | AdvanceInput(_, _, end)
            | AdvanceArray(_, _, end) => work.extend([pc + 1, *end]),
            _ => work.push(pc + 1),
        }
    }
    true
}
fn spawn_record(code: &Code, world: &World, func: &Function, pc: usize) -> Option<SpawnRecord> {
    let [Ins::Record(dst, fields), Ins::Spawn(key, source), _, ..] = &func.ops[pc..] else {
        return None;
    };
    if dst != source
        || func.ops.iter().any(|op| op.branches_to(pc + 1))
        || !fields.iter().all(|(_, reg)| matches!(&func.types[*reg], Ty::Value(ty)
            if matches!(ty.as_str(), "i32" | "bool")
                && matches!(code.cfg.layouts[ty], Layout::I32 | Layout::Bool)))
        || !unused(func, pc + 2, *dst)
    {
        return None;
    }
    let install = world.link_install(world.component_id(key))?;
    let mut inputs = fields.iter().map(|(key, reg)| {
        Some((install.field_offset(&[world.field_id(key)]).ok()?, *reg))
    }).collect::<Option<Vec<_>>>()?;
    inputs.sort_unstable_by_key(|&(offset, _)| offset);
    if !inputs.iter().map(|&(offset, _)| offset).eq(0..install.width()) { return None; }
    Some(SpawnRecord { install, inputs: inputs.into_iter().map(|(_, reg)| reg).collect() })
}
fn column(func: &Function, pc: usize, world: &World, portable: bool) -> Option<Column> {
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
    let (component, left, right) = (world.component_id(key), world.field_id(left), world.field_id(right));
    let offsets = world.link_pair(component, left, right)?;
    #[cfg(not(feature = "portable"))]
    let _ = portable;
    Some(Column {
        query: faux_runtime::Query { required: vec![component], ..Default::default() },
        offsets,
        lhs: *lhs,
        rhs: *rhs,
        total: *total,
        end: *end,
        #[cfg(feature = "portable")]
        pages: if portable {
            world.link_field_span(component, left).zip(world.link_field_span(component, right))
        } else { None },
    })
}
fn select(func: &Function, pc: usize) -> WordOp {
    use Ins::*;
    use WordOp as W;
    let live = |exit, reg| (!unused(func, exit, reg)).then_some(reg);
    match &func.ops[pc..] {
        [
            Index(place, root, key),
            Add(value, left, right),
            Write(dst, src),
            ..,
        ] if place == dst
            && value == src
            && func.direct[pc].is_some()
            && value != key
            && (left == key || right == key) =>
        {
            W::ArrayInit(*root, *key, *value, *left, *right, live(pc + 3, *place))
        }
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
            && ![dst, tmp].contains(&root)
            && tmp == ptr
            && [product, src, sum, lhs, out, rem, value]
                .iter()
                .all(|reg| *reg == acc)
            && dst == target
            && rhs != acc
            && func.direct[pc].is_some()
            && func.direct[pc + 1].is_some() =>
        {
            let fold = match &func.ops[pc + 7..] {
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
            };
            let exit = pc + if fold.is_some() { 10 } else { 7 };
            W::ArrayUpdate {
                fold,
                root: *root,
                key: *key,
                save: [*dst, *tmp, *acc].map(|reg| live(exit, reg)),
                rhs: *rhs,
                mul: *mul,
                div: Divisor::new(*div),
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
                save: [*dst, *tmp, *acc, *rhs].map(|reg| live(pc + 8, reg)),
                left: func.direct[pc].unwrap(),
                right: func.direct[pc + 3].unwrap(),
                div: Divisor::new(*div),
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
                save: [*dst, *tmp, *val, *acc].map(|reg| live(pc + 6, reg)),
                rhs: (*rhs != *val).then_some(*rhs),
                left: func.direct[pc].unwrap(),
                right: func.direct[pc + 1].unwrap(),
                div: Divisor::new(*div),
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
            W::MixConst(*dst, *src, *mul, *tmp, *num, Divisor::new(*div))
        }
        [
            MulImm(dst, src, mul),
            Add(out, left, right),
            RemImm(last, rem, div),
            Fixed(crate::code::Fixed::FromInt, tmp, converted, _),
            Fixed(crate::code::Fixed::Quarter, portion, base, _),
            Fixed(crate::code::Fixed::Add, sum, old, delta),
            ..,
        ] if dst == out
            && dst == left
            && last == dst
            && rem == dst
            && converted == dst
            && tmp == portion
            && tmp == base
            && tmp == delta
            && old == sum
            && tmp != sum =>
        {
            if tmp == dst || sum == dst {
                return W::Mix(*dst, *src, *mul, *right, Divisor::new(*div));
            }
            W::MixQuarter(
                *dst,
                *src,
                *mul,
                *right,
                Divisor::new(*div),
                *sum,
                live(pc + 6, *tmp),
            )
        }
        [
            MulImm(dst, src, mul),
            Add(out, left, right),
            RemImm(last, rem, div),
            ..,
        ] if dst == out && dst == left && last == dst && rem == dst => {
            W::Mix(*dst, *src, *mul, *right, Divisor::new(*div))
        }
        [Add(dst, lhs, rhs), RemImm(out, src, div), ..] if dst == out && src == dst => {
            W::AddRem(*dst, *lhs, *rhs, Divisor::new(*div))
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
            W::MulRem(*dst, *src, *mul, Divisor::new(*div))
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
fn resource_word(func: &crate::code::Function, mut place: Reg, world: &World)
    -> Option<(faux_runtime::ResourceWordPlan, u64)>
{
    let mut fields = Vec::new();
    for _ in &func.types {
        if place < func.params { return None; }
        let mut origin = None;
        for op in func.ops.iter().filter(|op| uses(op, place)) {
            match op {
                Ins::Resource(dst, _) | Ins::Field(dst, _, _) if *dst == place => {
                    if origin.replace(op).is_some() { return None; }
                }
                Ins::Field(_, src, _) | Ins::Read(_, src) if *src == place => (),
                Ins::Write(dst, _) if *dst == place => (),
                _ => return None,
            }
        }
        match origin? {
            Ins::Resource(_, name) => {
                fields.reverse();
                return world.native_read().link_resource_word(world.resource_id(name), &fields)
                    .ok().map(|plan| (plan, fields.len() as u64));
            }
            Ins::Field(_, parent, field) => {
                fields.push(world.field_id(field));
                place = *parent;
            }
            _ => unreachable!(),
        }
    }
    None
}

impl Engine {
    pub(super) fn new(code: &Code, world: &mut World) -> Self {
        #[cfg(feature = "portable")]
        let portable = code.portable_enabled;
        #[cfg(not(feature = "portable"))]
        let portable = false;
        let mut mutable = std::collections::BTreeSet::new();
        // 原生函数的操作不在字节码中，不能据此把共享资源当成常量。
        if code.funcs.iter().any(|f| f.ops.is_empty()) {
            mutable.extend(code.cfg.resources.keys());
        }
        for func in &code.funcs {
            for (pc, op) in func.ops.iter().enumerate() {
                if let Ins::Resource(place, key) = op
                    && !(matches!(func.ops.get(pc + 1), Some(Ins::Read(_, src)) if src == place)
                        && !func.ops.iter().any(|op| op.branches_to(pc + 1))
                        && unused(func, pc + 2, *place))
                {
                    mutable.insert(key);
                }
            }
        }
        let constant_reads = code.funcs.iter().map(|func| func.ops.iter().enumerate().map(|(pc, op)| {
            let Ins::Resource(_, key) = op else { return None };
            if mutable.contains(key) { return None; }
            let Ins::Read(dst, _) = func.ops[pc + 1] else { unreachable!() };
            let value = &code.cfg.resources[key].1;
            let slot = match &func.types[dst] {
                Ty::Value(id) if matches!(code.cfg.layouts.get(id), Some(Layout::Sum(arms)) if arms.get("some").is_some_and(|ty| matches!(code.cfg.layouts[ty],Layout::Entity))) && value.get("none").and_then(Value::as_object).is_some_and(|unit| unit.is_empty()) => Slot::MaybeEntity(None),
                _ => Slot::data(value.clone(), &func.types[dst]),
            };
            Some((dst, slot))
        }).collect()).collect();
        let mut ops:Vec<Vec<_>>=code.funcs.iter().map(|func|{
            let int=|reg:Reg|matches!(&func.types[reg],Ty::Value(id) if id=="i32");
            let direct=|reg:Reg|func.ops.iter().enumerate().any(|(pc,op)|matches!(op,Ins::Field(dst,..)|Ins::Index(dst,..) if *dst==reg && func.direct[pc].is_some()));
            (0..func.ops.len()).map(|pc|match func.ops[pc] {
                Ins::Key(ptr,root,key) if int(key) && matches!(func.ops.get(pc+1),Some(Ins::Read(out,src)) if *src==ptr && int(*out)) && func.ops.iter().enumerate().all(|(at,op)|at==pc||at==pc+1||!uses(op,ptr)) && !func.ops.iter().any(|op|op.branches_to(pc+1))=>{let Ins::Read(out,_)=func.ops[pc+1]else{unreachable!()};WordOp::MapGet(out,root,key)},
                Ins::Put(root,key,src) if int(key) && int(src)=>WordOp::MapPut(root,key,src),
                Ins::Read(dst,src) if direct(src)=>WordOp::Read(dst,src),
                Ins::Write(dst,src) if direct(dst)=>WordOp::Write(dst,src),
                _=>select(func,pc),
            }).collect()
        }).collect();
        let mut map_plans = Vec::new();
        for (func, selected) in code.funcs.iter().zip(&mut ops) {
            for pc in 0..selected.len().saturating_sub(4) {
                let [WordOp::MulAdd(key, source, scale, shift), _, WordOp::Add(value, start, offset), WordOp::MapPut(root, lookup, item), WordOp::Step(..), ..] = selected[pc..] else { continue };
                let Some((out, left, stride, test, index, limit, _)) = loop_step(selected, pc, 4) else { continue };
                let written = [key, value, index, test];
                if source == index && offset == index && out == index && left == index
                    && lookup == key && item == value && index != key && index != value && key != value
                    && [start, shift, stride, limit].iter().all(|reg| !written.contains(reg))
                    && !(pc + 1..=pc + 5).any(|target| func.ops.iter().any(|op| op.branches_to(target)))
                {
                    let Ty::Inout(layout) = &func.types[root] else { continue };
                    if root < func.params || func.ops.iter().filter(|op| matches!(op, Ins::Local(dst, _) if *dst == root)).count() != 1
                        || func.ops.iter().any(|op| uses(op, root) && !matches!(op,
                            Ins::Local(dst, src) if *dst == root && *src != root)
                            && !matches!(op, Ins::Put(base, _, _) | Ins::Key(_, base, _) if *base == root))
                    { continue; }
                    let kind = faux_runtime::Kind::Local(world.id(layout));
                    let Ok(plan) = world.native_read().link_word_map(kind, &[]) else { continue };
                    selected[pc] = WordOp::MapFill(key, value, index, scale, shift, start, root, map_plans.len());
                    map_plans.push(plan);
                }
            }
            for pc in 0..selected.len().saturating_sub(7) {
                let [WordOp::MulRem(temp, src, mult, div), _, WordOp::MulAdd(key, from, scale, shift), _, WordOp::MapGet(value, root, lookup), _, WordOp::Add(total, sum, item), WordOp::Step(..), ..] = selected[pc..] else { continue };
                let Some((out, left, right, test, index, limit, _)) = loop_step(selected, pc, 7) else { continue };
                if [from, key, value, lookup, item].into_iter().all(|reg| reg == temp)
                    && out == index && left == index && src == index && sum == total
                    && index != total
                    && [index, total, test, shift, right, limit].iter().all(|&reg| reg != temp)
                    && [shift, right, limit].iter().all(|reg| ![index, total, test].contains(reg))
                    && !(pc + 1..=pc + 8).any(|target| func.ops.iter().any(|op| op.branches_to(target)))
                {
                    selected[pc] = WordOp::MapFold(temp, index, root, total, mult, div, scale, shift);
                }
            }
        }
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
        let leaves: Vec<_> = (0..ops.len())
            .map(|entry| {
                let mut core = entry;
                let mut layers = Vec::new();
                while pure[core] {
                    let func = &code.funcs[core];
                    match func.ops.as_slice() {
                        [
                            Ins::Enter {
                                dst: 0,
                                target,
                                args,
                                layer: true,
                            },
                            Ins::Return(0),
                        ] if func.types.len() == 1 && args.as_slice() == [(0, 0)] => {
                            layers.push(core);
                            core = *target;
                        }
                        [_, _, _, _, Ins::Return(ret)] => {
                            if let WordOp::MixConst(result, 0, mul, _, add, div) = ops[core][0]
                                && result == *ret
                            {
                                return Some(LeafPlan {
                                    layers,
                                    core,
                                    mul,
                                    add,
                                    div,
                                });
                            }
                            break;
                        }
                        _ => break,
                    }
                }
                None
            })
            .collect();
        let pairs: Vec<_> = code
            .funcs
            .iter()
            .map(|func| match func.ops.as_slice() {
                [
                    Ins::Enter {
                        dst: 0,
                        target: left,
                        args: first,
                        layer: false,
                    },
                    Ins::Enter {
                        dst: 0,
                        target: right,
                        args: second,
                        layer: false,
                    },
                    Ins::Return(0),
                ] if func.types.len() == 1
                    && func.params == 1
                    && left == right
                    && first.as_slice() == [(0, 0)]
                    && second.as_slice() == [(0, 0)]
                    && leaves[*left]
                        .as_ref()
                        .is_some_and(|plan| plan.layers.is_empty()) =>
                {
                    Some(*left)
                }
                _ => None,
            })
            .collect();
        for (index, func) in code.funcs.iter().enumerate() {
            for (pc, op) in func.ops.iter().enumerate() {
                match op {
                    Ins::Enter {
                        dst,
                        target,
                        args,
                        layer,
                    } if pure[*target] && matches!(args.as_slice(), [(0, _)]) => {
                        ops[index][pc] = match (&leaves[*target], layer) {
                            (None, false) if pairs[*target].is_some() => {
                                WordOp::LeafPair(*dst, args[0].1, *target)
                            }
                            (Some(plan), false) if plan.layers.is_empty() => WordOp::Leaf(
                                *dst, args[0].1, plan.core, plan.mul, plan.add, plan.div,
                            ),
                            (Some(_), false) => WordOp::LayerLeaf(*dst, args[0].1, *target),
                            _ => WordOp::Enter(*dst, *target, args[0].1, *layer),
                        };
                    }
                    Ins::Return(src) if pure[index] => ops[index][pc] = WordOp::Return(*src),
                    _ => {}
                }
            }
        }
        let mut spans = vec![];
        let mut external_params = vec![];
        let mut engine = Self {
            map_plans,
            entries: vec![],
            locations: code.funcs.iter().map(|func| func.ops.iter().enumerate().map(|(pc, op)| {
                let Ins::Field(dst, parent, name) = op else { return None };
                let (Ty::Inout(layout) | Ty::ReadOnly(layout)) = &func.types[*parent] else { return None };
                let (key, _) = code.cfg.components.iter().find(|(_, ty)| *ty == layout)?;
                let component = world.component_id(key);
                let field = world.field_id(name);
                let bound = world.link_bound_word(component, &[field]);
                let scalar_consumer = match func.ops.get(pc + 1) {
                    Some(Ins::Read(value, place) | Ins::Write(place, value)) if place == dst =>
                        matches!(func.registers.entries[*value], crate::code::Register::Word(..)),
                    _ => false,
                };
                let bound_check = if bound.is_some() && scalar_consumer && dst != parent && *dst >= func.params
                    && func.ops.iter().enumerate().all(|(other_pc, other)| {
                        !other.branches_to(pc + 1) && (other_pc == pc || other_pc == pc + 1 || !uses(other, *dst))
                    }) {
                    world.link_bound_field_check(component, field)
                } else { None };
                Some(Rc::new(FieldLocation { component, field, span: world.link_field_span(component, field)?, bound, bound_check }))
            }).collect()).collect(),
            field_reads: vec![],
            field_stores: vec![],
            resource_words: code.funcs.iter().map(|func| func.ops.iter().map(|op| {
                let (place, value) = match op {
                    Ins::Write(place, value) | Ins::Read(value, place) => (*place, *value),
                    _ => return None,
                };
                if !matches!(func.registers.entries[value], Register::Word(..)) { return None; }
                resource_word(func, place, world)
            }).collect()).collect(),
            resource_adds: vec![],
            flat_leaves:vec![],
            leaf_words:[0;128],
            entity_loops: vec![],
            memo: vec![],
            probes: 0,
            hits: 0,
            constant_reads,
            literal_blocks: code.funcs.iter().map(|func| func.ops.iter().enumerate().map(|(pc, op)| {
                let Ins::Literal(src, Value::Array(items)) = op else { return None };
                let Some(Ins::Local(dst, input)) = func.ops.get(pc + 1) else { return None };
                if src != input || func.direct[pc + 1].is_none() || !unused(func, pc + 2, *src)
                    || func.ops.iter().any(|op| op.branches_to(pc + 1)) { return None; }
                let words = items.iter().map(|item| item.as_i64().map(|value| value as u64))
                    .collect::<Option<Box<[_]>>>()?;
                Some((*dst, words))
            }).collect()).collect(),
            wide_pairs: code.funcs.iter().map(|func| func.types.iter().map(|ty| {
                use faux_exec::number::Number;
                let Ty::Value(id) = ty else { return None };
                let Some(Layout::Record(fields)) = code.cfg.layouts.get(id) else { return None };
                if fields.len() != 2 || !fields.values().all(|id| matches!(code.cfg.layouts[id], Layout::I64 | Layout::Number(Number::Fix | Number::Integer { signed: true, bits: 64, .. }))) { return None; }
                let mut keys = fields.keys();
                Some(Rc::new([keys.next().unwrap().clone(), keys.next().unwrap().clone()]))
            }).collect()).collect(),
            pairs: code.funcs.iter().map(|func| func.types.iter().map(|ty| {
                let Ty::Value(id) = ty else { return None };
                let Some(Layout::Record(fields)) = code.cfg.layouts.get(id) else { return None };
                if fields.len() != 2 || !fields.values().all(|ty| matches!(code.cfg.layouts[ty], Layout::I32 | Layout::Number(faux_exec::number::Number::Integer { signed: true, bits: 8 | 16 | 32, .. }))) { return None; }
                let mut keys = fields.keys();
                Some(Rc::new([keys.next().unwrap().clone(), keys.next().unwrap().clone()]))
            }).collect()).collect(),
            pair_shifts: code.funcs.iter().map(|func| func.ops.iter().map(|op| {
                // 成对值按布局的成员顺序放：低半字是第一个成员。构造的实参按字段名排，
                // 名字序与成员顺序相反时要对调。
                if let Ins::Record(dst, fields) = op && fields.len() == 2 {
                    let first = match &func.types[*dst] {
                        Ty::Value(id) => match code.cfg.layouts.get(id) {
                            Some(Layout::Record(layout)) => layout.keys().next(),
                            _ => None,
                        },
                        _ => None,
                    };
                    return if first == Some(&fields[0].0) { 0 } else { 32 };
                }
                // 按位置读写整对时运行时按字段编号排，编号序与成员顺序相反时也要对调。
                if let Ins::Read(value, _) | Ins::Write(_, value) = op
                    && let Ty::Value(id) = &func.types[*value]
                    && let Some(Layout::Record(fields)) = code.cfg.layouts.get(id)
                    && fields.len() == 2 {
                    let mut ids = fields.keys().map(|key| world.field_id(key));
                    return if ids.next() > ids.next() { 32 } else { 0 };
                }
                if let Ins::Field(_, parent, key) = op
                    && let Ty::Inout(id) | Ty::ReadOnly(id) = &func.types[*parent]
                    && let Some(Layout::Record(fields)) = code.cfg.layouts.get(id)
                    && fields.keys().nth(1) == Some(key) { 32 } else { 0 }
            }).collect()).collect(),
            frame_locals: code.funcs.iter().map(|func| {
                (0..func.types.len()).map(|reg| {
                    !func.suspendable && reg >= func.params && func.ops.iter().any(|op| matches!(op, Ins::Local(dst, _) | Ins::ReadOnlyLocal(dst, _) if *dst == reg))
                        && func.ops.iter().enumerate().all(|(pc, op)| !uses(op, reg) || match op {
                            Ins::Local(dst, _) | Ins::ReadOnlyLocal(dst, _) => *dst == reg && func.direct[pc].is_none(),
                            Ins::Field(dst, parent, _) | Ins::Case(dst, parent, _) if *parent == reg && *dst != reg =>
                                matches!(func.ops.get(pc + 1), Some(Ins::Read(_, src)) if src == dst)
                                && !func.ops.iter().any(|op| op.branches_to(pc + 1))
                                && unused(func, pc + 2, *dst),
                            Ins::Read(_, src) | Ins::TakeLocal(_, src) => *src == reg,
                            Ins::Builtin(_, builtin, args, _) if args.first() == Some(&reg) => {
                                use faux_exec::ir::Builtin::*;
                                matches!(builtin, ArrayLength | ArrayFirst | ArrayContains | ArrayPush | ArrayPop | ArrayClear)
                            }
                            Ins::Write(dst, _) => *dst == reg,
                            _ => false,
                        })
                }).collect()
            }).collect(),
            numbers: code.funcs.iter().map(|func| func.types.iter().map(|ty| match ty {
                Ty::Value(id) => code.cfg.layouts.get(id).and_then(faux_exec::number::Number::of),
                _ => None,
            }).collect()).collect(),
            images: code.funcs.iter().map(|_| None).collect(),
            symbols: code.funcs.iter().map(|func| func.ops.iter().map(|op| match op {
                Ins::Opt(op) => {
                    use crate::opt::{OptOp, Step};
                    match op {
                        OptOp::Project(_, _, Step::Field(key)) | OptOp::LoadField(_, _, key) => world.field_id(key),
                        OptOp::Project(_, _, Step::Case(key)) => world.variant_id(key),
                        OptOp::Entry(_, key) => world.runtime_ids().entries.resolve(key).expect("条目不属于本会话"),
                        OptOp::Installed(_, _, key) | OptOp::Component(_, _, key) => world.component_id(key),
                        // 两个字段的编号序与名字序相反时记 1，读写时交换。
                        OptOp::LoadPair(_, _, _, [first, second]) => u32::from(world.field_id(first) > world.field_id(second)),
                        OptOp::StorePair(_, _, _, crate::opt::Shape::Record(fields), _) => {
                            u32::from(world.field_id(&fields[0].0) > world.field_id(&fields[1].0))
                        }
                        OptOp::Load(_, shape, layout, _) | OptOp::Store(_, shape, layout, _) => {
                            world.link_span(shape, layout, &code.cfg).map_or(0, |span| {
                                spans.push(span);
                                spans.len() as u32
                            })
                        }
                        _ => 0,
                    }
                }
                Ins::Field(_, _, key) | Ins::ProbePlace(_, _, Project::Field(key), _) => world.field_id(key),
                Ins::Case(_, _, key) | Ins::ProbePlace(_, _, Project::Case(key), _) => world.variant_id(key),
                Ins::Resource(_, key) => world.resource_id(key),
                Ins::EntityComponent(_, _, key, _, _) | Ins::ProbeComponent(_, _, key) => world.component_id(key),
                Ins::Read(dst, _) => match &func.types[*dst] { Ty::Value(key) => world.id(key), _ => unreachable!() },
                Ins::ExternCall(_, _, args, _) => {
                    let index = external_params.len() as u32;
                    external_params.push(args.iter().map(|&reg| {
                        let Ty::Value(ty) = &func.types[reg] else { unreachable!() };
                        ty.clone()
                    }).collect());
                    index
                }
                _ => 0,
            }).collect()).collect(),
            external_params,
            spans,
            queries: code.funcs.iter().map(|func| func.ops.iter().map(|op| {
                let mut query = faux_runtime::Query::default();
                match op {
                    Ins::Open(_, key) => query.required.push(world.component_id(key)),
                    Ins::OpenEntities(_, keys) => {
                        query.required.extend(keys.iter().map(|key| world.component_id(key)));
                    }
                    Ins::OpenQuery(_, terms, _) => {
                        for (key, access) in terms {
                            match access {
                                QueryAccess::Read | QueryAccess::Write => query.required.push(world.component_id(key)),
                                QueryAccess::Without => query.without.push(world.component_id(key)),
                                QueryAccess::Optional => (),
                            }
                        }
                    }
                    _ => return None,
                }
                Some(world.link_query(query))
            }).collect()).collect(),
            query_steps: code.funcs.iter().map(|func| func.ops.iter().map(|op| {
                let Ins::AdvanceQuery(cursor, bindings, _) = op else { return None };
                let Ty::QueryCursor(terms, pairs) = &func.types[*cursor] else { unreachable!() };
                let mut bindings = bindings.iter().copied();
                let rows = (0..1 + usize::from(*pairs)).map(|_| {
                    let entity = bindings.next().unwrap();
                    let mut required = 0;
                    let bindings = terms.iter().filter_map(|(key, access)| match access {
                        QueryAccess::Without => None,
                        QueryAccess::Optional => bindings.next().unwrap().map(|dst|
                            QueryBinding::Optional(dst, world.component_id(key), code.cfg.components[key].clone())),
                        QueryAccess::Read | QueryAccess::Write => {
                            let index = required;
                            required += 1;
                            bindings.next().unwrap().map(|dst| QueryBinding::Required(dst, index))
                        }
                    }).collect();
                    QueryRow { entity, bindings }
                }).collect();
                Some(QueryStep { pairs: *pairs, rows })
            }).collect()).collect(),
            spawns: code.funcs.iter().map(|func| {
                (0..func.ops.len()).map(|pc| spawn_record(code, world, func, pc)).collect()
            }).collect(),
            columns: code
                .funcs
                .iter()
                .map(|func| (0..func.ops.len()).map(|pc| column(func, pc, world, portable)).collect())
                .collect(),
            field_loops: ops.iter().map(|ops| (0..ops.len()).map(|pc| field_loop(ops, pc)).collect()).collect(),
            ops,
            words: vec![],
            links: vec![],
            offsets: vec![],
            leaves,
        };
        engine.field_reads = code.funcs.iter().enumerate().map(|(index,func)| (0..func.ops.len()).map(|pc| {
            let [Ins::Field(place,parent,_),Ins::Read(dst,src),..] = &func.ops[pc..] else {return None};
            if src != place || engine.frame_locals[index][*parent] || func.direct[pc].is_some() || !unused(func,pc+2,*place) {return None;}
            let Register::Word(..) = func.registers.entries[*dst] else { return None };
            let field = engine.symbols[index][pc];
            let span = if let Ty::Inout(layout) | Ty::ReadOnly(layout) = &func.types[*parent] {
                code.cfg.components.iter().find(|(_, ty)| *ty == layout).and_then(|(key, _)| {
                    let component = world.component_id(key);
                    world.link_field_span(component, field).map(|span| (component, span))
                })
            } else { None };
            Some((*dst,span))
        }).collect()).collect();
        engine.field_stores = code.funcs.iter().enumerate().map(|(index, func)| (0..func.ops.len()).map(|pc| {
            let [Ins::Field(place,parent,_),Ins::Write(target,value),..] = &func.ops[pc..] else {return None};
            if place != target || place == parent || func.direct[pc].is_some() || engine.frame_locals[index][*parent] || !unused(func,pc+2,*place) {return None}
            let (Ty::Inout(layout)|Ty::ReadOnly(layout)) = &func.types[*parent] else {return None};
            let Register::Word(..) = func.registers.entries[*value] else { return None };
            let (key,_)=code.cfg.components.iter().find(|(_,ty)|*ty==layout)?;
            let component=world.component_id(key);
            Some((*value,component,world.link_field_span(component,engine.symbols[index][pc])?))
        }).collect()).collect();
        engine.entity_loops = code.funcs.iter().enumerate().map(|(index, func)| (0..func.ops.len()).map(|pc| {
            use Ins::*;
            let [AdvanceEntity(value,_), Local(local,initial), Read(actual,place), Resource(..), Read(none,_), Equal(test,left,right,inverted), Branch(condition,yes,no), ..] = &func.ops[pc..] else { return None };
            if value != initial || local != place || left != actual || right != none || condition != test || actual == none
                || !engine.frame_locals[index][*local] || !matches!(&engine.constant_reads[index][pc+3],Some((_,Slot::MaybeEntity(None)))) {return None;}
            let writes = [*value,*local,*actual,*none,*test].map(|reg| (!unused(func,*yes,reg) || !unused(func,*no,reg)).then_some(reg));
            Some(EntityLoop {writes, none: if *inverted {*no} else {*yes}, some: if *inverted {*yes} else {*no}, inverted:*inverted})
        }).collect()).collect();
        engine.flat_leaves = code.funcs.iter().enumerate().map(|(index, func)|flat_leaf::Leaf::select(func, &engine, index)).collect();
        if code.leaf_cache { engine.memo = code.funcs.iter().enumerate().map(|(index, func)| {
            use Ins::*;
            use faux_exec::ir::Builtin::{Abs, Floor};
            let pure = (1..=2).contains(&func.params) && func.lower.is_none() && func.ops.len() >= 6
                && func.types[..func.params].iter().all(|ty| matches!(ty, Ty::Value(_)))
                && func.ops.iter().enumerate().all(|(pc, op)| match op {
                    Local(dst, _) | ReadOnlyLocal(dst, _) => engine.frame_locals[index][*dst],
                    Resource(..) => engine.constant_reads[index][pc].is_some(),
                    Return(src) => matches!(&func.types[*src],Ty::Value(id) if id=="i32" || id=="bool") || engine.pairs[index][*src].is_some(),
                    Mark | Read(..) | Field(..) | Int(..) | Copy(..) | Numeric(..) | Arithmetic32(..) | Add(..) | Convert(..) | Builtin(_, Abs | Floor, _, _) | Record(..) | Branch(..) | Jump(..) => true,
                    _ => false,
                });
            pure.then(|| vec![None;1024])
        }).collect(); }
        engine.resource_adds = code.funcs.iter().enumerate().map(|(index, func)| {
            (0..func.ops.len()).map(|pc| {
                let [Ins::Read(loaded, place), Ins::Add(result, left, right), Ins::Write(target, value), ..] = &func.ops[pc..] else { return None };
                if place != target || result != value
                    || engine.resource_words[index][pc].is_none()
                    || engine.resource_words[index][pc + 2].is_none()
                    || func.ops.iter().any(|op| op.branches_to(pc + 1) || op.branches_to(pc + 2))
                { return None }
                let other = if left == loaded { *right } else if right == loaded { *left } else { return None };
                if ![loaded, result, &other].into_iter().all(|reg| matches!(func.registers.entries[*reg], Register::Word(..))) {
                    return None
                }
                Some(ResourceAdd { prefix: 0, loaded: *loaded, result: *result, other,
                    save_loaded: loaded != result && !unused(func, pc + 3, *loaded),
                    save_result: !unused(func, pc + 3, *result),
                })
            }).collect()
        }).collect();
        for (index, func) in code.funcs.iter().enumerate() {
            for (pc, op) in func.ops.iter().enumerate() {
                let Ins::Resource(place, _) = op else { continue };
                let Some(Some(add)) = engine.resource_adds[index].get(pc + 1) else { continue };
                let Ins::Read(_, source) = func.ops[pc + 1] else { unreachable!() };
                if source != *place || func.ops.iter().enumerate().any(|(at, op)| {
                    at != pc && uses(op, *place) && !(engine.resource_words[index][at].is_some()
                        && matches!(op, Ins::Read(_, source) | Ins::Write(source, _) if source == place))
                }) { continue }
                engine.resource_adds[index][pc] = Some(ResourceAdd { prefix: 1, ..*add });
            }
        }
        // 优化后的函数不套用按执行形样式识别的快路径；只保留符号、查询这些与样式无关的表。
        for (index, func) in code.funcs.iter().enumerate() {
            if !func.optimized {
                continue;
            }
            let ops = func.ops.len();
            let regs = func.types.len();
            engine.locations[index] = vec![None; ops];
            engine.field_reads[index] = vec![None; ops];
            engine.field_stores[index] = vec![None; ops];
            engine.resource_words[index] = (0..ops).map(|_| None).collect();
            engine.resource_adds[index] = vec![None; ops];
            engine.entity_loops[index] = (0..ops).map(|_| None).collect();
            engine.constant_reads[index] = (0..ops).map(|_| None).collect();
            engine.literal_blocks[index] = vec![None; ops];
            engine.frame_locals[index] = vec![false; regs];
            engine.pairs[index] = vec![None; regs];
            engine.wide_pairs[index] = vec![None; regs];
            engine.pair_shifts[index] = vec![0; ops];
            engine.columns[index] = (0..ops).map(|_| None).collect();
            engine.spawns[index] = (0..ops).map(|_| None).collect();
            engine.field_loops[index] = vec![None; ops];
            engine.flat_leaves[index] = None;
            if let Some(memo) = engine.memo.get_mut(index) {
                *memo = None;
            }
        }
        engine.entries = code.funcs.iter().enumerate().map(|(index, func)| {
            (0..func.ops.len()).map(|pc| {
                if func.optimized { Entry::Ordinary }
                else if engine.spawns[index][pc].is_some() { Entry::Spawn }
                else if world.column_order() && engine.columns[index][pc].is_some() { Entry::Column }
                else if engine.resource_adds[index][pc].is_some() { Entry::ResourceAdd }
                else if engine.active(index, pc) { Entry::Words }
                else { Entry::Ordinary }
            }).collect()
        }).collect();
        engine
    }
    pub(super) fn refresh_after_restore(&mut self, code: &Code, world: &World) {
        for (func, reads) in code.funcs.iter().zip(&mut self.constant_reads) {
            for (pc, entry) in reads.iter_mut().enumerate() {
                if let Some((dst, slot)) = entry
                    && let Ins::Resource(_, key) = &func.ops[pc]
                    && !key.starts_with("$literal:")
                {
                    let ty = &code.cfg.resources[key].0;
                    let res_id = world.resource_id(key);
                    if let Ok(raw) = world.native_read().read_resource(res_id) {
                        let value = world.unpack_value(&raw, &code.cfg, ty);
                        *slot = match &func.types[*dst] {
                            Ty::Value(id)
                                if matches!(code.cfg.layouts.get(id), Some(Layout::Sum(arms)) if arms.get("some").is_some_and(|ty| matches!(code.cfg.layouts[ty], Layout::Entity)))
                                    && value
                                        .get("none")
                                        .and_then(Value::as_object)
                                        .is_some_and(|unit| unit.is_empty()) =>
                            {
                                Slot::MaybeEntity(None)
                            }
                            _ => Slot::data(value, &func.types[*dst]),
                        };
                    }
                }
            }
        }
        for table in self.memo.iter_mut().flatten() {
            table.fill(None);
        }
    }
    pub(super) fn active(&self, func: usize, pc: usize) -> bool {
        matches!(self.ops[func][pc], WordOp::Less(..))
            && matches!(
                self.ops[func].get(pc + 2),
                Some(
                    WordOp::ArrayUpdate { .. }
                        | WordOp::ArrayInit(..)
                        | WordOp::MulAdd(..)
                        | WordOp::MulRem(..)
                        | WordOp::MapFold(..)
                        | WordOp::MapFill(..)
                        | WordOp::FieldUpdate { .. }
                        | WordOp::FieldAdd { .. }
                        | WordOp::Index(..)
                        | WordOp::Field(..)
                        | WordOp::Enter(..)
                        | WordOp::Leaf(..)
                        | WordOp::LeafPair(..)
                        | WordOp::LayerLeaf(..)
                        | WordOp::Mix(..)
                        | WordOp::MixQuarter(..)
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
        for reg in 0..len {
            match &*frame.regs.get(reg) {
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
                    word!(dst) =
                        div.remainder(checked!((word!(src) as i32).checked_mul(mul), 0)) as u64;
                    pc += 2
                }
                W::MapGet(dst, root, key) => {
                    if map.as_ref().is_none_or(|(reg, _)| *reg != root) {
                        map = Some((
                            root,
                            world
                                .map_snapshot(frame.regs.side(root).place())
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
                W::MapFold(temp, index, root, total, mult, div, scale, shift) => {
                    let (_, _, stride, test, _, limit, exit) = loop_step(&self.ops[func], pc, 7).unwrap();
                    let mut current = word!(index) as i32;
                    let mut sum = word!(total) as i32;
                    let stride = word!(stride) as i32;
                    let limit = word!(limit) as i32;
                    let shift = word!(shift) as i32;
                    let mut table = None;
                    loop {
                        let first = checked!(current.checked_mul(mult), 0);
                        let scaled = checked!(div.remainder(first).checked_mul(scale), 2);
                        let key = checked!(scaled.checked_add(shift), 3);
                        if table.is_none() {
                            table = Some(world.map_snapshot(frame.regs.side(root).place()).map_err(|kind| fail!(kind, 4, 0))?);
                        }
                        let value = table.as_ref().unwrap().map_word(key).map_err(|_| fail!(Fault::InvalidLocation, 4, 0))?;
                        sum = checked!(sum.checked_add(value as i32), 6);
                        current = checked!(current.checked_add(stride), 7);
                        charge!(8, 0);
                        if current >= limit {
                            word!(temp) = value;
                            break;
                        }
                    }
                    word!(total) = sum as u64;
                    word!(index) = current as u64;
                    word!(test) = 0;
                    pc = exit;
                }
                W::MapFill(key, value, index, scale, shift, start, root, plan) => {
                    let (_, _, stride, test, _, limit, exit) = loop_step(&self.ops[func], pc, 4).unwrap();
                    let mut current = word!(index) as i32;
                    let start = word!(start) as i32;
                    let shift = word!(shift) as i32;
                    let stride = word!(stride) as i32;
                    let limit = word!(limit) as i32;
                    map = None;
                    let scaled = checked!(current.checked_mul(scale), 0);
                    let mut entry = checked!(scaled.checked_add(shift), 1);
                    let mut payload = checked!(start.checked_add(current), 2);
                    world.with_word_map_mut(frame.regs.side(root).place(), &self.map_plans[plan],
                        |mut window, copied, clock| -> Result<(), _> {
                            loop {
                                window.put(entry.into(), payload as u64);
                                *clock += 1;
                                *copied += 8;
                                current = checked!(current.checked_add(stride), 4);
                                charge!(5, 0);
                                if current >= limit { return Ok(()); }
                                let scaled = checked!(current.checked_mul(scale), 0);
                                entry = checked!(scaled.checked_add(shift), 1);
                                payload = checked!(start.checked_add(current), 2);
                            }
                        }).map_err(|kind| fail!(kind, 3, 0))??;
                    word!(key) = entry as u64;
                    word!(value) = payload as u64;
                    word!(index) = current as u64;
                    word!(test) = 0;
                    pc = exit;
                }
                W::MapPut(root, key, src) => {
                    map = None;
                    world
                        .put_word(frame.regs.side(root).place(), word!(key) as i32, word!(src))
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
                            word!(dst) = div.remainder(val) as u64;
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
                    word!(dst) = div.remainder(checked!(val.checked_add(num), 2)) as u64;
                    pc += 4
                }
                W::Mix(dst, src, mul, rhs, div) => {
                    let val = checked!((word!(src) as i32).checked_mul(mul), 0);
                    let add = if rhs == dst { val } else { word!(rhs) as i32 };
                    word!(dst) = div.remainder(checked!(val.checked_add(add), 1)) as u64;
                    pc += 3
                }
                W::MixQuarter(dst, src, mul, rhs, div, sum, tmp) => {
                    let repeat = loop_step(&self.ops[func], pc, 6);
                    if let Some((out, left, right, test, index, limit, exit)) = repeat
                        && dst == src && out == index && out == left
                        && ![sum, index, test].contains(&dst)
                        && ![index, test].contains(&sum) && index != test
                        && ![sum, index, test].contains(&rhs)
                        && ![dst, sum, index, test].contains(&right)
                        && ![dst, sum, index, test].contains(&limit)
                        && tmp.is_none()
                    {
                        let add = word!(rhs) as i32;
                        let step = word!(right) as i32;
                        let end = word!(limit) as i32;
                        let mut value = word!(src) as i32;
                        let mut accumulator = word!(sum) as i64;
                        let mut counter = word!(index) as i32;
                        loop {
                            let product = checked!(value.checked_mul(mul), 0);
                            value = div.remainder(checked!(product.checked_add(if rhs == dst { product } else { add }), 1));
                            accumulator = checked!(accumulator.checked_add(i64::from(value) << 30), 5);
                            counter = checked!(counter.checked_add(step), 6);
                            charge!(7, 0);
                            if counter >= end { break; }
                        }
                        word!(dst) = value as u64;
                        word!(sum) = accumulator as u64;
                        word!(index) = counter as u64;
                        word!(test) = 0;
                        pc = exit;
                        continue;
                    }
                    loop {
                        let product = checked!((word!(src) as i32).checked_mul(mul), 0);
                        let add = if rhs == dst {
                            product
                        } else {
                            word!(rhs) as i32
                        };
                        let value = div.remainder(checked!(product.checked_add(add), 1));
                        let quarter = i64::from(value) << 30;
                        word!(sum) = checked!((word!(sum) as i64).checked_add(quarter), 5) as u64;
                        word!(dst) = value as u64;
                        if let Some(tmp) = tmp {
                            word!(tmp) = quarter as u64;
                        }
                        if let Some((out, left, right, test, index, limit, exit)) = repeat {
                            word!(out) =
                                checked!((word!(left) as i32).checked_add(word!(right) as i32), 6)
                                    as u64;
                            charge!(7, 0);
                            let again = (word!(index) as i32) < (word!(limit) as i32);
                            word!(test) = again as u64;
                            if again {
                                continue;
                            }
                            pc = exit;
                        } else {
                            pc += 6;
                        }
                        break;
                    }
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
                W::ArrayInit(root, key, value, left, right, place) => {
                    let repeat = loop_step(&self.ops[func], pc, 3);
                    loop {
                        let block = word!(root) as usize;
                        let index = word!(key) as i32 as usize;
                        let cell = frame.blocks[block]
                            .get_mut(index)
                            .ok_or_else(|| fail!(Fault::OutOfBounds, 0, 0))?;
                        let result =
                            checked!((word!(left) as i32).checked_add(word!(right) as i32), 1)
                                as u64;
                        *cell = result;
                        word!(value) = result;
                        if let Some(place) = place {
                            self.offsets[place] = Some(block);
                            word!(place) = index as u64;
                        }
                        if let Some((out, left, right, test, index, limit, exit)) = repeat {
                            word!(out) =
                                checked!((word!(left) as i32).checked_add(word!(right) as i32), 3)
                                    as u64;
                            charge!(4, 0);
                            let again = (word!(index) as i32) < (word!(limit) as i32);
                            word!(test) = again as u64;
                            if again {
                                continue;
                            }
                            pc = exit;
                        } else {
                            pc += 3;
                        }
                        break;
                    }
                }
                W::ArrayUpdate {
                    fold,
                    root,
                    key,
                    save: [dst, tmp, acc],
                    rhs,
                    mul,
                    div,
                } => {
                    let width = if fold.is_some() { 10 } else { 7 };
                    let repeat = loop_step(&self.ops[func], pc, width);
                    #[cfg(feature = "portable")]
                    if code.portable_enabled && let Some(total) = fold
                        && let Some((_, _, stride, test, _, limit, exit)) =
                            array_loop(&self.ops[func], pc, root, key, rhs, total, [dst, tmp, acc])
                    {
                        let block = word!(root) as usize;
                        let mut state = super::portable::ArrayLoop {
                            budget: *budget, fuel: *fuel, multiplier: div.multiplier,
                            shift: div.shift, divisor: div.divisor, multiply: mul,
                            index: word!(key) as i32, total: word!(total) as i32,
                            stride: word!(stride) as i32, limit: word!(limit) as i32,
                            rhs: word!(rhs) as i32, metered: u32::from(metered),
                        };
                        let outcome = state.update(&mut frame.blocks[block]);
                        (*budget, *fuel) = (state.budget, state.fuel);
                        outcome.map_err(|(kind, delta)| fail!(kind, delta, 0))?;
                        word!(key) = state.index as u64;
                        word!(total) = state.total as u64;
                        word!(test) = 0;
                        pc = exit;
                        continue;
                    }
                    loop {
                        let block = word!(root) as usize;
                        let index = word!(key) as i32 as usize;
                        let cell = frame.blocks[block]
                            .get_mut(index)
                            .ok_or_else(|| fail!(Fault::OutOfBounds, 0, 0))?;
                        let product = checked!((*cell as i32).checked_mul(mul), 3);
                        let result = div
                            .remainder(checked!(product.checked_add(word!(rhs) as i32), 4))
                            as u64;
                        *cell = result;
                        if let Some(acc) = acc {
                            word!(acc) = result;
                        }
                        for reg in [dst, tmp].into_iter().flatten() {
                            self.offsets[reg] = Some(block);
                            word!(reg) = index as u64;
                        }
                        if let Some(total) = fold {
                            word!(total) =
                                checked!((word!(total) as i32).checked_add(result as i32), 9)
                                    as u64;
                        }
                        if let Some((out, left, right, test, index, limit, exit)) = repeat {
                            word!(out) = checked!(
                                (word!(left) as i32).checked_add(word!(right) as i32),
                                width
                            ) as u64;
                            charge!(width + 1, 0);
                            let again = (word!(index) as i32) < (word!(limit) as i32);
                            word!(test) = again as u64;
                            if again {
                                continue;
                            }
                            pc = exit;
                        } else {
                            pc += width;
                        }
                        break;
                    }
                }
                W::FieldUpdate {
                    root,
                    save: [dst, tmp, acc, rhs],
                    left,
                    right,
                    div,
                } => {
                    let block = word!(root) as usize;
                    let data = &mut frame.blocks[block];
                    if let Some(plan) = self.field_loops[func][pc] {
                        let index = word!(plan.index) as i32;
                        let stride = word!(plan.stride) as i32;
                        let limit = word!(plan.limit) as i32;
                        let rhs_value = plan.rhs.map_or(0, |reg| word!(reg) as i32);
                        let (first, second, next) = plan.run(data[left] as i32, data[right] as i32,
                            index, stride, limit, rhs_value, budget, fuel, metered)
                            .map_err(|(kind, delta)| fail!(kind, delta, 0))?;
                        data[left] = first as u64;
                        data[right] = second as u64;
                        if let Some(reg) = acc { word!(reg) = first as u64; }
                        let [_, _, value, result] = plan.save;
                        if let Some(reg) = value { word!(reg) = first as u64; }
                        if let Some(reg) = result { word!(reg) = second as u64; }
                        word!(plan.index) = next as u64;
                        word!(plan.test) = 0;
                        pc = plan.exit;
                        continue;
                    }
                    let add = data[right];
                    let result = div
                        .remainder_near(checked!((data[left] as i32).checked_add(add as i32), 5))
                        as u64;
                    data[left] = result;
                    if let Some(acc) = acc {
                        word!(acc) = result;
                    }
                    if let Some(rhs) = rhs {
                        word!(rhs) = add;
                    }
                    for (reg, index) in [(dst, left), (tmp, right)] {
                        if let Some(reg) = reg {
                            self.offsets[reg] = Some(block);
                            word!(reg) = index as u64
                        }
                    }
                    pc += 8
                }
                W::FieldAdd {
                    root,
                    save: [dst, tmp, val, acc],
                    rhs,
                    left,
                    right,
                    div,
                } => {
                    let block = word!(root) as usize;
                    let data = &mut frame.blocks[block];
                    let value = data[right];
                    let add = rhs.map_or(value, |reg| word!(reg));
                    let result =
                        div.remainder_near(checked!((value as i32).checked_add(add as i32), 3)) as u64;
                    data[left] = result;
                    if let Some(val) = val {
                        word!(val) = value;
                    }
                    if let Some(acc) = acc {
                        word!(acc) = result;
                    }
                    for (reg, index) in [(dst, left), (tmp, right)] {
                        if let Some(reg) = reg {
                            self.offsets[reg] = Some(block);
                            word!(reg) = index as u64
                        }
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
                        return Err(fail!(Fault::OutOfBounds, 0, 0));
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
                    if let Some((_, _, stride, test, index, limit, exit)) =
                        leaf_loop(&self.ops[func], pc, dst, src)
                    {
                        let mut value = word!(src) as i32;
                        let mut current = word!(index) as i32;
                        let increment = word!(stride) as i32;
                        let end = word!(limit) as i32;
                        let sites = &code.funcs[target].sites;
                        loop {
                            charge!(0, 1);
                            *serial += 1;
                            let product = value.checked_mul(mul).ok_or_else(|| (Fault::Overflow, sites[0].clone()))?;
                            let sum = product.checked_add(add).ok_or_else(|| (Fault::Overflow, sites[2].clone()))?;
                            value = div.remainder(sum);
                            current = checked!(current.checked_add(increment), 1);
                            charge!(2, 0);
                            if current >= end { break; }
                        }
                        word!(dst) = value as u64;
                        word!(index) = current as u64;
                        word!(test) = 0;
                        pc = exit;
                        continue;
                    }
                    charge!(0, 1);
                    *serial += 1;
                    let overflow =
                        |at: usize| (Fault::Overflow, code.funcs[target].sites[at].clone());
                    let product = (word!(src) as i32)
                        .checked_mul(mul)
                        .ok_or_else(|| overflow(0))?;
                    word!(dst) =
                        div.remainder(product.checked_add(add).ok_or_else(|| overflow(2))?) as u64;
                    pc += 1
                }
                W::LeafPair(dst, src, target) => {
                    let pair = &code.funcs[target];
                    let Ins::Enter { target: leaf, .. } = pair.ops[0] else {
                        unreachable!()
                    };
                    let plan = self.leaves[leaf].as_ref().unwrap();
                    let inner_metered = metered || pair.owner.is_some();
                    let mut value = word!(src) as i32;
                    let repeat = leaf_loop(&self.ops[func], pc, dst, src);
                    let (mut current, increment, end) = repeat.map_or((0, 0, 0), |(_, _, stride, _, index, limit, _)| {
                        (word!(index) as i32, word!(stride) as i32, word!(limit) as i32)
                    });
                    loop {
                        charge!(0, 1);
                        *serial += 1;
                        for step in 0..2 {
                        let fault = |kind| {
                            let mut site = pair.sites[step].clone();
                            site.ordinal += 1;
                            (kind, site)
                        };
                        *budget = budget
                            .checked_sub(1)
                            .ok_or_else(|| fault(Fault::Abandoned))?;
                        if inner_metered {
                            *fuel = fuel
                                .checked_sub(1)
                                .ok_or_else(|| fault(Fault::FuelExhausted))?;
                        }
                        *serial += 1;
                        let overflow =
                            |at: usize| (Fault::Overflow, code.funcs[leaf].sites[at].clone());
                        let product = value.checked_mul(plan.mul).ok_or_else(|| overflow(0))?;
                            value = plan
                            .div
                            .remainder(product.checked_add(plan.add).ok_or_else(|| overflow(2))?);
                        }
                        if repeat.is_none() { break; }
                        current = checked!(current.checked_add(increment), 1);
                        charge!(2, 0);
                        if current >= end { break; }
                    }
                    word!(dst) = value as u64;
                    if let Some((_, _, _, test, index, _, exit)) = repeat {
                        word!(index) = current as u64;
                        word!(test) = 0;
                        pc = exit;
                    } else {
                        pc += 1;
                    }
                }
                W::LayerLeaf(dst, src, target) => {
                    let plan = self.leaves[target].as_ref().unwrap();
                    let repeat = leaf_loop(&self.ops[func], pc, dst, src);
                    let (mut current, increment, end) = repeat.map_or((0, 0, 0), |(_, _, stride, _, index, limit, _)| {
                        (word!(index) as i32, word!(stride) as i32, word!(limit) as i32)
                    });
                    let mut value = word!(src) as i32;
                    loop {
                        charge!(0, 1);
                        *serial += 1;
                        let mut layer_metered = metered;
                        for &layer in &plan.layers {
                            layer_metered |= code.funcs[layer].owner.is_some();
                            let fault = |kind| {
                                let mut site = code.funcs[layer].sites[0].clone();
                                site.ordinal += 1;
                                (kind, site)
                            };
                            *budget = budget.checked_sub(1).ok_or_else(|| fault(Fault::Abandoned))?;
                            if layer_metered {
                                *fuel = fuel.checked_sub(1).ok_or_else(|| fault(Fault::FuelExhausted))?;
                            }
                        }
                        let overflow = |at: usize| (Fault::Overflow, code.funcs[plan.core].sites[at].clone());
                        let product = value.checked_mul(plan.mul).ok_or_else(|| overflow(0))?;
                        value = plan.div.remainder(product.checked_add(plan.add).ok_or_else(|| overflow(2))?);
                        if repeat.is_none() { break; }
                        current = checked!(current.checked_add(increment), 1);
                        charge!(2, 0);
                        if current >= end { break; }
                    }
                    word!(dst) = value as u64;
                    if let Some((_, _, _, test, index, _, exit)) = repeat {
                        word!(index) = current as u64;
                        word!(test) = 0;
                        pc = exit;
                    } else {
                        pc += 1;
                    }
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
        for reg in 0..len {
            if let Some(block) = self.offsets[reg] {
                frame.regs.set(reg, Slot::Offset(block, self.words[reg] as usize))
            } else if matches!(&code.funcs[func].types[reg],Ty::Value(id) if id=="bool" || id=="i32" || id=="Q32.32")
            {
                frame.regs.set(reg, Slot::Cell(self.words[reg]));
                *copied += 8
            }
        }
        frame.pc = pc;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::Divisor;

    #[test]
    fn reciprocal_remainder() {
        let mut seed = 17u64;
        for denominator in (1..=1024).chain([i32::MAX, i32::MAX - 1, 1 << 30, (1 << 30) + 1]) {
            let divisor = Divisor::new(denominator);
            for value in [
                i32::MIN,
                i32::MIN + 1,
                -denominator,
                -1,
                0,
                1,
                denominator - 1,
                denominator,
                i32::MAX,
            ] {
                assert_eq!(divisor.remainder(value), value % denominator);
            }
            for _ in 0..64 {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                let value = (seed >> 32) as i32;
                assert_eq!(divisor.remainder(value), value % denominator);
                let odd = (seed as i32 & i32::MAX) | 1;
                assert_eq!(Divisor::new(odd).remainder(value), value % odd);
            }
        }
    }
}
