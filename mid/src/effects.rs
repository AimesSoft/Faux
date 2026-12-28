//! 效果表：每种指令的族、会不会失败、读写哪些状态、杀死哪些事实，以及排序与推测用到的标记。
//! 所有遍和校验器只查这张表，不自己按指令名推断效果。
//!
//! 表由三个穷尽匹配组成：普通指令、终结指令、原样指令包着的执行形操作。新加的指令或执行形
//! 操作不在这里登记就编译不过。原样指令的效果按包着的执行形操作取；取不到精确效果的（写世界、
//! 写世界结构、控制）一律按最保守登记：读写全部状态、杀死全部事实。

use crate::ir::{ArithOp, Op, Term};
use faux_exec::ir::{Builtin, Op as ExecOp};
use std::fmt;

/// 指令族。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Family {
    /// 纯全函数：只依赖操作数。
    Pure,
    /// 浮点：可以移动，不可以改写。
    Float,
    /// 检查与断言。
    Check,
    /// 计费与批量预检。
    Charge,
    /// 位置的根。
    Root,
    /// 世界读。
    WorldRead,
    /// 世界写：检查已拆出，本身不失败。
    WorldWrite,
    /// 带位点的世界写：失败无法在调用前拆出。
    SitedWrite,
    /// 出箱。
    Outbox,
    /// 同步外部调用。
    External,
    /// 快照。
    Snapshot,
    /// 控制：跳转、返回、挂起、未内联的调用与进入下层。
    Control,
    /// 原样指令。
    Raw,
}

/// 指令读写的状态部分，可组合。
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Parts(u16);

impl Parts {
    pub const NONE: Self = Self(0);
    /// 世界的格子：各根下位置上的值与见证，含根的建立与移除。
    pub const WORLD: Self = Self(1);
    /// 世界结构：实体集、出生号、组件安装。
    pub const STRUCTURE: Self = Self(1 << 1);
    /// 两本账：预算与燃料。
    pub const LEDGER: Self = Self(1 << 2);
    /// 外壳输入与可见事件：段内不变。
    pub const INPUTS: Self = Self(1 << 3);
    /// 事件出箱。
    pub const EVENTS: Self = Self(1 << 4);
    /// 启动任务出箱。
    pub const STARTED: Self = Self(1 << 5);
    /// 定时器出箱。
    pub const TIMERS: Self = Self(1 << 6);
    /// 输出出箱。
    pub const OUTPUT: Self = Self(1 << 7);
    /// 存档出箱。
    pub const SAVES: Self = Self(1 << 8);
    /// 表现出箱。
    pub const OVERLAY: Self = Self(1 << 9);
    /// 宿主请求出箱。
    pub const HOST_REQUESTS: Self = Self(1 << 10);
    pub const ALL: Self = Self((1 << 11) - 1);

    const NAMES: [&'static str; 11] = [
        "WORLD",
        "STRUCTURE",
        "LEDGER",
        "INPUTS",
        "EVENTS",
        "STARTED",
        "TIMERS",
        "OUTPUT",
        "SAVES",
        "OVERLAY",
        "HOST_REQUESTS",
    ];

    pub const fn with(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }
    pub const fn intersects(self, other: Self) -> bool {
        self.0 & other.0 != 0
    }
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }
}

impl fmt::Debug for Parts {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        let names = Self::NAMES
            .iter()
            .enumerate()
            .filter(|(bit, _)| self.0 & (1 << bit) != 0)
            .map(|(_, name)| *name);
        out.debug_set().entries(names).finish()
    }
}

/// 指令杀死哪些事实；具体的杀死集由 `kill::Edit` 按操作数求出。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kills {
    None,
    /// 整值写，按 K(q, T)。
    Store,
    Push,
    Pop,
    InsertErase,
    SortClear,
    Put,
    Remove,
    TakeLocal,
    AttachDetach,
    Destroy,
    Spawn,
    /// 一个激活结束：它的局部根全部移除，以局部为根的位置事实失效；资源、组件与实体的事实不动。
    Locals,
    /// 全部事实。
    All,
}

/// 推测执行（挪到执行得更多的地方）所需的前置事实。操作数按构造里值操作数出现的顺序编号。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Need {
    /// 该操作数位置有效。
    Valid(usize),
    /// 后一个操作数的下标落在前一个操作数数组的长度内。
    Bounds(usize, usize),
    /// 该操作数位置的分支是本指令的分支。
    Case(usize),
    /// 该操作数实体装有本指令的组件。
    Installed(usize),
    /// 该操作数已通过 i32 范围检查。
    FitI32(usize),
    /// 除数不为零，纯除法或余数运算还要求输入不构成 MIN/-1。
    Divisor(usize),
}

/// 推测执行的条件。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pre {
    /// 没有前置条件，只受数据依赖约束。
    Free,
    /// 这些前置事实在新位置成立时可以推测执行。
    Needs(&'static [Need]),
    /// 不推测执行。
    Pinned,
}

/// 一种指令的效果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Effect {
    pub family: Family,
    /// 可能失败（以某种故障在本位点结束整帧）。
    pub fails: bool,
    pub reads: Parts,
    pub writes: Parts,
    pub kills: Kills,
    /// 账本观察者：看实际落账后的余额，之前要写回、之后要重读。
    pub observes_ledger: bool,
    /// 回调：原生侧会回到宿主，回来后地址全部要重取。
    pub callback: bool,
    /// 提交点或不可撤销点：可失败指令、出箱指令不越过它。
    pub barrier: bool,
    /// 每次执行得到新的身份（新根、新实体、新快照句柄），两条不能合并。
    pub fresh: bool,
    pub pre: Pre,
}

const PURE: Effect = Effect {
    family: Family::Pure,
    fails: false,
    reads: Parts::NONE,
    writes: Parts::NONE,
    kills: Kills::None,
    observes_ledger: false,
    callback: false,
    barrier: false,
    fresh: false,
    pre: Pre::Free,
};
const DIVIDE: Effect = Effect {
    pre: Pre::Needs(&[Need::Divisor(1)]),
    ..PURE
};
const NARROW_I32: Effect = Effect {
    pre: Pre::Needs(&[Need::FitI32(0)]),
    ..PURE
};
const FLOAT: Effect = Effect {
    family: Family::Float,
    ..PURE
};
const CHECK: Effect = Effect {
    family: Family::Check,
    fails: true,
    pre: Pre::Pinned,
    ..PURE
};
const ASSUME: Effect = Effect {
    family: Family::Check,
    pre: Pre::Pinned,
    ..PURE
};
const CHARGE: Effect = Effect {
    family: Family::Charge,
    fails: true,
    reads: Parts::LEDGER,
    writes: Parts::LEDGER,
    pre: Pre::Pinned,
    ..PURE
};
const METER_GUARD: Effect = Effect {
    family: Family::Charge,
    reads: Parts::LEDGER,
    pre: Pre::Pinned,
    ..PURE
};
const READ_LEDGER: Effect = Effect {
    family: Family::Charge,
    reads: Parts::LEDGER,
    pre: Pre::Pinned,
    ..PURE
};
const WRITE_LEDGER: Effect = Effect {
    family: Family::Charge,
    writes: Parts::LEDGER,
    pre: Pre::Pinned,
    ..PURE
};
const CHARGE_LOCAL: Effect = Effect {
    fails: true,
    reads: Parts::LEDGER,
    writes: Parts::LEDGER,
    pre: Pre::Pinned,
    ..CHARGE
};
/// 守卫已覆盖的扣减不会失败。
const DEBIT_LOCAL: Effect = Effect {
    fails: false,
    ..CHARGE_LOCAL
};
const METER_GUARD_LOCAL: Effect = Effect {
    family: Family::Charge,
    reads: Parts::LEDGER,
    pre: Pre::Pinned,
    ..PURE
};
const RESOURCE: Effect = Effect {
    family: Family::Root,
    ..PURE
};
const COMPONENT: Effect = Effect {
    family: Family::Root,
    reads: Parts::STRUCTURE,
    pre: Pre::Needs(&[Need::Installed(0)]),
    ..PURE
};
const LOCAL: Effect = Effect {
    family: Family::Root,
    writes: Parts::WORLD,
    fresh: true,
    pre: Pre::Pinned,
    ..PURE
};
/// 内联帧的进入与离开是控制边界；离开时该帧的局部全部失效。
const ENTER_INLINE: Effect = Effect {
    family: Family::Control,
    fresh: true,
    ..JUMP
};
const LEAVE_INLINE: Effect = Effect {
    writes: Parts::WORLD,
    kills: Kills::Locals,
    ..ENTER_INLINE
};
const READ: Effect = Effect {
    family: Family::WorldRead,
    reads: Parts::WORLD,
    pre: Pre::Needs(&[Need::Valid(0)]),
    ..PURE
};
const VALID: Effect = Effect {
    pre: Pre::Free,
    ..READ
};
const INSTALLED: Effect = Effect {
    reads: Parts::STRUCTURE,
    pre: Pre::Free,
    ..READ
};
const PROJ_CASE: Effect = Effect {
    pre: Pre::Needs(&[Need::Valid(0), Need::Case(0)]),
    ..READ
};
const PROJ_INDEX: Effect = Effect {
    pre: Pre::Needs(&[Need::Valid(0), Need::FitI32(1), Need::Bounds(0, 1)]),
    ..READ
};
/// 键是否存在不是五种事实之一，不推测。
const PROJ_KEY: Effect = Effect {
    pre: Pre::Pinned,
    ..READ
};
const WRITE: Effect = Effect {
    family: Family::WorldWrite,
    reads: Parts::WORLD,
    writes: Parts::WORLD,
    pre: Pre::Pinned,
    ..PURE
};
const STRUCTURE_WRITE: Effect = Effect {
    reads: Parts::WORLD.with(Parts::STRUCTURE),
    writes: Parts::WORLD.with(Parts::STRUCTURE),
    ..WRITE
};
const SPAWN: Effect = Effect {
    family: Family::SitedWrite,
    fails: true,
    reads: Parts::STRUCTURE,
    writes: Parts::STRUCTURE,
    kills: Kills::Spawn,
    fresh: true,
    pre: Pre::Pinned,
    ..PURE
};
const SCHEDULE: Effect = Effect {
    family: Family::SitedWrite,
    fails: true,
    writes: Parts::TIMERS,
    pre: Pre::Pinned,
    ..PURE
};
const OUTBOX: Effect = Effect {
    family: Family::Outbox,
    pre: Pre::Pinned,
    ..PURE
};
const EXTERN: Effect = Effect {
    family: Family::External,
    fails: true,
    writes: Parts::OVERLAY.with(Parts::HOST_REQUESTS),
    observes_ledger: true,
    callback: true,
    barrier: true,
    pre: Pre::Pinned,
    ..PURE
};
const SNAPSHOT: Effect = Effect {
    family: Family::Snapshot,
    fails: true,
    reads: Parts::WORLD.with(Parts::STRUCTURE).with(Parts::TIMERS),
    fresh: true,
    pre: Pre::Pinned,
    ..PURE
};
const JUMP: Effect = Effect {
    family: Family::Control,
    pre: Pre::Pinned,
    ..PURE
};
const RET: Effect = Effect {
    reads: Parts::LEDGER,
    observes_ledger: true,
    barrier: true,
    ..JUMP
};
const SUSPEND: Effect = Effect {
    reads: Parts::ALL,
    writes: Parts::ALL,
    kills: Kills::All,
    observes_ledger: true,
    callback: true,
    barrier: true,
    ..JUMP
};
/// 未内联的调用与进入下层：被调者可能失败、可能挂起、做任何事。
const CALL: Effect = Effect {
    fails: true,
    ..SUSPEND
};

/// 原样指令的基线：原生侧经旧发射器转接，一律当回调；不推测。
const RAW: Effect = Effect {
    family: Family::Raw,
    callback: true,
    pre: Pre::Pinned,
    ..PURE
};
/// 取不到精确效果的原样指令。
const RAW_ALL: Effect = Effect {
    fails: true,
    reads: Parts::ALL,
    writes: Parts::ALL,
    kills: Kills::All,
    observes_ledger: true,
    barrier: true,
    ..RAW
};

/// 普通指令的效果。
pub fn effect(op: &Op) -> Effect {
    match op {
        Op::Arith(ArithOp::Div | ArithOp::Rem, ..)
        | Op::OvArith(ArithOp::Div | ArithOp::Rem, ..) => DIVIDE,
        Op::NarrowI32(..) => NARROW_I32,
        Op::Const(..)
        | Op::Literal(..)
        | Op::Icmp(..)
        | Op::Arith(..)
        | Op::OvArith(..)
        | Op::FitI32(..)
        | Op::IndexInBounds(..)
        | Op::Select(..)
        | Op::BorrowRead(..)
        | Op::PackOptional(..)
        | Op::IsCase(..)
        | Op::Payload(..)
        | Op::Min(..)
        | Op::Max(..)
        | Op::Clamp(..)
        | Op::Floor(..)
        | Op::SinTurns(..)
        | Op::Disjoint(..) => PURE,
        Op::EqBits(..) | Op::Fcmp(..) | Op::TotalCmp(..) | Op::Farith(..) | Op::Fconvert(..) => {
            FLOAT
        }
        Op::Check(..) => CHECK,
        Op::Assume(..) => ASSUME,
        Op::Charge(..) => CHARGE,
        Op::MeterGuard(..) => METER_GUARD,
        Op::ReadLedger => READ_LEDGER,
        Op::WriteLedger(..) => WRITE_LEDGER,
        Op::ChargeLocal(..) => CHARGE_LOCAL,
        Op::MeterGuardLocal(..) => METER_GUARD_LOCAL,
        Op::DebitLocal(..) => DEBIT_LOCAL,
        Op::Resource(..) => RESOURCE,
        Op::Component(..) => COMPONENT,
        Op::EnterInline(..) => ENTER_INLINE,
        Op::LeaveInline(..) => LEAVE_INLINE,
        Op::Local(..) => LOCAL,
        Op::Valid(..) | Op::CanTakeLocal(..) => VALID,
        Op::Installed(..) | Op::Alive(..) => INSTALLED,
        Op::Len(..)
        | Op::Tag(..)
        | Op::Load(..)
        | Op::HasKey(..)
        | Op::ArrayContains(..)
        | Op::ProjField(..) => READ,
        Op::ProjCase(..) => PROJ_CASE,
        Op::ProjIndex(..) => PROJ_INDEX,
        Op::ProjKey(..) => PROJ_KEY,
        Op::Store(..) => Effect {
            kills: Kills::Store,
            ..WRITE
        },
        Op::Push(..) => Effect {
            kills: Kills::Push,
            ..WRITE
        },
        Op::Pop(..) => Effect {
            kills: Kills::Pop,
            ..WRITE
        },
        Op::Insert(..) | Op::Erase(..) => Effect {
            kills: Kills::InsertErase,
            ..WRITE
        },
        Op::Sort(..) | Op::Clear(..) => Effect {
            kills: Kills::SortClear,
            ..WRITE
        },
        Op::Put(..) => Effect {
            kills: Kills::Put,
            ..WRITE
        },
        Op::Remove(..) => Effect {
            kills: Kills::Remove,
            ..WRITE
        },
        Op::TakeLocal(..) => Effect {
            kills: Kills::TakeLocal,
            ..WRITE
        },
        Op::Destroy(..) => Effect {
            kills: Kills::Destroy,
            ..STRUCTURE_WRITE
        },
        Op::Attach(..) | Op::Detach(..) => Effect {
            kills: Kills::AttachDetach,
            ..STRUCTURE_WRITE
        },
        Op::Spawn => SPAWN,
        Op::Schedule { .. } => SCHEDULE,
        Op::Emit(..) => Effect {
            writes: Parts::EVENTS,
            ..OUTBOX
        },
        Op::Start { .. } => Effect {
            writes: Parts::STARTED,
            ..OUTBOX
        },
        Op::Print(..) => Effect {
            writes: Parts::OUTPUT,
            ..OUTBOX
        },
        Op::FillCell(..) | Op::PanelText(..) => Effect {
            writes: Parts::OVERLAY,
            ..OUTBOX
        },
        Op::HostRequest(..) => Effect {
            writes: Parts::OVERLAY.with(Parts::HOST_REQUESTS),
            ..OUTBOX
        },
        Op::ExternCall(..) => EXTERN,
        Op::Snapshot => SNAPSHOT,
        Op::RawOp { raw, .. } => exec_effect(&raw.op),
    }
}

/// 终结指令的效果。
pub fn term_effect(term: &Term) -> Effect {
    match term {
        Term::Br(..) | Term::Jump(..) => JUMP,
        Term::Ret(..) => RET,
        Term::Yield { .. } => SUSPEND,
        Term::Call { .. } | Term::Next { .. } => CALL,
        Term::RawTerm { raw, .. } => exec_effect(&raw.op),
    }
}

/// 原样指令按包着的执行形操作取的效果。
pub fn exec_effect(op: &ExecOp) -> Effect {
    use ExecOp::*;
    let reads = |parts| Effect {
        reads: parts,
        ..RAW
    };
    let ledger = |effect: Effect, charge: bool| {
        if charge {
            Effect {
                reads: effect.reads.with(Parts::LEDGER),
                writes: effect.writes.with(Parts::LEDGER),
                observes_ledger: true,
                ..effect
            }
        } else {
            effect
        }
    };
    let effect = match op {
        Int(..)
        | Const(..)
        | Adjust { .. }
        | Add(..)
        | Add64(..)
        | Arithmetic32(..)
        | Numeric(..)
        | Convert(..)
        | Equal(..)
        | Mark
        | GuardInout(_, false)
        | RegistryLookup(..)
        | Less(..)
        | Copy(..)
        | PackRecord(..)
        | PackSum(..)
        | IsCase(..)
        | BorrowRead(..)
        | IntegerRepr(..)
        | Resource(..)
        | OpenFrozen(..)
        | AdvanceFrozen(..)
        | AdvanceInput(..)
        | Todo => RAW,
        Builtin(_, builtin, _, charge) => ledger(builtin_effect(*builtin), *charge),
        ExternCall(_, _, _, charge) => ledger(
            Effect {
                writes: EXTERN.writes,
                barrier: true,
                ..RAW
            },
            *charge,
        ),
        Charge(..) | ChargeNext | GuardInout(_, true) => Effect {
            reads: Parts::LEDGER,
            writes: Parts::LEDGER,
            observes_ledger: true,
            ..RAW
        },
        Snapshot(..) => Effect {
            reads: SNAPSHOT.reads,
            fresh: true,
            ..RAW
        },
        Start(..) => Effect {
            reads: Parts::LEDGER,
            writes: Parts::LEDGER.with(Parts::STARTED),
            observes_ledger: true,
            ..RAW
        },
        Schedule(..) => Effect {
            writes: Parts::TIMERS,
            ..RAW
        },
        Emit(..) => Effect {
            writes: Parts::EVENTS,
            ..RAW
        },
        Events(..) | OpenInputs(..) => reads(Parts::INPUTS),
        ProbeIndex(..) | ProbePlace(..) | OpenArray(..) | AdvanceArray(..) | Field(..)
        | Case(..) | Index(..) | Key(..) | KeyPlace(..) | Read(..) | TryRead(..) => reads(Parts::WORLD),
        ProbeComponent(..)
        | ProbeComponentPlace(..)
        | EntityComponent(..)
        | OpenEntities(..)
        | AdvanceEntity(..)
        | OpenQuery(..)
        | AdvanceQuery(..)
        | Component(..)
        | Open(..)
        | Row(..) => reads(Parts::WORLD.with(Parts::STRUCTURE)),
        Local(..) | ReadOnlyLocal(..) => Effect {
            writes: Parts::WORLD,
            fresh: true,
            ..RAW
        },
        TakeLocal(..) | Write(..) | Put(..) | Remove(..) | Insert(..) | Erase(..) | Sort(..)
        | Clear(..) => Effect {
            reads: Parts::WORLD,
            writes: Parts::WORLD,
            kills: Kills::All,
            ..RAW
        },
        Spawn(..) => Effect {
            reads: Parts::STRUCTURE.with(Parts::LEDGER),
            writes: Parts::STRUCTURE.with(Parts::LEDGER),
            observes_ledger: true,
            fresh: true,
            kills: Kills::All,
            ..RAW
        },
        Destroy(..) | Attach(..) | DetachEntity(..) | Install(..) | Detach(..) => Effect {
            reads: STRUCTURE_WRITE.reads,
            writes: STRUCTURE_WRITE.writes,
            kills: Kills::All,
            ..RAW
        },
        Call(..) | Next(..) | Yield | Return(..) | Jump(..) | Back(..) | Branch(..) => RAW_ALL,
    };
    Effect {
        fails: op.can_fail() || matches!(op, Snapshot(..)),
        ..effect
    }
}

/// 不计费时内建函数的效果。
fn builtin_effect(builtin: Builtin) -> Effect {
    use Builtin::*;
    match builtin {
        Abs | Floor | SaveSlot | IssueTicket | Min | Max | Clamp | SinTurns | CosTurns
        | TextConcat | ColorRgb | ColorMix | EntryName | BitAnd | BitOr | BitXor
        | FixBits | FixFromBits | TextCodes | TextFromCodes
        | TextLength | TextTake | TextDrop | TextContains => RAW,
        MapLength | MapKeys | ArrayLength | ArrayFirst | ArrayContains => Effect {
            reads: Parts::WORLD,
            ..RAW
        },
        ArrayPush | ArrayPop | MapRemove | ArrayClear => Effect {
            reads: Parts::WORLD,
            writes: Parts::WORLD,
            kills: Kills::All,
            ..RAW
        },
        Print => Effect {
            writes: Parts::OUTPUT,
            ..RAW
        },
        WriteSave => Effect {
            writes: Parts::SAVES,
            ..RAW
        },
        FillCell | PanelText => Effect {
            writes: Parts::OVERLAY,
            ..RAW
        },
        Format => Effect {
            reads: Parts::LEDGER,
            observes_ledger: true,
            ..RAW
        },
    }
}
