use crate::code::*;
use faux_exec::abi::{Layout, Ty};
use std::collections::{BTreeSet, VecDeque};

impl Code {
    pub fn check_cache(&self, bytes: &[u8]) -> Result<(), String> {
        let image: Code = serde_json::from_slice(bytes).map_err(|_| "字节码编码损坏")?;
        self.check_stream(&image)
    }
    pub(crate) fn check_stream(&self, image: &Code) -> Result<(), String> {
        if image.version != self.version
            || image.cfg != self.cfg
            || image.root != self.root
            || image.before != self.before
            || image.funcs.len() != self.funcs.len()
        {
            return Err("会话契约不符".into());
        }
        for (func, decl) in image.funcs.iter().zip(&self.funcs) {
            if func.name != decl.name
                || func.owner != decl.owner
                || func.result != decl.result
                || func.lower != decl.lower
                || func.names != decl.names
                || func.types != decl.types
                || func.params != decl.params
                || func.sites != decl.sites
                || func.ops.len() != func.sites.len()
                || func.labels != decl.labels
                || func.direct.len() != func.ops.len()
            {
                return Err("区域或位点契约不符".into());
            }
        }
        for func in &image.funcs {
            image.flow(func)?
        }
        Ok(())
    }
    fn flow(&self, func: &Function) -> Result<(), String> {
        use Ins::*;
        let size = func.types.len();
        let end = func.ops.len();
        let mut states = vec![None; end];
        let mut initial = vec![false; size];
        initial[..func.params].fill(true);
        states[0] = Some(initial);
        let mut queue = VecDeque::from([0]);
        let mut edges = vec![vec![]; end];
        while let Some(pc) = queue.pop_front() {
            let op = &func.ops[pc];
            let before = states[pc].as_ref().unwrap();
            let mut after = before.clone();
            let mut successors = vec![];
            let mut fall = true;
            let bad = || format!("{} 字节码操作数不符", func.sites[pc]);
            let read = |reg: Reg| {
                if before.get(reg) == Some(&true) {
                    Ok(&func.types[reg])
                } else {
                    Err(format!("{} 槽未初始化或越界", func.sites[pc]))
                }
            };
            let value = |name: &str| Ty::Value(name.into());
            let expect = |reg: Reg, ty: &Ty| if read(reg)? == ty { Ok(()) } else { Err(bad()) };
            let int = |reg: Reg| expect(reg, &value("i32"));
            let place = |reg: Reg, write: bool| match read(reg)? {
                Ty::Inout(id) => Ok(id),
                Ty::ReadOnly(id) if !write => Ok(id),
                _ => Err(bad()),
            };
            let mut set = |reg: Reg, ty: Ty| {
                if func.types.get(reg) != Some(&ty) {
                    return Err(bad());
                }
                after[reg] = true;
                Ok(())
            };
            match op {
                Int(dst, _) => set(*dst, value("i32"))?,
                Add(dst, left, right) | Less(dst, left, right) => {
                    int(*left)?;
                    int(*right)?;
                    set(
                        *dst,
                        value(if matches!(op, Less(..)) {
                            "bool"
                        } else {
                            "i32"
                        }),
                    )?
                }
                MulImm(dst, src, _) | RemImm(dst, src, _) => {
                    if matches!(op,RemImm(_,_,num) if *num<=0) {
                        return Err(bad());
                    }
                    int(*src)?;
                    set(*dst, value("i32"))?
                }
                Fixed(kind, dst, left, right) => {
                    use crate::code::Fixed as F;
                    let input = value(if matches!(kind, F::FromInt) {
                        "i32"
                    } else {
                        "Q32.32"
                    });
                    expect(*left, &input)?;
                    expect(*right, &input)?;
                    set(
                        *dst,
                        value(if matches!(kind, F::ToInt) {
                            "i32"
                        } else {
                            "Q32.32"
                        }),
                    )?
                }
                Copy(dst, src) | Move(dst, src) => {
                    let ty = read(*src)?;
                    if matches!(ty, Ty::Cursor(_)) {
                        return Err(bad());
                    }
                    set(*dst, ty.clone())?;
                    if matches!(op, Move(..)) {
                        if dst == src {
                            return Err(bad());
                        }
                        after[*src] = false
                    }
                }
                Local(dst, src) => {
                    let Ty::Value(ty) = read(*src)? else {
                        return Err(bad());
                    };
                    set(*dst, Ty::Inout(ty.clone()))?
                }
                Resource(dst, key) => set(
                    *dst,
                    Ty::Inout(self.cfg.resources.get(key).ok_or_else(bad)?.0.clone()),
                )?,
                Component(dst, _, key) => set(
                    *dst,
                    Ty::Inout(self.cfg.components.get(key).ok_or_else(bad)?.clone()),
                )?,
                Field(dst, src, _) | Case(dst, src, _) | Index(dst, src, _) | Key(dst, src, _) => {
                    let shape = self.cfg.layouts.get(place(*src, false)?).ok_or_else(bad)?;
                    let item = match (op, shape) {
                        (Field(_, _, key), Layout::Record(fields))
                        | (Case(_, _, key), Layout::Sum(fields)) => {
                            fields.get(key).ok_or_else(bad)?
                        }
                        (Index(_, _, key), Layout::Array(item))
                        | (Key(_, _, key), Layout::Map(item)) => {
                            int(*key)?;
                            item
                        }
                        _ => return Err(bad()),
                    };
                    set(
                        *dst,
                        if matches!(read(*src)?, Ty::Inout(_)) {
                            Ty::Inout(item.clone())
                        } else {
                            Ty::ReadOnly(item.clone())
                        },
                    )?
                }
                Read(dst, src) | TryRead(dst, src) => {
                    let ty = place(*src, false)?;
                    set(
                        *dst,
                        if matches!(op, Read(..)) {
                            value(ty)
                        } else {
                            Ty::Maybe(ty.clone())
                        },
                    )?
                }
                Write(dst, src) => expect(*src, &value(place(*dst, true)?))?,
                Put(dst, key, src) | Insert(dst, key, src) => {
                    let item = match (op, self.cfg.layouts.get(place(*dst, true)?)) {
                        (Put(..), Some(Layout::Map(item)))
                        | (Insert(..), Some(Layout::Array(item))) => item,
                        _ => return Err(bad()),
                    };
                    int(*key)?;
                    expect(*src, &value(item))?
                }
                Remove(dst, key) | Erase(dst, key) => {
                    int(*key)?;
                    if !matches!(
                        (op, self.cfg.layouts.get(place(*dst, true)?)),
                        (Remove(..), Some(Layout::Map(_))) | (Erase(..), Some(Layout::Array(_)))
                    ) {
                        return Err(bad());
                    }
                }
                Sort(dst) | Clear(dst) => {
                    if !matches!(self.cfg.layouts.get(place(*dst,true)?),Some(Layout::Array(item)) if matches!(op,Clear(_))||item=="i32")
                    {
                        return Err(bad());
                    }
                }
                Install(_, key, src) | Spawn(key, src) => {
                    expect(*src, &value(self.cfg.components.get(key).ok_or_else(bad)?))?
                }
                Detach(_, key) => {
                    self.cfg.components.get(key).ok_or_else(bad)?;
                }
                DestroyRow(src) => {
                    place(*src, true)?;
                }
                Open(dst, key) => {
                    self.cfg.components.get(key).ok_or_else(bad)?;
                    set(*dst, Ty::Cursor(key.clone()))?
                }
                Row(dst, cur, target) => {
                    let Ty::Cursor(key) = read(*cur)? else {
                        return Err(bad());
                    };
                    set(*dst, Ty::Inout(self.cfg.components[key].clone()))?;
                    successors.push((*target, before.clone()))
                }
                Enter {
                    dst, target, args, ..
                }
                | Start { dst, target, args } => {
                    let callee = self.funcs.get(*target).ok_or_else(bad)?;
                    let layer = matches!(op, Enter { layer: true, .. });
                    if layer && func.lower != Some(*target) || !layer && args.len() != callee.params
                    {
                        return Err(bad());
                    }
                    let mut seen = BTreeSet::new();
                    for (arg, src) in args {
                        if *arg >= callee.params || !seen.insert(arg) {
                            return Err(bad());
                        }
                        expect(*src, &callee.types[*arg])?
                    }
                    if matches!(op, Start { .. })
                        && callee.types[..callee.params]
                            .iter()
                            .any(|ty| !matches!(ty, Ty::Value(_)))
                    {
                        return Err(bad());
                    }
                    set(*dst, value(&callee.result))?
                }
                Literal(dst, literal) => {
                    let Some(Ty::Value(ty)) = func.types.get(*dst) else {
                        return Err(bad());
                    };
                    if !self
                        .cfg
                        .resources
                        .values()
                        .any(|(id, init)| id == ty && init == literal)
                    {
                        return Err(bad());
                    }
                    set(*dst, value(ty))?
                }
                Record(dst, args) => {
                    let Some(Ty::Value(ty)) = func.types.get(*dst) else {
                        return Err(bad());
                    };
                    let Some(Layout::Record(fields)) = self.cfg.layouts.get(ty) else {
                        return Err(bad());
                    };
                    let mut seen = BTreeSet::new();
                    for (key, src) in args {
                        if !seen.insert(key) {
                            return Err(bad());
                        }
                        expect(*src, &value(fields.get(key).ok_or_else(bad)?))?
                    }
                    if seen.len() != fields.len() {
                        return Err(bad());
                    }
                    set(*dst, value(ty))?
                }
                Yield(target) => {
                    if *target != pc + 1 {
                        return Err(bad());
                    }
                }
                Return(src) => {
                    expect(*src, &value(&func.result))?;
                    fall = false
                }
                Jump(target) | Back(target) => {
                    fall = false;
                    successors.push((*target, before.clone()))
                }
                Branch(test, yes, no) => {
                    expect(*test, &value("bool"))?;
                    fall = false;
                    successors.extend([(*yes, before.clone()), (*no, before.clone())])
                }
            }
            if fall {
                successors.push((pc + 1, after))
            }
            edges[pc].clear();
            for (target, state) in successors {
                let entry = states.get_mut(target).ok_or("后继越界")?;
                edges[pc].push(target);
                let merged = if let Some(old) = entry {
                    old.iter()
                        .zip(state)
                        .map(|(left, right)| *left && right)
                        .collect()
                } else {
                    state
                };
                if entry.as_ref() != Some(&merged) {
                    *entry = Some(merged);
                    queue.push_back(target)
                }
            }
        }
        if states.iter().any(Option::is_none) {
            return Err("不可达指令".into());
        }
        let mut degree = vec![0usize; end];
        for (pc, targets) in edges.iter().enumerate() {
            if !matches!(func.ops[pc], Back(_)) {
                for target in targets {
                    degree[*target] += 1
                }
            }
        }
        let mut ready: Vec<_> = (0..end).filter(|pc| degree[*pc] == 0).collect();
        let mut visited = 0;
        while let Some(pc) = ready.pop() {
            visited += 1;
            if !matches!(func.ops[pc], Back(_)) {
                for target in &edges[pc] {
                    degree[*target] -= 1;
                    if degree[*target] == 0 {
                        ready.push(*target)
                    }
                }
            }
        }
        if visited != end {
            return Err("循环绕过计费".into());
        }
        let mut planned = func.clone();
        planned.direct.fill(None);
        if !self
            .funcs
            .iter()
            .any(|region| region.ops.iter().any(|op| matches!(op, Yield(_))))
        {
            crate::code::plan_direct(&mut planned, &self.cfg)
        }
        if planned.direct != func.direct {
            return Err("偏移或不逃逸证明不符".into());
        }
        Ok(())
    }
}
