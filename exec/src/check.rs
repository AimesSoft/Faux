use crate::{abi::*, ir::*};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

type Check<T> = Result<T, String>;
fn require(ok: bool, message: &str) -> Check<()> {
    if ok { Ok(()) } else { Err(message.into()) }
}
pub(crate) fn data(ty: &Ty) -> &str {
    match ty {
        Ty::Value(id) | Ty::Maybe(id) | Ty::Inout(id) | Ty::ReadOnly(id) | Ty::Cursor(id) => id,
    }
}
fn fits(value: &Value, ty: &str, layouts: &Names<Layout>) -> bool {
    match &layouts[ty] {
        Layout::I32 => value.as_i64().and_then(|n| i32::try_from(n).ok()).is_some(),
        Layout::Bool => value.is_boolean(),
        Layout::Array(ty) => value
            .as_array()
            .is_some_and(|items| items.iter().all(|v| fits(v, ty, layouts))),
        Layout::Record(fields) => value.as_object().is_some_and(|map| {
            map.len() == fields.len()
                && fields
                    .iter()
                    .all(|(k, t)| map.get(k).is_some_and(|v| fits(v, t, layouts)))
        }),
        Layout::Map(ty) => value.as_object().is_some_and(|map| {
            map.iter().all(|(k, v)| {
                k.parse::<i32>().is_ok_and(|n| n.to_string() == *k) && fits(v, ty, layouts)
            })
        }),
        Layout::Sum(tags) => value.as_object().is_some_and(|map| {
            map.len() == 1
                && map
                    .iter()
                    .all(|(k, v)| tags.get(k).is_some_and(|t| fits(v, t, layouts)))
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
    pub(crate) fn target(&self, id: &str) -> Check<usize> {
        self.steps
            .iter()
            .position(|s| s.site.to_string() == id)
            .ok_or_else(|| format!("区域内没有目标 {id}"))
    }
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
            match layout {
                Layout::Record(fields) | Layout::Sum(fields) => {
                    for ty in fields.values() {
                        known(ty)?
                    }
                }
                Layout::Array(ty) | Layout::Map(ty) => known(ty)?,
                _ => {}
            }
        }
        for (ty, value) in cfg.resources.values() {
            known(ty)?;
            require(fits(value, ty, &cfg.layouts), "资源初值不合布局")?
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
            self.check_region(region)?;
        }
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
        let mut entries: Vec<Option<BTreeSet<Id>>> = vec![None; r.steps.len()];
        entries[0] = Some(
            r.header
                .signature
                .params
                .iter()
                .map(|(k, _)| k.clone())
                .collect(),
        );
        let mut work = VecDeque::from([0]);
        let mut graph = vec![vec![]; r.steps.len()];
        while let Some(pc) = work.pop_front() {
            let step = &r.steps[pc];
            let before = entries[pc].clone().unwrap();
            let mut after = before.clone();
            let mut successors = vec![];
            let mut fall = true;
            let read = |id: &Id| -> Check<&Ty> {
                require(
                    before.contains(id),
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
                after.insert(id.clone());
                Ok::<(), String>(())
            };
            let value = |id: &str| Ty::Value(id.into());
            let int = |id: &Id| expect(id, value("i32"));
            let place = |id: &Id, writable: bool| -> Check<&str> {
                match read(id)? {
                    Ty::Inout(t) => Ok(t),
                    Ty::ReadOnly(t) if !writable => Ok(t),
                    _ => Err(format!("{} 的位置权限不符", step.site)),
                }
            };
            match &step.op {
                Int(dst, _) => write(dst, value("i32"))?,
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
                    require(!matches!(ty, Ty::Cursor(_)), "游标不可复制")?;
                    write(dst, ty.clone())?
                }
                Local(dst, src) => {
                    let Ty::Value(t) = read(src)? else {
                        return Err("局部槽需要值".into());
                    };
                    write(dst, Ty::Inout(t.clone()))?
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
                | Key(dst, src, arg) => {
                    let base = place(src, false)?;
                    let t = match (&step.op, &cfg.layouts[base]) {
                        (Field(..), Layout::Record(fields)) | (Case(..), Layout::Sum(fields)) => {
                            fields.get(arg).ok_or("未知字段或分支")?
                        }
                        (Index(..), Layout::Array(t)) | (Key(..), Layout::Map(t)) => {
                            int(arg)?;
                            t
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
                Read(dst, src) => write(dst, value(place(src, false)?))?,
                TryRead(dst, src) => write(dst, Ty::Maybe(place(src, false)?.into()))?,
                Write(dst, src) => expect(src, value(place(dst, true)?))?,
                Put(dst, key, src) | Insert(dst, key, src) => {
                    let layout = &cfg.layouts[place(dst, true)?];
                    let ty = match (&step.op, layout) {
                        (Put(..), Layout::Map(t)) | (Insert(..), Layout::Array(t)) => t,
                        _ => return Err("编辑的容器类型不符".into()),
                    };
                    int(key)?;
                    expect(src, value(ty))?
                }
                Erase(dst, key) | Remove(dst, key) => {
                    int(key)?;
                    require(
                        matches!(
                            (&step.op, &cfg.layouts[place(dst, true)?]),
                            (Erase(..), Layout::Array(_)) | (Remove(..), Layout::Map(_))
                        ),
                        "删除的容器类型不符",
                    )?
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
                    successors.push((r.target(end)?, before.clone()))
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
                    for (key, src) in args {
                        let (_, ty) = sig
                            .params
                            .iter()
                            .find(|(k, _)| k == key)
                            .ok_or("替换了未知参数")?;
                        expect(src, ty.clone())?;
                    }
                    write(dst, value(&sig.result))?
                }
                Yield => {}
                Return(src) => {
                    expect(src, value(&r.header.signature.result))?;
                    fall = false
                }
                Jump(key) | Back(key) => {
                    successors.push((r.target(key)?, before.clone()));
                    fall = false
                }
                Branch(test, yes, no) => {
                    expect(test, value("bool"))?;
                    for key in [yes, no] {
                        successors.push((r.target(key)?, before.clone()))
                    }
                    fall = false
                }
            }
            if fall {
                require(pc + 1 < r.steps.len(), "成功边越过区域末尾")?;
                successors.push((pc + 1, after))
            }
            graph[pc] = successors.iter().map(|(target, _)| *target).collect();
            for (target, state) in successors {
                let merged = entries[target].as_ref().map_or(state.clone(), |old| {
                    old.intersection(&state).cloned().collect()
                });
                if entries[target].as_ref() != Some(&merged) {
                    entries[target] = Some(merged);
                    work.push_back(target)
                }
            }
        }
        require(entries.iter().all(Option::is_some), "存在不可达指令")?;
        for (source, step) in r.steps.iter().enumerate() {
            if let Back(header) = &step.op {
                let header = r.target(header)?;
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
