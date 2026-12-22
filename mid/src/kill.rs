//! 杀死集：一条写之后，哪些先前成立的事实可能不再成立。
//!
//! 事实有五种：位置有效（`Valid`）、数组或表的长度（`Len`）、和型的分支（`Tag`）、位置上的值
//! （`Val`），以及实体上的组件安装（`Installed`）与实体存活（`Alive`）。写由 `Edit` 描述，
//! `Edit::kills` 按写的种类与布局给出杀死集，其中整值写的部分就是 K(q, T)：按执行形模型里
//! `Cell::assign` 对布局递归，记录逐字段递归、和型与容器整体换新。
//!
//! 杀死集用相对写入位置的路径模式表达，不依赖具体分析。判断某条事实是否被杀时，根、下标、
//! 键、实体是否可能相同交给调用者的 `Alias` 回答：答不上来就当可能相同。

use crate::effects::{Kills, effect, term_effect};
use crate::ir::{Op, Term, ValueId};
use faux_exec::abi::{Id, Layout, Names};
use std::collections::BTreeSet;

/// 投影的一步；动态操作数是下标或键。
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Step<D> {
    Field(Id),
    Case(Id),
    Index(D),
    Key(D),
}

/// 位置：根加投影路径。
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Position<R, D> {
    pub root: R,
    pub path: Vec<Step<D>>,
}

/// 位置上的事实种类。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PlaceFact {
    Valid,
    Len,
    Tag,
    Val,
}

/// 一条事实。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fact<R, D, E> {
    At(PlaceFact, Position<R, D>),
    /// 实体上是否装有该组件。
    Installed(E, Id),
    Alive(E),
    NotAlive(E),
}

/// 位置事实种类的集合。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Facts(u8);

impl Facts {
    pub const VALID: Self = Self(1);
    pub const LEN: Self = Self(1 << 1);
    pub const TAG: Self = Self(1 << 2);
    pub const VAL: Self = Self(1 << 3);
    /// 有效、长度、分支：位置换新时失去的那些。
    pub const SHAPE: Self = Self(Self::VALID.0 | Self::LEN.0 | Self::TAG.0);
    pub const ALL: Self = Self(Self::SHAPE.0 | Self::VAL.0);

    pub fn has(self, fact: PlaceFact) -> bool {
        let bit = match fact {
            PlaceFact::Valid => Self::VALID,
            PlaceFact::Len => Self::LEN,
            PlaceFact::Tag => Self::TAG,
            PlaceFact::Val => Self::VAL,
        };
        self.0 & bit.0 != 0
    }
}

/// 回答两个根、两个动态操作数、两个实体是否可能相同。答不上来时回答"可能"。
pub trait Alias {
    type Root;
    type Operand;
    type Entity;
    fn may_same_root(&self, a: &Self::Root, b: &Self::Root) -> bool;
    fn may_same_operand(&self, a: &Self::Operand, b: &Self::Operand) -> bool;
    fn may_same_entity(&self, a: &Self::Entity, b: &Self::Entity) -> bool;
    /// 下标 `index` 是否可能不小于 `from`。
    fn may_reach(&self, index: &Self::Operand, from: &Self::Operand) -> bool;
    /// 弹出 `array` 处的数组时，下标 `index` 是否可能是末元素（等于写之前的长度减一）。
    fn may_be_last(
        &self,
        array: &Position<Self::Root, Self::Operand>,
        index: &Self::Operand,
    ) -> bool;
    /// 根是否可能是该实体的组件根；`component` 为空时指任一组件。
    fn may_be_component(
        &self,
        root: &Self::Root,
        entity: &Self::Entity,
        component: Option<&str>,
    ) -> bool;
    /// 根是否可能是某个激活的局部根。
    fn may_be_local(&self, root: &Self::Root) -> bool;
}

/// 路径模式的一步。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Pattern<D> {
    /// 确定的一步；下标和键按可能相同匹配。
    Is(Step<D>),
    /// 任一分支。
    AnyCase,
    /// 任一成员（下标或键）。
    AnyMember,
    /// 下标不小于该操作数的成员。
    From(D),
    /// 写之前的末元素。
    Last,
}

/// 路径模式覆盖的范围。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reach {
    /// 恰是这些位置。
    Exact,
    /// 这些位置及其一切后代。
    Subtree,
    /// 这些位置的一切严格前缀祖先。
    Ancestors,
}

/// 杀死集的一项：写入根下、路径模式所指的位置上的这些事实。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Area<D> {
    pub path: Vec<Pattern<D>>,
    pub reach: Reach,
    pub facts: Facts,
}

/// 一条写的杀死集。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KillSet<R, D, E> {
    /// 全部事实。
    pub everything: bool,
    /// `areas` 相对的根；没有位置写时为空。
    pub root: Option<R>,
    pub areas: Vec<Area<D>>,
    /// 可能同实体（同组件，或任一组件）的安装，及以这些组件为根的全部位置事实。
    pub components: Vec<(E, Option<Id>)>,
    /// 可能同实体的存活。
    pub alive: Vec<E>,
    /// 新出生号可能与任一已计算的实体号相同。
    pub not_alive: bool,
    /// 可能以局部为根的全部位置事实。
    pub locals: bool,
}

/// 一条写：种类与它作用的位置、操作数。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Edit<R, D, E> {
    Nothing,
    Everything,
    /// 整值写入布局为 `layout` 的位置。
    Store {
        at: Position<R, D>,
        layout: Id,
    },
    Push(Position<R, D>),
    Pop(Position<R, D>),
    /// 数组按下标插入或删除。
    Shift(Position<R, D>, D),
    /// 数组排序或清空。
    Reorder(Position<R, D>),
    /// 布局为 `layout` 的表按键写入。
    Put {
        at: Position<R, D>,
        key: D,
        layout: Id,
    },
    Remove(Position<R, D>, D),
    TakeLocal(Position<R, D>),
    /// 装上或卸下组件。
    Install(E, Id),
    Destroy(E),
    Spawn,
    /// 一个激活结束，它的局部根全部移除。按哪个激活不区分：凡可能以局部为根的位置事实都算。
    Leave,
}

impl<R, D> Position<R, D> {
    fn here(&self) -> Vec<Pattern<D>>
    where
        D: Clone,
    {
        self.path.iter().cloned().map(Pattern::Is).collect()
    }
}

impl<D: Clone> Area<D> {
    fn new(path: Vec<Pattern<D>>, reach: Reach, facts: Facts) -> Self {
        Self { path, reach, facts }
    }
}

fn extend<D: Clone>(path: &[Pattern<D>], step: Pattern<D>) -> Vec<Pattern<D>> {
    let mut path = path.to_vec();
    path.push(step);
    path
}

/// 位置自身、后代与前缀祖先的 `Val`，以及位置自身的长度。容器编辑共有的部分。
fn values_and_len<D: Clone>(here: &[Pattern<D>]) -> Vec<Area<D>> {
    vec![
        Area::new(here.to_vec(), Reach::Subtree, Facts::VAL),
        Area::new(here.to_vec(), Reach::Ancestors, Facts::VAL),
        Area::new(here.to_vec(), Reach::Exact, Facts::LEN),
    ]
}

/// K(q, T) 里随布局递归的部分：记录逐字段递归；和型杀分支与一切分支位置；容器杀长度与一切成员位置。
fn renewed<'a, D: Clone>(
    here: Vec<Pattern<D>>,
    layout: &'a str,
    layouts: &'a Names<Layout>,
    out: &mut Vec<Area<D>>,
    records: &mut BTreeSet<&'a str>,
) {
    match &layouts[layout] {
        Layout::Record(fields) => {
            // 直接递归的记录没有有限的值。对这样的手写布局保守覆盖整个子树。
            if !records.insert(layout) {
                out.push(Area::new(here, Reach::Subtree, Facts::ALL));
                return;
            }
            for (field, ty) in fields {
                renewed(
                    extend(&here, Pattern::Is(Step::Field(field.clone()))),
                    ty,
                    layouts,
                    out,
                    records,
                );
            }
            records.remove(layout);
        }
        Layout::Sum(_) => {
            out.push(Area::new(
                extend(&here, Pattern::AnyCase),
                Reach::Subtree,
                Facts::SHAPE,
            ));
            out.push(Area::new(here, Reach::Exact, Facts::TAG));
        }
        Layout::Array(_) | Layout::FixedArray(..) | Layout::Map(_) | Layout::RegistryMap(..) => {
            out.push(Area::new(
                extend(&here, Pattern::AnyMember),
                Reach::Subtree,
                Facts::SHAPE,
            ));
            out.push(Area::new(here, Reach::Exact, Facts::LEN));
        }
        Layout::I32
        | Layout::I64
        | Layout::Entity
        | Layout::Bool
        | Layout::Number(_)
        | Layout::Text
        | Layout::SaveTicket
        | Layout::Snapshot
        | Layout::RegistryId(_) => {}
    }
}

impl<R: Clone, D: Clone, E: Clone> Edit<R, D, E> {
    /// 这条写的杀死集。
    pub fn kills(&self, layouts: &Names<Layout>) -> KillSet<R, D, E> {
        let mut set = KillSet {
            everything: false,
            root: None,
            areas: vec![],
            components: vec![],
            alive: vec![],
            not_alive: false,
            locals: false,
        };
        let mut at = |position: &Position<R, D>, areas: Vec<Area<D>>| {
            set.root = Some(position.root.clone());
            set.areas = areas;
        };
        match self {
            Self::Nothing => {}
            Self::Everything => set.everything = true,
            Self::Store { at: q, layout } => {
                let here = q.here();
                let mut areas = vec![
                    Area::new(here.clone(), Reach::Subtree, Facts::VAL),
                    Area::new(here.clone(), Reach::Ancestors, Facts::VAL),
                ];
                renewed(here, layout, layouts, &mut areas, &mut BTreeSet::new());
                at(q, areas);
            }
            Self::Push(a) => at(a, values_and_len(&a.here())),
            Self::Pop(a) => {
                let here = a.here();
                let mut areas = values_and_len(&here);
                areas.push(Area::new(
                    extend(&here, Pattern::Last),
                    Reach::Subtree,
                    Facts::VALID,
                ));
                at(a, areas);
            }
            Self::Shift(a, index) => {
                let here = a.here();
                let mut areas = values_and_len(&here);
                areas.push(Area::new(
                    extend(&here, Pattern::From(index.clone())),
                    Reach::Subtree,
                    Facts::VALID,
                ));
                at(a, areas);
            }
            Self::Reorder(a) => {
                let here = a.here();
                let mut areas = values_and_len(&here);
                areas.push(Area::new(
                    extend(&here, Pattern::AnyMember),
                    Reach::Subtree,
                    Facts::VALID,
                ));
                at(a, areas);
            }
            Self::Put { at: m, key, layout } => {
                let here = m.here();
                let mut areas = values_and_len(&here);
                let item = match &layouts[layout] {
                    Layout::Map(item) | Layout::RegistryMap(_, item) => item,
                    other => panic!("按键写入的不是表：{other:?}"),
                };
                renewed(
                    extend(&here, Pattern::Is(Step::Key(key.clone()))),
                    item,
                    layouts,
                    &mut areas,
                    &mut BTreeSet::new(),
                );
                at(m, areas);
            }
            Self::Remove(m, key) => {
                let here = m.here();
                let mut areas = values_and_len(&here);
                areas.push(Area::new(
                    extend(&here, Pattern::Is(Step::Key(key.clone()))),
                    Reach::Subtree,
                    Facts::VALID,
                ));
                at(m, areas);
            }
            Self::TakeLocal(local) => {
                at(
                    local,
                    vec![Area::new(local.here(), Reach::Subtree, Facts::ALL)],
                );
            }
            Self::Install(entity, component) => {
                set.components = vec![(entity.clone(), Some(component.clone()))];
            }
            Self::Destroy(entity) => {
                set.components = vec![(entity.clone(), None)];
                set.alive = vec![entity.clone()];
            }
            Self::Spawn => set.not_alive = true,
            Self::Leave => set.locals = true,
        }
        set
    }
}

impl<R: Clone, D: Clone, E> KillSet<R, D, E> {
    /// 这条事实是否被杀。
    pub fn hits<A>(&self, fact: &Fact<R, D, E>, alias: &A) -> bool
    where
        A: Alias<Root = R, Operand = D, Entity = E>,
    {
        if self.everything {
            return true;
        }
        match fact {
            Fact::At(kind, position) => {
                let local = self.root.as_ref().is_some_and(|root| {
                    alias.may_same_root(root, &position.root)
                        && self.areas.iter().any(|area| {
                            area.facts.has(*kind) && self.covers(area, &position.path, alias)
                        })
                });
                local
                    || self.locals && alias.may_be_local(&position.root)
                    || self.components.iter().any(|(entity, component)| {
                        alias.may_be_component(&position.root, entity, component.as_deref())
                    })
            }
            Fact::Installed(entity, component) => self.components.iter().any(|(other, which)| {
                alias.may_same_entity(other, entity)
                    && which.as_ref().is_none_or(|which| which == component)
            }),
            Fact::Alive(entity) => self
                .alive
                .iter()
                .any(|other| alias.may_same_entity(other, entity)),
            Fact::NotAlive(_) => self.not_alive,
        }
    }

    fn covers<A>(&self, area: &Area<D>, path: &[Step<D>], alias: &A) -> bool
    where
        A: Alias<Root = R, Operand = D, Entity = E>,
    {
        let length = area.path.len();
        let (compared, fits) = match area.reach {
            Reach::Exact => (length, path.len() == length),
            Reach::Subtree => (length, path.len() >= length),
            Reach::Ancestors => (path.len(), path.len() < length),
        };
        fits && (0..compared).all(|index| self.matches(area, index, &path[index], alias))
    }

    fn matches<A>(&self, area: &Area<D>, index: usize, step: &Step<D>, alias: &A) -> bool
    where
        A: Alias<Root = R, Operand = D, Entity = E>,
    {
        match (&area.path[index], step) {
            (Pattern::Is(Step::Field(a)), Step::Field(b))
            | (Pattern::Is(Step::Case(a)), Step::Case(b)) => a == b,
            (Pattern::Is(Step::Index(a)), Step::Index(b))
            | (Pattern::Is(Step::Key(a)), Step::Key(b)) => alias.may_same_operand(a, b),
            (Pattern::AnyCase, Step::Case(_)) => true,
            (Pattern::AnyMember, Step::Index(_) | Step::Key(_)) => true,
            (Pattern::From(from), Step::Index(index)) => alias.may_reach(index, from),
            (Pattern::Last, Step::Index(last)) => {
                let array = Position {
                    root: self.root.clone().unwrap(),
                    path: area.path[..index]
                        .iter()
                        .map(|pattern| match pattern {
                            Pattern::Is(step) => step.clone(),
                            _ => unreachable!("末元素的数组路径只含确定的步"),
                        })
                        .collect(),
                };
                alias.may_be_last(&array, last)
            }
            _ => false,
        }
    }
}

impl<R> Edit<R, ValueId, ValueId> {
    /// 优化形一条普通指令的写。`position` 给出位置值的根与投影路径，`layout` 给出位置值所指的布局。
    pub fn of(
        op: &Op,
        position: impl Fn(ValueId) -> Position<R, ValueId>,
        layout: impl Fn(ValueId) -> Id,
    ) -> Self {
        match (effect(op).kills, op) {
            (Kills::None, _) => Self::Nothing,
            (Kills::All, _) => Self::Everything,
            (Kills::Store, Op::Store(place, _)) => Self::Store {
                at: position(*place),
                layout: layout(*place),
            },
            (Kills::Push, Op::Push(array, _)) => Self::Push(position(*array)),
            (Kills::Pop, Op::Pop(array)) => Self::Pop(position(*array)),
            (Kills::InsertErase, Op::Insert(array, index, _) | Op::Erase(array, index)) => {
                Self::Shift(position(*array), *index)
            }
            (Kills::SortClear, Op::Sort(array) | Op::Clear(array)) => {
                Self::Reorder(position(*array))
            }
            (Kills::Put, Op::Put(map, key, _)) => Self::Put {
                at: position(*map),
                key: *key,
                layout: layout(*map),
            },
            (Kills::Remove, Op::Remove(map, key)) => Self::Remove(position(*map), *key),
            (Kills::TakeLocal, Op::TakeLocal(local)) => Self::TakeLocal(position(*local)),
            (
                Kills::AttachDetach,
                Op::Attach(entity, component, _) | Op::Detach(entity, component),
            ) => Self::Install(*entity, component.clone()),
            (Kills::Destroy, Op::Destroy(entity)) => Self::Destroy(*entity),
            (Kills::Spawn, Op::Spawn) => Self::Spawn,
            (Kills::Locals, Op::LeaveInline(_)) => Self::Leave,
            (kills, op) => unreachable!("效果表的杀死规则 {kills:?} 与指令不符：{op:?}"),
        }
    }

    /// 优化形一条终结指令的写：未内联的调用、进入下层、挂起杀死全部，原样终结按包着的操作。
    pub fn of_term(term: &Term) -> Self {
        match term_effect(term).kills {
            Kills::None => Self::Nothing,
            Kills::All => Self::Everything,
            kills => unreachable!("效果表的杀死规则 {kills:?} 与终结指令不符：{term:?}"),
        }
    }
}
