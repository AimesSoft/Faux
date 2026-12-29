use crate::number::Number;
use crate::{abi::*, ir::*};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

mod snapshot;

type Check<T> = Result<T, String>;

// Assign each local a dense number once per region. Initialization is a
// must fact (intersection), possible aliases are may facts (union). Only
// individual owned roots and their aliases need sparse storage.
#[derive(Clone, Default, PartialEq, Eq)]
struct Slots {
    initialized: Box<[u64]>,
    owned: BTreeSet<usize>,
    borrowed: BTreeMap<usize, BTreeSet<usize>>,
}

impl Slots {
    fn has(&self, i: usize) -> bool {
        self.initialized[i >> 6] & (1u64 << (i & 63)) != 0
    }

    fn define(&mut self, i: usize) {
        self.initialized[i >> 6] |= 1u64 << (i & 63);
        self.owned.remove(&i);
        self.borrowed.remove(&i);
    }

    fn merge(&mut self, other: &Self) {
        for (bits, mask) in self.initialized.iter_mut().zip(&other.initialized) {
            *bits &= mask;
        }
        self.owned.retain(|i| other.owned.contains(i));
        for (&i, roots) in &other.borrowed {
            if self.has(i) {
                self.borrowed.entry(i).or_default().extend(roots);
            }
        }
        self.borrowed.retain(|&i, roots| {
            self.initialized[i >> 6] & (1u64 << (i & 63)) != 0 && !roots.is_empty()
        });
    }

    fn consume(&mut self, i: usize) {
        self.initialized[i >> 6] &= !(1u64 << (i & 63));
        self.owned.remove(&i);
        self.borrowed.retain(|&alias, roots| {
            if roots.contains(&i) {
                self.initialized[alias >> 6] &= !(1u64 << (alias & 63));
                return false;
            }
            true
        });
    }
}

fn require(ok: bool, message: &str) -> Check<()> {
    if ok { Ok(()) } else { Err(message.into()) }
}
pub(crate) fn data(ty: &Ty) -> &str {
    match ty {
        Ty::Value(id) | Ty::Maybe(id) | Ty::Inout(id) | Ty::ReadOnly(id) | Ty::Cursor(id) => id,
        Ty::EntityCursor(_)
        | Ty::QueryCursor(..)
        | Ty::InputCursor(_)
        | Ty::FrozenCursor(_)
        | Ty::ArrayCursor(..) => {
            unreachable!("游标不是数据槽")
        }
    }
}
pub fn fits(value: &Value, ty: &str, layouts: &Names<Layout>) -> bool {
    let Some(layout) = layouts.get(ty) else { return false };
    match layout {
        Layout::I32 => value.as_i64().and_then(|n| i32::try_from(n).ok()).is_some(),
        Layout::I64 => value.as_i64().is_some(),
        Layout::Entity => value.as_u64().is_some(),
        Layout::Number(number) => number.fits(value),
        Layout::Text => value.is_string(),
        Layout::RegistryId(entries) => value
            .as_str()
            .is_some_and(|name| entries.iter().any(|entry| entry == name)),
        Layout::SaveTicket | Layout::Snapshot => false,
        Layout::Bool => value.is_boolean(),
        Layout::Array(ty) => value
            .as_array()
            .is_some_and(|items| items.iter().all(|v| fits(v, ty, layouts))),
        Layout::FixedArray(ty, size) => value.as_array().is_some_and(|items| {
            items.len() == *size && items.iter().all(|v| fits(v, ty, layouts))
        }),
        Layout::Record(fields) => value.as_object().is_some_and(|map| {
            map.len() == fields.len()
                && fields.variants().is_none_or(|tags| {
                    map.get("$tag").and_then(Value::as_u64).is_some_and(|tag| tag < tags.len() as u64)
                })
                && fields
                    .iter()
                    .all(|(k, t)| map.get(k).is_some_and(|v| fits(v, t, layouts)))
        }),
        Layout::Map(key, ty) => value.as_object().is_some_and(|map| map.iter()
            .all(|(name, value)| crate::key::parse(layouts, key, name).is_some() && fits(value, ty, layouts))),
        Layout::Sum(tags) => value.as_object().is_some_and(|map| {
            map.len() == 1
                && map
                    .iter()
                    .all(|(k, v)| tags.get(k).is_some_and(|t| {
                        (closure_environment(layouts, t).is_none()
                            || v.as_array().is_some_and(|items| items.len() == 1))
                            && fits(v, t, layouts)
                    }))
        }),
    }
}

impl Region {
    pub(crate) fn types(&self) -> Names<Ty> {
        self.header
            .slots
            .iter()
            .map(|(k, t)| (k.clone(), t.clone()))
            .chain(self.header.signature.params.clone())
            .collect()
    }
}

pub fn check(program: &Program) -> Check<()> {
    program.check()
}

impl Program {
    pub fn check(&self) -> Check<()> {
        let cfg = &self.config;
        require(!cfg.session.is_empty(), "缺会话身份")?;
        require(
            cfg.layouts.get("i32") == Some(&Layout::I32)
                && cfg.layouts.get("bool") == Some(&Layout::Bool),
            "缺内建布局",
        )?;
        let known = |ty: &Id| require(cfg.layouts.contains_key(ty), "未知布局");
        for layout in cfg.layouts.values() {
            if let Layout::Record(fields) = layout
                && let Some(tags) = fields.variants()
            {
                require(
                    fields.len() == 1 && fields.get("$tag").map(String::as_str) == Some("i32")
                        && tags.len() <= i32::MAX as usize + 1
                        && tags.iter().collect::<BTreeSet<_>>().len() == tags.len(),
                    "无负载枚举的分支表无效",
                )?;
            }
            match layout {
                Layout::Record(_) | Layout::Sum(_) => {
                    for ty in layout.member_types() {
                        known(ty)?
                    }
                }
                Layout::Array(ty) | Layout::FixedArray(ty, _) => known(ty)?,
                Layout::Map(key, ty) => {
                    known(key)?;
                    known(ty)?;
                    require(cfg.keys().sortable(key), "表键的布局没有次序")?;
                }
                Layout::RegistryId(entries) => require(
                    entries.iter().collect::<BTreeSet<_>>().len() == entries.len(),
                    "注册表标识重复",
                )?,
                Layout::Number(number) => require(number.valid(), "数值布局位宽不符")?,
                _ => {}
            }
        }
        for layout in cfg.layouts.values() {
            let ticket = |ty: &Id| cfg.layouts[ty] == Layout::SaveTicket;
            require(
                !match layout {
                    Layout::Record(_) | Layout::Sum(_) => layout.member_types().into_iter().any(ticket),
                    Layout::Array(ty) | Layout::Map(_, ty) | Layout::FixedArray(ty, _) => ticket(ty),
                    _ => false,
                },
                "票据不能放入复合值",
            )?;
        }
        for (ty, order) in &cfg.order {
            require(
                matches!(cfg.layouts.get(ty), Some(Layout::Sum(arms))
                    if order.len() == arms.len() && order.iter().collect::<BTreeSet<_>>() == arms.keys().collect()),
                "分支次序与和型不符",
            )?;
        }
        for (resource, (ty, value)) in &cfg.resources {
            known(ty)?;
            require(
                fits(value, ty, &cfg.layouts),
                &format!("资源初值不合布局：{resource}"),
            )?
        }
        for ty in cfg.components.values() {
            known(ty)?
        }
        let mut installs = BTreeSet::new();
        for (born, key, value) in &cfg.installed {
            require(installs.insert((born, key)), "初始安装重复")?;
            require(
                cfg.components
                    .get(key)
                    .is_some_and(|t| fits(value, t, &cfg.layouts)),
                "组件初值不合布局",
            )?
        }
        for root in Some(&cfg.entry).into_iter().chain(&cfg.before_resume) {
            require(
                self.regions
                    .get(root)
                    .is_some_and(|r| r.header.signature.params.is_empty()),
                "根入口不存在或需要参数",
            )?
        }
        let mut sites = BTreeSet::new();
        for (id, region) in &self.regions {
            let header = &region.header;
            let sig = &header.signature;
            known(&sig.result)?;
            let types = region.types();
            require(
                types.len() == sig.params.len() + header.slots.len(),
                "参数或槽身份重复",
            )?;
            for ty in types.values() {
                match ty {
                    Ty::Cursor(key) => {
                        require(cfg.components.contains_key(key), "游标的组件不存在")?
                    }
                    Ty::EntityCursor(keys) => require(
                        keys.iter().all(|key| cfg.components.contains_key(key)),
                        "查询组件不存在",
                    )?,
                    Ty::QueryCursor(terms, _) => require(
                        terms
                            .iter()
                            .all(|(key, _)| cfg.components.contains_key(key)),
                        "查询组件不存在",
                    )?,
                    Ty::InputCursor(ty) | Ty::FrozenCursor(ty) | Ty::ArrayCursor(ty, _) => {
                        known(ty)?
                    }
                    _ => known(&data(ty).to_owned())?,
                }
            }
            let mut chain = BTreeSet::from([id]);
            let mut lower = &header.lower;
            while let Some(key) = lower {
                require(chain.insert(key), "层链有环")?;
                let next = self.regions.get(key).ok_or("下层不存在")?;
                require(next.header.signature == *sig, "层的签名不相同")?;
                lower = &next.header.lower;
            }
            for step in &region.steps {
                if let Op::Charge(site) = &step.op {
                    require(*site == step.site, "计费位点与操作位点不一致")?;
                }
                for micro in step.micro_ops() {
                    let (site, _) = micro?;
                    require(
                        !site.node.is_empty() && sites.insert(site),
                        "微操作身份缺失或重复",
                    )?
                }
                require(
                    step.failure == step.op.can_fail(),
                    &format!("{} 的失败边不符", step.site),
                )?
            }
            self.check_region(region)
                .map_err(|error| format!("区域 {id}：{error}"))?;
        }
        self.check_snapshots()?;
        if let Some(system) = &cfg.before_resume {
            let mut seen = BTreeSet::new();
            let mut pending = vec![system];
            while let Some(id) = pending.pop() {
                if !seen.insert(id) {
                    continue;
                }
                let region = &self.regions[id];
                for step in &region.steps {
                    match &step.op {
                        Op::Yield => {
                            return Err(format!("帧首系统经 {id} 到达让出点 {}", step.site));
                        }
                        Op::Call(_, callee, _) => pending.push(callee),
                        Op::Next(..) => pending.push(region.header.lower.as_ref().unwrap()),
                        _ => {}
                    }
                }
            }
        }
        Ok(())
    }

    fn check_region(&self, r: &Region) -> Check<()> {
        use Op::*;
        require(!r.steps.is_empty(), "区域没有入口")?;
        let types = r.types();
        let cfg = &self.config;
        // The verifier requires the exact canonical spelling of a target,
        // including its region. Do not parse or normalize incoming jump keys.
        let destinations: BTreeMap<_, _> = r.steps.iter().enumerate()
            .map(|(pc, s)| (s.site.to_string(), pc)).collect();
        let resolve = |name: &str| {
            destinations.get(name).copied().ok_or_else(|| format!("区域内没有目标 {name}"))
        };
        let ids: BTreeMap<_, _> = types.keys().enumerate().map(|(i, k)| (k.as_str(), i)).collect();
        let number = |key: &Id| ids[key.as_str()];
        let mut initial = Slots {
            initialized: vec![0; types.len().div_ceil(64)].into_boxed_slice(),
            ..Slots::default()
        };
        for (name, _) in &r.header.signature.params {
            initial.define(number(name));
        }
        let mut entries = vec![None; r.steps.len()];
        entries[0] = Some(initial);
        let mut work = VecDeque::from([0]);
        let mut graph = vec![vec![]; r.steps.len()];
        while let Some(pc) = work.pop_front() {
            let step = &r.steps[pc];
            let before = entries[pc].as_ref().unwrap();
            let mut after = before.clone();
            let mut successors = vec![];
            let mut fall = true;
            let read = |id: &Id| -> Check<&Ty> {
                require(
                    ids.get(id.as_str()).is_some_and(|&i| before.has(i)),
                    &format!("{} 读取未初始化的槽 {id}", step.site),
                )?;
                types.get(id).ok_or_else(|| format!("未知槽 {id}"))
            };
            let expect = |id: &Id, ty: Ty| {
                require(
                    *read(id)? == ty,
                    &format!("{} 的输入 {id} 类型不符", step.site),
                )
            };
            let mut write = |id: &Id, ty: Ty| {
                require(
                    types.get(id) == Some(&ty),
                    &format!("{} 的输出 {id} 类型不符", step.site),
                )?;
                after.define(number(id));
                Ok::<(), String>(())
            };
            let value = |id: &str| Ty::Value(id.into());
            let int = |id: &Id| expect(id, value("i32"));
            let index_value = |id: &Id| -> Check<()> {
                let Ty::Value(ty) = read(id)? else {
                    return Err("下标需要整数值槽".into());
                };
                require(
                    matches!(Number::of(&cfg.layouts[ty]), Some(Number::Integer { .. })),
                    "下标需要整数布局",
                )
            };
            let place = |id: &Id, writable: bool| -> Check<&str> {
                match read(id)? {
                    Ty::Inout(t) => Ok(t),
                    Ty::ReadOnly(t) if !writable => Ok(t),
                    _ => Err(format!("{} 的位置权限不符", step.site)),
                }
            };
            match &step.op {
                Int(dst, _) => write(dst, value("i32"))?,
                Const(dst, constant) => {
                    // 类型取槽的布局；值必须按布局检查通过（对象内字段顺序不敏感）。
                    let Some(Ty::Value(ty)) = types.get(dst) else {
                        return Err("常量需要值槽".into());
                    };
                    let ty = ty.clone();
                    require(
                        fits(constant, &ty, &cfg.layouts),
                        &format!("{} 的常量值不合布局", step.site),
                    )?;
                    write(dst, value(&ty))?;
                }
                Mark | Charge(_) | ChargeNext => (),
                GuardInout(slots, _) => {
                    for slot in slots {
                        place(slot, true)?;
                    }
                }
                Snapshot(dst) => {
                    let Some(Ty::Value(ty)) = types.get(dst) else {
                        return Err("快照需要值槽".into());
                    };
                    require(cfg.layouts[ty] == Layout::Snapshot, "快照布局不符")?;
                    write(dst, value(ty))?;
                }
                Numeric(dst, op, left, right) => {
                    let Ty::Value(ty) = read(left)? else {
                        return Err("数值运算需要数值槽".into());
                    };
                    let number = Number::of(&cfg.layouts[ty]).ok_or("运算布局不是数值")?;
                    if op.shift() {
                        require(matches!(number, Number::Integer { .. }), "移位需要整数布局")?;
                        index_value(right)?;
                    } else {
                        expect(right, value(ty))?;
                    }
                    write(dst, value(if op.comparison() { "bool" } else { ty }))?;
                }
                Convert(dst, src) => {
                    let (Ty::Value(from), Some(Ty::Value(to))) = (read(src)?, types.get(dst))
                    else {
                        return Err("数值转换需要数值槽".into());
                    };
                    require(
                        [from, to]
                            .into_iter()
                            .all(|ty| Number::of(&cfg.layouts[ty]).is_some()),
                        "转换布局不是数值",
                    )?;
                    write(dst, value(to))?;
                }
                Builtin(dst, builtin, args, _) => {
                    use crate::ir::Builtin::*;
                    let optional = |dst: &Id, elem: &Id| -> Check<Ty> {
                        let Some(Ty::Value(result)) = types.get(dst) else {
                            return Err("可选结果需要值槽".into());
                        };
                        require(
                            cfg.layouts[result]
                                == Layout::Sum(Names::from([
                                    ("some".into(), elem.clone()),
                                    ("none".into(), "unit".into()),
                                ])),
                            "可选结果布局不符",
                        )?;
                        Ok(value(result))
                    };
                    let kind = |src: &Id, layout: Layout| -> Check<()> {
                        let Ty::Value(ty) = read(src)? else {
                            return Err("外壳参数不是值槽".into());
                        };
                        require(cfg.layouts[ty] == layout, "外壳参数布局不符")
                    };
                    let color = |ty: &str| -> Check<()> {
                        let fields = Fields::from_iter(
                            ["0", "1", "2"].map(|field| (field.into(), "f64".into())),
                        );
                        require(
                            cfg.layouts[ty] == Layout::Record(fields)
                                && cfg.layouts.get("f64") == Some(&Layout::Number(Number::F64)),
                            "颜色布局不符",
                        )
                    };
                    let result = match (builtin, args.as_slice()) {
                        (ColorRgb | ColorMix, [first, second, third]) => {
                            let Some(Ty::Value(ty)) = types.get(dst) else {
                                return Err("颜色需要值槽".into());
                            };
                            color(ty)?;
                            let float = Layout::Number(Number::F32);
                            kind(third, float.clone())?;
                            if *builtin == ColorRgb {
                                kind(first, float.clone())?;
                                kind(second, float)?;
                            } else {
                                expect(first, value(ty))?;
                                expect(second, value(ty))?;
                            }
                            value(ty)
                        }
                        (FillCell, [label, index, source]) => {
                            kind(label, Layout::Text)?;
                            kind(
                                index,
                                Layout::Number(Number::integer(
                                    32,
                                    false,
                                    crate::number::Overflow::Check,
                                )),
                            )?;
                            let Ty::Value(ty) = read(source)? else {
                                return Err("填色需要颜色值槽".into());
                            };
                            color(ty)?;
                            require(
                                cfg.layouts.get("unit") == Some(&Layout::Record(Fields::new())),
                                "缺空布局",
                            )?;
                            value("unit")
                        }
                        (PanelText, [panel, text]) => {
                            kind(panel, Layout::Text)?;
                            kind(text, Layout::Text)?;
                            require(
                                cfg.layouts.get("unit") == Some(&Layout::Record(Fields::new())),
                                "缺空布局",
                            )?;
                            value("unit")
                        }
                        (Abs | Floor | SinTurns | CosTurns, [src]) => {
                            let Ty::Value(ty) = read(src)? else {
                                return Err("内建函数需要数值".into());
                            };
                            let number =
                                Number::of(&cfg.layouts[ty]).ok_or("内建函数需要数值布局")?;
                            require(
                                *builtin == Abs || number == Number::Fix,
                                "内建函数需要定点布局",
                            )?;
                            value(ty)
                        }
                        (Min | Max, [left, right]) | (Clamp, [left, right, _]) => {
                            let Ty::Value(ty) = read(left)? else {
                                return Err("比较内建需要值槽".into());
                            };
                            require(
                                Number::of(&cfg.layouts[ty]).is_some(),
                                "比较内建需要数值布局",
                            )?;
                            expect(right, value(ty))?;
                            if let Clamp = builtin {
                                expect(&args[2], value(ty))?;
                            }
                            value(ty)
                        }
                        (Format, [src, digits]) => {
                            let Ty::Value(ty) = read(src)? else {
                                return Err("格式化需要值槽".into());
                            };
                            require(
                                Number::of(&cfg.layouts[ty]).is_some()
                                    || matches!(cfg.layouts[ty], Layout::Text | Layout::Bool),
                                "格式化需要数值、文本或布尔布局",
                            )?;
                            int(digits)?;
                            require(cfg.layouts.get("text") == Some(&Layout::Text), "缺文本布局")?;
                            value("text")
                        }
                        (TextLength, [src]) => {
                            kind(src, Layout::Text)?;
                            value("i32")
                        }
                        (TextTake | TextDrop, [src, count]) => {
                            kind(src, Layout::Text)?;
                            int(count)?;
                            value("text")
                        }
                        (TextContains, [src, part]) => {
                            kind(src, Layout::Text)?;
                            kind(part, Layout::Text)?;
                            value("bool")
                        }
                        (TextConcat, [left, right]) => {
                            kind(left, Layout::Text)?;
                            kind(right, Layout::Text)?;
                            value("text")
                        }
                        (BitAnd | BitOr | BitXor, [left, right]) => {
                            let Ty::Value(ty) = read(left)? else {
                                return Err("位运算需要值槽".into());
                            };
                            require(
                                matches!(Number::of(&cfg.layouts[ty]), Some(Number::Integer { .. })),
                                "位运算需要整数布局",
                            )?;
                            expect(right, value(ty))?;
                            value(ty)
                        }
                        (FixBits | FixFromBits, [src]) => {
                            let bits = Number::integer(64, true, crate::number::Overflow::Check);
                            let (from, to) = if *builtin == FixBits { (Number::Fix, bits) } else { (bits, Number::Fix) };
                            let (Ty::Value(input), Some(Ty::Value(ty))) = (read(src)?, types.get(dst)) else {
                                return Err("定点位转换需要值槽".into());
                            };
                            require(
                                Number::of(&cfg.layouts[input]) == Some(from) && Number::of(&cfg.layouts[ty]) == Some(to),
                                "定点位转换布局不符",
                            )?;
                            value(ty)
                        }
                        (TextCodes, [src]) => {
                            kind(src, Layout::Text)?;
                            let Some(Ty::Value(ty)) = types.get(dst) else {
                                return Err("码点数组需要值槽".into());
                            };
                            require(
                                matches!(&cfg.layouts[ty], Layout::Array(item) if cfg.layouts[item] == Layout::I32),
                                "码点数组布局不符",
                            )?;
                            value(ty)
                        }
                        (TextFromCodes, [src]) => {
                            let Ty::Value(ty) = read(src)? else {
                                return Err("码点数组需要值槽".into());
                            };
                            require(
                                matches!(&cfg.layouts[ty], Layout::Array(item) if cfg.layouts[item] == Layout::I32)
                                    && cfg.layouts.get("text") == Some(&Layout::Text),
                                "码点数组布局不符",
                            )?;
                            value("text")
                        }
                        (EntryName, [src]) => {
                            let Ty::Value(ty) = read(src)? else {
                                return Err("条目名称需要标识值槽".into());
                            };
                            require(
                                matches!(cfg.layouts[ty], Layout::RegistryId(_))
                                    && cfg.layouts.get("text") == Some(&Layout::Text),
                                "条目名称布局不符",
                            )?;
                            value("text")
                        }
                        (ArrayLength | ArrayFirst | ArrayClear, [array])
                        | (ArrayContains, [array, _]) => {
                            let Layout::Array(elem) =
                                &cfg.layouts[place(array, *builtin == ArrayClear)?]
                            else {
                                return Err("内建函数需要数组位置".into());
                            };
                            match builtin {
                                ArrayLength => value("i32"),
                                ArrayFirst => optional(dst, elem)?,
                                ArrayContains => {
                                    expect(&args[1], value(elem))?;
                                    value("bool")
                                }
                                ArrayClear => {
                                    require(
                                        cfg.layouts.get("unit")
                                            == Some(&Layout::Record(Fields::new())),
                                        "缺空布局",
                                    )?;
                                    value("unit")
                                }
                                _ => unreachable!(),
                            }
                        }
                        (ArrayPush, [array, src]) => {
                            let Layout::Array(elem) = &cfg.layouts[place(array, true)?] else {
                                return Err("追加需要数组".into());
                            };
                            expect(src, value(elem))?;
                            require(
                                cfg.layouts.get("unit") == Some(&Layout::Record(Fields::new())),
                                "缺空布局",
                            )?;
                            value("unit")
                        }
                        (ArrayPop, [array]) => {
                            let Layout::Array(elem) = &cfg.layouts[place(array, true)?] else {
                                return Err("弹出需要数组".into());
                            };
                            optional(dst, elem)?
                        }
                        (MapRemove, [map, key]) => {
                            let Layout::Map(key_ty, elem) = &cfg.layouts[place(map, true)?] else {
                                return Err("移除需要表".into());
                            };
                            expect(key, value(key_ty))?;
                            optional(dst, elem)?
                        }
                        (MapLength, [map]) => {
                            require(
                                matches!(&cfg.layouts[place(map, false)?], Layout::Map(..)),
                                "长度需要表",
                            )?;
                            value("i32")
                        }
                        (MapKeys, [map]) => {
                            let Layout::Map(key, _) = &cfg.layouts[place(map, false)?] else {
                                return Err("列键需要表".into());
                            };
                            let Some(Ty::Value(array)) = types.get(dst) else {
                                return Err("列键需要值槽".into());
                            };
                            require(cfg.layouts[array] == Layout::Array(key.clone()), "列键的数组布局不符")?;
                            value(array)
                        }
                        (Print, [line]) => {
                            let Ty::Value(text) = read(line)? else {
                                return Err("打印需要文本值".into());
                            };
                            require(cfg.layouts[text] == Layout::Text, "打印需要文本布局")?;
                            require(
                                cfg.layouts.get("unit") == Some(&Layout::Record(Fields::new())),
                                "缺空布局",
                            )?;
                            value("unit")
                        }
                        (SaveSlot | IssueTicket, [src]) => {
                            kind(src, Layout::Text)?;
                            let Some(Ty::Value(ty)) = types.get(dst) else {
                                return Err("外壳返回需要值槽".into());
                            };
                            require(
                                cfg.layouts[ty]
                                    == if *builtin == IssueTicket {
                                        Layout::SaveTicket
                                    } else {
                                        Layout::Text
                                    },
                                "外壳返回布局不符",
                            )?;
                            value(ty)
                        }
                        (WriteSave, [ticket, slot, state]) => {
                            kind(ticket, Layout::SaveTicket)?;
                            kind(slot, Layout::Text)?;
                            kind(state, Layout::Snapshot)?;
                            require(
                                cfg.layouts.get("unit") == Some(&Layout::Record(Fields::new())),
                                "缺空布局",
                            )?;
                            value("unit")
                        }
                        _ => return Err("内建函数参数数量不符".into()),
                    };
                    write(dst, result)?;
                    if *builtin == WriteSave {
                        after.consume(number(&args[0]));
                    }
                }
                ExternCall(dst, name, args, _) => {
                    require(!name.is_empty(), "外部函数名不能为空")?;
                    for arg in args {
                        let Ty::Value(ty) = read(arg)? else {
                            return Err("外部函数参数需要值槽".into());
                        };
                        require(
                            cfg.layouts[ty] != Layout::SaveTicket,
                            "外部函数参数不能复制票据",
                        )?;
                    }
                    let Some(Ty::Value(ty)) = types.get(dst) else {
                        return Err("外部函数返回需要值槽".into());
                    };
                    write(dst, value(ty))?;
                }
                Spawn(dst) => {
                    require(
                        cfg.layouts.get("entity") == Some(&Layout::Entity),
                        "缺实体布局",
                    )?;
                    write(dst, value("entity"))?;
                }
                Destroy(src) => expect(src, value("entity"))?,
                Attach(entity, component, src) => {
                    expect(entity, value("entity"))?;
                    expect(
                        src,
                        value(cfg.components.get(component).ok_or("组件不存在")?),
                    )?;
                }
                DetachEntity(entity, component) => {
                    expect(entity, value("entity"))?;
                    require(cfg.components.contains_key(component), "组件不存在")?;
                }
                EntityComponent(dst, entity, component, writable)
                | ProbeComponentPlace(dst, entity, component, writable, _) => {
                    expect(entity, value("entity"))?;
                    let layout = cfg.components.get(component).ok_or("组件不存在")?.clone();
                    if let ProbeComponentPlace(_, _, _, _, end) = &step.op {
                        successors.push((resolve(end)?, before.clone()));
                    }
                    write(
                        dst,
                        if *writable {
                            Ty::Inout(layout)
                        } else {
                            Ty::ReadOnly(layout)
                        },
                    )?;
                }
                ProbeComponent(dst, entity, component) => {
                    expect(entity, value("entity"))?;
                    let ty = cfg.components.get(component).ok_or("组件不存在")?;
                    let Some(Ty::Value(optional)) = types.get(dst) else {
                        return Err("组件探测需要值槽".into());
                    };
                    require(
                        cfg.layouts.get(optional)
                            == Some(&Layout::Sum(Names::from([
                                ("some".into(), ty.clone()),
                                ("none".into(), "unit".into()),
                            ])))
                            && cfg.layouts.get("unit") == Some(&Layout::Record(Fields::new())),
                        "组件探测可选布局不符",
                    )?;
                    write(dst, value(optional))?;
                }
                OpenEntities(cursor, keys) => write(cursor, Ty::EntityCursor(keys.clone()))?,
                OpenQuery(cursor, terms, pairs) => {
                    write(cursor, Ty::QueryCursor(terms.clone(), *pairs))?
                }
                OpenInputs(cursor, layout) => write(cursor, Ty::InputCursor(layout.clone()))?,
                OpenFrozen(cursor, layout, rows) => {
                    require(cfg.layouts.contains_key(layout), "冻结游标行布局不存在")?;
                    require(
                        rows.iter().all(|row| fits(row, layout, &cfg.layouts)),
                        "冻结游标行不合布局",
                    )?;
                    write(cursor, Ty::FrozenCursor(layout.clone()))?;
                }
                OpenArray(dst, src, writable) => {
                    let element = match &cfg.layouts[place(src, *writable)?] {
                        Layout::Array(element) | Layout::FixedArray(element, _) => element,
                        _ => return Err("数组游标需要数组位置".into()),
                    };
                    write(dst, Ty::ArrayCursor(element.clone(), *writable))?;
                }
                AdvanceArray(cursor, dst, end) => {
                    let Ty::ArrayCursor(element, writable) = read(cursor)? else {
                        return Err("取数组项需要数组游标".into());
                    };
                    successors.push((resolve(end)?, before.clone()));
                    write(
                        dst,
                        if *writable {
                            Ty::Inout(element.clone())
                        } else {
                            Ty::ReadOnly(element.clone())
                        },
                    )?;
                }
                BorrowRead(dst, src) => {
                    let layout = place(src, false)?;
                    require(cfg.layouts[layout] != Layout::SaveTicket, "票据不可重借用")?;
                    write(dst, Ty::ReadOnly(layout.into()))?;
                }
                IntegerRepr(dst, src) => {
                    let from = place(src, false)?;
                    let Some(Ty::ReadOnly(to)) = types.get(dst) else {
                        return Err("整数表示需要只读位置".into());
                    };
                    let Some(Number::Integer {
                        bits,
                        signed,
                        overflow,
                    }) = Number::of(&cfg.layouts[from])
                    else {
                        return Err("整数表示需要整数位置".into());
                    };
                    use crate::number::Overflow;
                    require(
                        overflow != Overflow::Check
                            && Number::of(&cfg.layouts[to])
                                == Some(Number::integer(bits, signed, Overflow::Check)),
                        "整数表示布局不符",
                    )?;
                    write(dst, Ty::ReadOnly(to.clone()))?;
                }
                RegistryLookup(dst, key, rows) => {
                    let (Ty::Value(key_ty), Some(Ty::Value(result))) = (read(key)?, types.get(dst))
                    else {
                        return Err("注册表查找需要值槽".into());
                    };
                    let Layout::RegistryId(entries) = &cfg.layouts[key_ty] else {
                        return Err("注册表查找需要标识布局".into());
                    };
                    require(
                        rows.len() == entries.len()
                            && entries.iter().all(|entry| {
                                rows.get(entry)
                                    .is_some_and(|row| fits(row, result, &cfg.layouts))
                            }),
                        "冻结表不合布局",
                    )?;
                    write(dst, value(result))?;
                }
                AdvanceInput(cursor, dst, end) | AdvanceFrozen(cursor, dst, end) => {
                    let layout = match (&step.op, read(cursor)?) {
                        (AdvanceInput(..), Ty::InputCursor(layout))
                        | (AdvanceFrozen(..), Ty::FrozenCursor(layout)) => layout,
                        _ => return Err("取行操作与游标不符".into()),
                    };
                    if let Some(dst) = dst {
                        write(dst, Ty::Value(layout.clone()))?;
                    }
                    successors.push((resolve(end)?, before.clone()));
                }
                AdvanceQuery(cursor, bindings, end) => {
                    let Ty::QueryCursor(terms, pairs) = read(cursor)? else {
                        return Err("取行需要查询游标".into());
                    };
                    let mut row = vec![value("entity")];
                    for (key, access) in terms {
                        let component = &cfg.components[key];
                        row.push(match access {
                            QueryAccess::Read => Ty::ReadOnly(component.clone()),
                            QueryAccess::Write => Ty::Inout(component.clone()),
                            QueryAccess::Optional => {
                                let optional = format!("optional<{component}>");
                                require(
                                    cfg.layouts.get(&optional)
                                        == Some(&Layout::Sum(Names::from([
                                            ("some".into(), component.clone()),
                                            ("none".into(), "unit".into()),
                                        ]))),
                                    "查询可选项布局不符",
                                )?;
                                value(&optional)
                            }
                            QueryAccess::Without => continue,
                        });
                    }
                    if *pairs {
                        row.extend(row.clone());
                    }
                    require(row.len() == bindings.len(), "查询行宽度不符")?;
                    for (binding, kind) in bindings.iter().zip(row) {
                        if let Some(binding) = binding {
                            write(binding, kind)?;
                        }
                    }
                    successors.push((resolve(end)?, before.clone()));
                }
                AdvanceEntity(dst, cursor) => {
                    require(
                        matches!(read(cursor)?, Ty::EntityCursor(_)),
                        "取行需要实体游标",
                    )?;
                    require(
                        matches!(cfg.layouts.get("optional<entity>"), Some(Layout::Sum(cases)) if cases.len() == 2 && cases.get("some").map(String::as_str)==Some("entity") && cases.get("none").and_then(|layout| cfg.layouts.get(layout)) == Some(&Layout::Record(Fields::new()))),
                        "缺实体可选布局",
                    )?;
                    write(dst, value("optional<entity>"))?;
                }
                ProbeIndex(dst, base, index) => {
                    let element = match &cfg.layouts[place(base, false)?] {
                        Layout::Array(element) | Layout::FixedArray(element, _) => {
                            index_value(index)?;
                            element
                        }
                        Layout::Map(key, element) => {
                            expect(index, value(key))?;
                            element
                        }
                        _ => return Err("探测下标需要数组或表".into()),
                    };
                    let Ty::Value(optional) = types.get(dst).ok_or("探测缺输出槽")? else {
                        return Err("探测需要可选值输出".into());
                    };
                    require(
                        matches!(cfg.layouts.get(optional), Some(Layout::Sum(cases)) if cases.len() == 2 && cases.get("some") == Some(element) && cases.get("none").and_then(|layout| cfg.layouts.get(layout)) == Some(&Layout::Record(Fields::new()))),
                        "探测可选值布局不符",
                    )?;
                    write(dst, value(optional))?;
                }
                Start(target, args) | Schedule(target, args, _) => {
                    let params = &self
                        .regions
                        .get(target)
                        .ok_or("排队入口不存在")?
                        .header
                        .signature
                        .params;
                    require(args.len() == params.len(), "排队需要完整参数")?;
                    for (param, ty) in params {
                        require(matches!(ty, Ty::Value(_)), "排队只能保存值参数")?;
                        require(
                            cfg.layouts[data(ty)] != Layout::SaveTicket,
                            "排队不能复制票据",
                        )?;
                        expect(args.get(param).ok_or("排队缺参数")?, ty.clone())?;
                    }
                    if let Schedule(_, _, delay) = &step.op {
                        int(delay)?;
                    }
                }
                Emit(layout, src) => {
                    require(
                        matches!(cfg.layouts.get(layout), Some(Layout::Record(_))),
                        "事件需要记录布局",
                    )?;
                    expect(src, value(layout))?;
                }
                Events(dst, layout) => {
                    require(
                        matches!(cfg.layouts.get(layout), Some(Layout::Record(_))),
                        "事件需要记录布局",
                    )?;
                    let Ty::Value(array) = types.get(dst).ok_or("事件序列缺输出槽")? else {
                        return Err("事件序列必须是值".into());
                    };
                    require(
                        cfg.layouts.get(array) == Some(&Layout::Array(layout.clone())),
                        "事件序列元素类型不符",
                    )?;
                    write(dst, value(array))?;
                }
                Arithmetic32(dst, _, left, right) => {
                    int(left)?;
                    int(right)?;
                    write(dst, value("i32"))?;
                }
                Equal(dst, left, right, _) => {
                    let Ty::Value(layout) = read(left)? else {
                        return Err("比较需要值".into());
                    };
                    expect(right, value(layout))?;
                    write(dst, value("bool"))?;
                }
                Add64(dst, left, right) => {
                    expect(left, value("i64"))?;
                    expect(right, value("i64"))?;
                    require(cfg.layouts.get("i64") == Some(&Layout::I64), "缺 i64 布局")?;
                    write(dst, value("i64"))?
                }
                Adjust {
                    dst,
                    src,
                    delta,
                    scale,
                    floor,
                    cap,
                    conditional,
                } => {
                    let Ty::Value(layout) = read(src)? else {
                        return Err("调整需要数值".into());
                    };
                    let number = Number::of(&cfg.layouts[layout]).ok_or("调整布局不是数值")?;
                    for (flag, term) in conditional {
                        expect(flag, value("bool"))?;
                        require(term.parse(number).is_some(), "条件调整系数与数值布局不符")?;
                    }
                    for coefficient in [delta, scale].into_iter().chain(floor).chain(cap) {
                        require(
                            if matches!(number, Number::Integer { .. }) { coefficient.parse::<num_bigint::BigInt>().is_ok() }
                            else { coefficient.parse::<crate::number::Coefficient>().is_ok() },
                            "调整系数与数值布局不符",
                        )?;
                    }
                    write(dst, value(layout))?
                }
                Add(dst, left, right) | Less(dst, left, right) => {
                    int(left)?;
                    int(right)?;
                    write(
                        dst,
                        value(if matches!(step.op, Add(..)) {
                            "i32"
                        } else {
                            "bool"
                        }),
                    )?
                }
                Copy(dst, src) => {
                    let ty = read(src)?;
                    require(
                        !matches!(
                            ty,
                            Ty::Cursor(_)
                                | Ty::EntityCursor(_)
                                | Ty::QueryCursor(..)
                                | Ty::InputCursor(_)
                                | Ty::FrozenCursor(_)
                                | Ty::ArrayCursor(..)
                        ),
                        "游标不可复制",
                    )?;
                    require(cfg.layouts[data(ty)] != Layout::SaveTicket, "票据不可复制")?;
                    write(dst, ty.clone())?
                }
                PackRecord(dst, fields) => {
                    let Some(Ty::Value(ty)) = types.get(dst) else {
                        return Err("记录构造需要值槽".into());
                    };
                    let Layout::Record(shape) = &cfg.layouts[ty] else {
                        return Err("记录构造布局不符".into());
                    };
                    require(
                        shape.len() == fields.len() && shape.keys().all(|key| fields.contains_key(key)),
                        "记录构造字段不符",
                    )?;
                    for (key, slot) in fields {
                        expect(slot, value(&shape[key]))?;
                    }
                    write(dst, value(ty))?;
                }
                IsCase(dst, src, tag) => {
                    let Ty::Value(ty) = read(src)? else {
                        return Err("标签检查需要值槽".into());
                    };
                    require(
                        matches!(&cfg.layouts[ty], Layout::Sum(tags) if tags.contains_key(tag)),
                        "标签检查与布局不符",
                    )?;
                    write(dst, value("bool"))?;
                }
                PackSum(dst, tag, src) => {
                    let Some(Ty::Value(ty)) = types.get(dst) else {
                        return Err("变体构造需要值槽".into());
                    };
                    let Layout::Sum(tags) = &cfg.layouts[ty] else {
                        return Err("变体构造布局不符".into());
                    };
                    expect(src, value(tags.get(tag).ok_or("变体标签不存在")?))?;
                    write(dst, value(ty))?;
                }
                Local(dst, src) | ReadOnlyLocal(dst, src) => {
                    let Ty::Value(t) = read(src)? else {
                        return Err("局部槽需要值".into());
                    };
                    let ticket = cfg.layouts[t] == Layout::SaveTicket;
                    require(!ticket || matches!(step.op, Local(..)), "票据需要拥有槽")?;
                    write(
                        dst,
                        if matches!(step.op, Local(..)) {
                            Ty::Inout(t.clone())
                        } else {
                            Ty::ReadOnly(t.clone())
                        },
                    )?;
                    if ticket {
                        after.consume(number(src));
                    }
                }
                TakeLocal(dst, src) => {
                    let layout = place(src, true)?;
                    require(
                        before.owned.contains(&number(src)),
                        "只能消耗整个局部槽",
                    )?;
                    write(dst, value(layout))?;
                    after.consume(number(src));
                }
                Resource(dst, key) => write(
                    dst,
                    Ty::Inout(cfg.resources.get(key).ok_or("未知资源")?.0.clone()),
                )?,
                Component(dst, _, key) => write(
                    dst,
                    Ty::Inout(cfg.components.get(key).ok_or("未知组件")?.clone()),
                )?,
                Field(dst, src, arg)
                | Case(dst, src, arg)
                | Index(dst, src, arg)
                | Key(dst, src, arg)
                | KeyPlace(dst, src, arg) => {
                    let base = place(src, false)?;
                    let t = match (&step.op, &cfg.layouts[base]) {
                        (Field(..), Layout::Record(fields)) => fields.get(arg).ok_or("未知字段或分支")?,
                        (Case(..), Layout::Sum(arms)) => arms.get(arg).ok_or("未知字段或分支")?,
                        (Index(..), Layout::Array(t) | Layout::FixedArray(t, _)) => {
                            index_value(arg)?;
                            t
                        }
                        (Key(..) | KeyPlace(..), Layout::Map(key, ty)) => {
                            expect(arg, value(key))?;
                            ty
                        }
                        _ => return Err("投影与布局不符".into()),
                    };
                    write(
                        dst,
                        if matches!(read(src)?, Ty::Inout(_)) {
                            Ty::Inout(t.clone())
                        } else {
                            Ty::ReadOnly(t.clone())
                        },
                    )?
                }
                ProbePlace(dst, src, projection, end) => {
                    let base = place(src, false)?;
                    let layout = match (projection, &cfg.layouts[base]) {
                        (PlaceProjection::Identity, _) => base,
                        (PlaceProjection::Field(name), Layout::Record(fields)) => {
                            fields.get(name).ok_or("未知字段或分支")?
                        }
                        (PlaceProjection::Case(name), Layout::Sum(arms)) => {
                            arms.get(name).ok_or("未知字段或分支")?
                        }
                        (PlaceProjection::Index(index), Layout::Array(item) | Layout::FixedArray(item, _)) => {
                            index_value(index)?;
                            item
                        }
                        (PlaceProjection::Key(index), Layout::Map(key, item)) => {
                            expect(index, value(key))?;
                            item
                        }
                        _ => return Err("探测投影与布局不符".into()),
                    };
                    let kind = match types.get(dst) {
                        Some(Ty::ReadOnly(to)) if to == layout => Ty::ReadOnly(to.clone()),
                        Some(Ty::Inout(to)) if to == layout && matches!(read(src)?, Ty::Inout(_)) => Ty::Inout(to.clone()),
                        _ => return Err("探测位置的布局或权限不符".into()),
                    };
                    successors.push((resolve(end)?, before.clone()));
                    write(dst, kind)?;
                }
                Read(dst, src) | TryRead(dst, src) => {
                    let layout = place(src, false)?;
                    require(
                        cfg.layouts[layout] != Layout::SaveTicket,
                        "票据不可读出，只能消耗",
                    )?;
                    write(
                        dst,
                        if matches!(step.op, Read(..)) {
                            value(layout)
                        } else {
                            Ty::Maybe(layout.into())
                        },
                    )?;
                }
                Write(dst, src) => {
                    let layout = place(dst, true)?;
                    require(
                        cfg.layouts[layout] != Layout::SaveTicket,
                        "票据不可写入已有位置",
                    )?;
                    expect(src, value(layout))?;
                }
                Put(dst, key, src) | Insert(dst, key, src) => {
                    let layout = &cfg.layouts[place(dst, true)?];
                    let ty = match (&step.op, layout) {
                        (Insert(..), Layout::Array(t)) => {
                            int(key)?;
                            t
                        }
                        (Put(..), Layout::Map(key_ty, ty)) => {
                            expect(key, value(key_ty))?;
                            ty
                        }
                        _ => return Err("编辑的容器类型不符".into()),
                    };
                    expect(src, value(ty))?
                }
                Erase(dst, key) | Remove(dst, key) => {
                    match (&step.op, &cfg.layouts[place(dst, true)?]) {
                        (Erase(..), Layout::Array(_)) => int(key)?,
                        (Remove(..), Layout::Map(key_ty, _)) => expect(key, value(key_ty))?,
                        _ => return Err("删除的容器类型不符".into()),
                    }
                }
                Clear(dst) | Sort(dst) => require(
                    matches!(&cfg.layouts[place(dst,true)?],Layout::Array(t) if matches!(step.op,Clear(..))||t=="i32"),
                    "重排的容器类型不符",
                )?,
                Install(_, key, src) => {
                    expect(src, value(cfg.components.get(key).ok_or("未知组件")?))?
                }
                Detach(_, key) => require(cfg.components.contains_key(key), "未知组件")?,
                Open(dst, key) => {
                    require(cfg.components.contains_key(key), "未知查询组件")?;
                    write(dst, Ty::Cursor(key.clone()))?
                }
                Row(dst, cursor, end) => {
                    let Ty::Cursor(key) = read(cursor)? else {
                        return Err("取行需要游标".into());
                    };
                    write(dst, Ty::Inout(cfg.components[key].clone()))?;
                    successors.push((resolve(end)?, before.clone()))
                }
                Call(dst, _, args) | Next(dst, args) => {
                    let target = match &step.op {
                        Call(_, key, _) => key,
                        Next(..) => r.header.lower.as_ref().ok_or("没有下层")?,
                        _ => unreachable!(),
                    };
                    let sig = &self
                        .regions
                        .get(target)
                        .ok_or("调用目标不存在")?
                        .header
                        .signature;
                    require(
                        !matches!(step.op, Call(..)) || args.len() == sig.params.len(),
                        "调用缺完整实参",
                    )?;
                    let mut tickets = BTreeSet::new();
                    for (param, ty) in &sig.params {
                        if matches!(ty, Ty::Value(layout) if cfg.layouts[layout] == Layout::SaveTicket)
                        {
                            let src = args.get(param).ok_or("下一层必须显式转交票据")?;
                            require(tickets.insert(src), "同一票据不可转交两次")?;
                        }
                    }
                    for (key, src) in args {
                        let (_, ty) = sig
                            .params
                            .iter()
                            .find(|(k, _)| k == key)
                            .ok_or("替换了未知参数")?;
                        if !matches!((read(src)?, ty), (Ty::Inout(from), Ty::ReadOnly(to)) if from == to)
                        {
                            expect(src, ty.clone())?;
                        }
                    }
                    write(dst, value(&sig.result))?;
                    for src in tickets {
                        if src != dst {
                            after.consume(number(src));
                        }
                    }
                }
                Yield => {}
                Todo => fall = false,
                Return(src) => {
                    expect(src, value(&r.header.signature.result))?;
                    fall = false
                }
                Jump(key) | Back(key) => {
                    successors.push((resolve(key)?, before.clone()));
                    fall = false
                }
                Branch(test, yes, no) => {
                    expect(test, value("bool"))?;
                    for key in [yes, no] {
                        successors.push((resolve(key)?, before.clone()))
                    }
                    fall = false
                }
            }
            match &step.op {
                Local(dst, _) => {
                    let dst = number(dst);
                    after.borrowed.retain(|_, roots| {
                        roots.remove(&dst);
                        !roots.is_empty()
                    });
                    after.owned.insert(dst);
                    after.borrowed.insert(dst, BTreeSet::from([dst]));
                }
                BorrowRead(dst, src) | IntegerRepr(dst, src) | Copy(dst, src)
                | Field(dst, src, _) | Case(dst, src, _) | Index(dst, src, _) | Key(dst, src, _) | KeyPlace(dst, src, _)
                | ProbePlace(dst, src, ..) | OpenArray(dst, src, _) | AdvanceArray(src, dst, _) => {
                    if let Some(roots) = before.borrowed.get(&number(src)) {
                        after.borrowed.insert(number(dst), roots.clone());
                    }
                }
                _ => {}
            }
            if fall {
                require(pc + 1 < r.steps.len(), "成功边越过区域末尾")?;
                successors.push((pc + 1, after))
            }
            graph[pc] = successors.iter().map(|(target, _)| *target).collect();
            for (target, mut merged) in successors {
                if let Some(old) = &entries[target] {
                    merged.merge(old);
                }
                if entries[target].as_ref() != Some(&merged) {
                    entries[target] = Some(merged);
                    work.push_back(target)
                }
            }
        }
        if let Some(index) = entries.iter().position(Option::is_none) {
            return Err(format!("{} 存在不可达指令", r.steps[index].site));
        }
        for (source, step) in r.steps.iter().enumerate() {
            if let Back(header) = &step.op {
                let header = resolve(header)?;
                let mut seen = BTreeSet::from([header]);
                let mut pending = vec![0];
                while let Some(block) = pending.pop() {
                    if seen.insert(block) {
                        require(block != source, "收费边不是回到支配它的循环头")?;
                        pending.extend(&graph[block]);
                    }
                }
            }
        }
        for (step, edges) in r.steps.iter().zip(&mut graph) {
            if matches!(step.op, Back(_)) {
                edges.clear();
            }
        }
        let mut degree = BTreeMap::new();
        for edges in &graph {
            for target in edges {
                *degree.entry(*target).or_insert(0usize) += 1
            }
        }
        let mut ready: Vec<_> = (0..graph.len())
            .filter(|n| !degree.contains_key(n))
            .collect();
        let mut count = 0;
        while let Some(pc) = ready.pop() {
            count += 1;
            for target in &graph[pc] {
                let n = degree.get_mut(target).unwrap();
                *n -= 1;
                if *n == 0 {
                    ready.push(*target)
                }
            }
        }
        require(count == graph.len(), "循环缺少受计回边")
    }
}
