use super::*;
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Layout {
    Unit,
    Word,
    Scalar(Scalar),
    Record(Vec<(Id, Layout)>),
    Sum(Vec<(Id, Layout)>),
    Array(Box<Layout>),
    Map(Box<Layout>),
    OrderedMap(Box<Layout>),
    Set,
    Text,
    Large(Box<Layout>),
    /// 闭包环境数组里的只读记录，取出整个值后按原类型展开。
    #[serde(skip)]
    Captures(BTreeSet<Id>),
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Scalar {
    Bool,
    I8,
    I16,
    I32,
    I64,
    U8,
    U16,
    U32,
    U64,
    Fix,
    F32,
    F64,
    Entity,
    Registry,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AbiShape {
    pub cells: usize,
    pub plan: Plan,
    pub scalar: Option<Scalar>,
}
impl AbiShape {
    pub(crate) fn is_flat(&self) -> bool {
        match &self.plan {
            Plan::Unit | Plan::Word => true,
            Plan::Fields(fields) => fields.values().all(|(_, child)| child.is_flat()),
            _ => false,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub enum Plan {
    Unit,
    Word,
    Fields(BTreeMap<Id, (usize, Rc<AbiShape>)>),
    Arms(BTreeMap<Id, Rc<AbiShape>>),
    Array(Rc<AbiShape>),
    Map(Rc<AbiShape>, bool),
    Set,
    Text,
    Large(Rc<AbiShape>),
    Captures(BTreeSet<Id>),
}
impl Layout {
    pub fn compile(&self) -> Rc<AbiShape> {
        use Layout::*;
        let (cells, plan) = match self {
            Unit => (0, Plan::Unit),
            Word => (1, Plan::Word),
            Scalar(_) => (1, Plan::Word),
            Text => (1, Plan::Text),
            Set => (1, Plan::Set),
            Large(inner) => (1, Plan::Large(inner.compile())),
            Captures(ids) => (1, Plan::Captures(ids.clone())),
            Array(inner) => (1, Plan::Array(inner.compile())),
            Map(inner) | OrderedMap(inner) => {
                (1, Plan::Map(inner.compile(), matches!(self, OrderedMap(_))))
            }
            Record(fields) => {
                let mut size = 0;
                let mut parts = BTreeMap::new();
                for (id, layout) in fields {
                    let shape = layout.compile();
                    let offset = size;
                    size += shape.cells;
                    assert!(parts.insert(*id, (offset, shape)).is_none(), "字段重复");
                }
                (size, Plan::Fields(parts))
            }
            Sum(arms) => {
                let mut size = 0;
                let mut parts = BTreeMap::new();
                for (id, layout) in arms {
                    let shape = layout.compile();
                    size = size.max(shape.cells);
                    assert!(parts.insert(*id, shape).is_none(), "变体重复");
                }
                (1 + size, Plan::Arms(parts))
            }
        };
        Rc::new(AbiShape {
            cells,
            plan,
            scalar: if let Scalar(kind) = self {
                Some(*kind)
            } else {
                None
            },
        })
    }
}
impl AbiShape {
    pub fn field(&self, id: Id) -> (usize, &Rc<AbiShape>) {
        let Plan::Fields(fields) = &self.plan else {
            panic!("不是积类型")
        };
        let (offset, shape) = &fields[&id];
        (*offset, shape)
    }
}
