//! 在原位改写函数、方法、接口和补丁通知的声明头。函数体、没有变的形参和同模块的其他声明
//! 保留原来的节点号与引入身份。
//!
//! 旧调用不改写就能沿用的变化不产生新身份，重开时仍以引入时的头部复核。其余变化只让
//! 这一个函数或接口重新引入，仍指向它的补丁和含义会变的旧调用需要作者确认。
use super::*;
use additions::{Addition, Function, state_arguments};
use ast::{Decl, NodeId, Param, Routine, RoutineKind};
use faux::resolve::{Resolution, Target};
use std::borrow::Cow;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::release) struct SignatureEdit {
    /// 函数或方法的全名。补丁写子句名，第二条通知起带 `@序号`。
    signature: String,
    declaration: Input,
    /// 这些形参沿用现有的默认值，声明头里写的表达式不计。
    #[serde(default)]
    defaults: BTreeSet<String>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Input {
    Text(String),
    Structured(Function),
}

impl SignatureEdit {
    fn id(&self) -> Check<Id> {
        qualified(&self.signature)
    }

    /// 要改写的声明，按提交时的写法。
    pub(super) fn target(&self) -> &str {
        &self.signature
    }

    pub(in crate::release) fn package(&self) -> Check<String> {
        Ok(self.id()?.pkg)
    }

    fn head(&self) -> Check<&Function> {
        match &self.declaration {
            Input::Structured(head) => Ok(head),
            Input::Text(_) => Err(format!("{}：声明头还没有固定成语法", self.signature)),
        }
    }
}

/// 函数的一个形参在报告和引用表中的写法。
pub(super) fn parameter_name(function: &str, param: &str) -> String {
    format!("{function}({param})")
}

/// 一批声明头修订的结果。
#[derive(Default)]
pub(in crate::release) struct Signed {
    /// 头部有变化的函数和补丁通知。
    changed: BTreeSet<Id>,
    /// 其中需要新身份的函数。
    pub(in crate::release) resigned: BTreeSet<Id>,
}

impl Signed {
    pub(in crate::release) fn is_empty(&self) -> bool {
        self.changed.is_empty()
    }
}

// 去掉节点号和坐标后的语法，两份各自编号的声明才能比较。
fn shape(item: impl Serialize) -> Value {
    fn plain(tree: &mut Value) {
        match tree {
            Value::Object(fields) => {
                for key in ["id", "pos", "name_pos"] {
                    fields.remove(key);
                }
                if let Some(linear) = fields.get_mut("linear") {
                    *linear = json!(!linear.is_null());
                }
                fields.values_mut().for_each(plain);
            }
            Value::Array(items) => items.iter_mut().for_each(plain),
            _ => {}
        }
    }
    let mut tree = json!(item);
    plain(&mut tree);
    tree
}

fn routine(decl: &Decl) -> Option<&Routine> {
    match &decl.kind {
        DeclKind::Routine(routine) => Some(routine),
        _ => None,
    }
}

/// 可以单独改写声明头的函数，包括实现中的方法。实现的泛型和约束属于外层的 impl，随它重新引入。
fn supported(decl: &Decl) -> Option<&Routine> {
    routine(decl).filter(|routine| {
        decl.was.is_none()
            && routine.phase.is_none()
            && routine.order.is_empty()
            && matches!(routine.flavor, RoutineKind::Fn | RoutineKind::Task)
    })
}

/// 接口只能单独改写各方法的签名。增删方法和改关联类型会改变每份实现，仍随模块重新引入。
fn interface(decl: &Decl) -> Option<(&str, &[ast::Name], &[Routine])> {
    match &decl.kind {
        DeclKind::Interface {
            name,
            assoc,
            methods,
        } if decl.was.is_none() => Some((name, assoc, methods)),
        _ => None,
    }
}

/// 可以单独改写头部的声明的名字。
fn headed(decl: &Decl) -> Option<String> {
    let function = supported(decl).map(|routine| routine.name.join("."));
    function.or_else(|| interface(decl).map(|(name, ..)| name.to_owned()))
}

/// 两份接口的方法和关联类型是否逐项对应。对应时给出成对的方法。
fn paired<'a>(
    old: &'a Decl,
    new: &'a Decl,
) -> Option<impl Iterator<Item = (&'a Routine, &'a Routine)>> {
    let ((a, types, before), (b, now, after)) = (interface(old)?, interface(new)?);
    let names = |methods: &'a [Routine]| methods.iter().map(|method| &method.name);
    (a == b && types == now && names(before).eq(names(after))).then(|| before.iter().zip(after))
}

// 头部中除形参以外的部分。
fn outline(routine: &Routine) -> Value {
    let mut head = routine.clone();
    head.params.clear();
    head.body = None;
    shape(head)
}

fn same_type(a: &Param, b: &Param) -> bool {
    a.binder.name == b.binder.name && a.mode == b.mode && shape(&a.ty) == shape(&b.ty)
}

/// 按 old 写下的调用、函数体和补丁条件在 new 中含义不变。只允许在末尾新增有默认值的
/// 形参、给原有形参补默认值，以及公开原来私有的函数。宿主按约定实现外部声明，
/// 这里看不到，任何变化都算不兼容。
fn extends(old: &Decl, new: &Decl) -> bool {
    if let Some(mut methods) = paired(old, new) {
        // 接口方法没有默认值，能兼容的只有公开接口。
        return (old.private || !new.private) && methods.all(|(a, b)| same_signature(a, b));
    }
    let (Some(a), Some(b)) = (supported(old), supported(new)) else {
        return false;
    };
    let optional = |x: &Param, y: &Param| x.default.is_none() || y.default.is_some();
    let added = b.params.get(a.params.len()..);
    if old.external || new.external {
        return same_head(old, new);
    }
    (old.private || !new.private)
        && outline(a) == outline(b)
        && added.is_some_and(|added| added.iter().all(|param| param.default.is_some()))
        && a.params
            .iter()
            .zip(&b.params)
            .all(|(x, y)| same_type(x, y) && optional(x, y))
}

// 默认表达式另行修订，头部只看能否省略。
fn same_head(old: &Decl, new: &Decl) -> bool {
    old.private == new.private
        && old.external == new.external
        && match (routine(old), routine(new)) {
            (Some(a), Some(b)) => same_signature(a, b),
            _ => paired(old, new)
                .is_some_and(|mut methods| methods.all(|(a, b)| same_signature(a, b))),
        }
}

fn same_signature(a: &Routine, b: &Routine) -> bool {
    outline(a) == outline(b)
        && a.params.len() == b.params.len()
        && a.params
            .iter()
            .zip(&b.params)
            .all(|(x, y)| same_type(x, y) && x.default.is_some() == y.default.is_some())
}

/// 通知中只在本体内有效的部分：各绑定的名字和 around 标注的结果。
fn notice(advice: &Advice) -> Value {
    fn names(binders: &[ast::Binder]) -> Vec<&str> {
        binders.iter().map(|binder| binder.name.as_str()).collect()
    }
    match advice {
        Advice::Around { params, result, .. } => json!(["around", names(params), shape(result)]),
        Advice::Replace { params, .. } => json!(["replace", names(params)]),
        Advice::After { result, .. } => {
            json!(["after", result.as_ref().map(|binder| &binder.name)])
        }
        Advice::Map { result, .. } => json!(["map", result.name]),
        Advice::Before(_) | Advice::Case { .. } | Advice::Adjust { .. } => Value::Null,
    }
}

fn same_notice_kind(a: &Advice, b: &Advice) -> bool {
    std::mem::discriminant(a) == std::mem::discriminant(b)
        && match (a, b) {
            (Advice::Around { linear: a, .. }, Advice::Around { linear: b, .. }) => {
                a.is_some() == b.is_some()
            }
            _ => true,
        }
}

/// 通知头不属于补丁的身份。目标、种类和条件不变时，绑定名和个数随通知体一起修订。
pub(super) fn erase_notice(advice: &mut Advice) {
    match advice {
        Advice::Around { params, result, .. } => {
            params.clear();
            *result = None;
        }
        Advice::Replace { params, .. } => params.clear(),
        Advice::After { result, .. } => *result = None,
        Advice::Map { result, .. } => {
            *result = ast::Binder {
                id: NodeId(0),
                name: String::new(),
            }
        }
        Advice::Before(_) | Advice::Case { .. } | Advice::Adjust { .. } => {}
    }
}

fn empty_body(advice: &mut Advice) -> Option<()> {
    advice_body(advice)?.stmts.clear();
    Some(())
}

// 只含声明头的副本。补丁只保留选定的一条通知，选择器和条件不在头部里。
fn head(decl: &Decl, clause: usize) -> Option<Decl> {
    let mut head = decl.clone();
    match &mut head.kind {
        DeclKind::Routine(routine) => routine.body = None,
        DeclKind::Patch(patch) => {
            let mut advice = patch.advice.get(clause)?.clone();
            empty_body(&mut advice)?;
            patch.advice = vec![advice];
            patch.when = None;
            patch.site = Site::Boundary;
            patch.order.clear();
        }
        DeclKind::Interface { .. } => {}
        _ => return None,
    }
    Some(head)
}

fn detached(file: &File, decl: &Decl, clause: usize) -> Check<Function> {
    let head = head(decl, clause).ok_or("声明没有可以单独修订的头部")?;
    Function::detach(&mut file.clone(), head)
}

// 同名的绑定仍是同一个，体内的引用和补丁的捕获不随声明头改编号。
fn keep_binders(old: &[ast::Binder], new: &mut [ast::Binder]) {
    for binder in new {
        if let Some(before) = old.iter().find(|before| before.name == binder.name) {
            *binder = before.clone();
        }
    }
}

fn keep_type(old: Option<&ast::Type>, new: &mut Option<ast::Type>) {
    if let (Some(before), Some(after)) = (old, new.as_mut())
        && shape(before) == shape(&*after)
    {
        *after = before.clone();
    }
}

// 同名形参沿用原来的编号，没有变的类型也一样。
fn keep_params(old: &[Param], new: &mut [Param]) {
    for param in new {
        if let Some(prior) = old
            .iter()
            .find(|prior| prior.binder.name == param.binder.name)
        {
            param.binder = prior.binder.clone();
            if shape(&prior.ty) == shape(&param.ty) {
                param.ty = prior.ty.clone();
            }
        }
    }
}

// 实现方法的泛型和约束都来自外层的 impl，不能单独改写。
fn same_generics(old: &Routine, new: &Routine) -> bool {
    old.implementation.is_none()
        || old.generics == new.generics
            && old.bounds == new.bounds
            && shape(&old.const_generics) == shape(&new.const_generics)
}

// 源码里的接口方法和实现方法都不能写默认参数和先后约束。
fn plain_method(routine: &Routine) -> bool {
    routine.order.is_empty() && routine.params.iter().all(|param| param.default.is_none())
}

fn merge_interface(old: &Decl, mut new: Decl) -> Check<Decl> {
    if paired(old, &new).is_none() {
        return Err("接口的方法和关联类型不能单独增删、改名或换序".into());
    }
    let (Some((.., before)), DeclKind::Interface { methods, .. }) = (interface(old), &mut new.kind)
    else {
        unreachable!()
    };
    for (prior, method) in before.iter().zip(methods) {
        if !plain_method(method) || !method.claims.is_empty() || !method.generics.is_empty() {
            return Err("接口方法只声明名字和签名".into());
        }
        keep_params(&prior.params, &mut method.params);
        keep_type(prior.result.as_ref(), &mut method.result);
        method.name_pos = prior.name_pos;
    }
    new.pos = old.pos;
    Ok(new)
}

fn merge_routine(
    file: &File,
    old: &Decl,
    mut new: Decl,
    defaults: &BTreeSet<String>,
) -> Check<Decl> {
    let before = supported(old).ok_or("这种声明的头部不能单独修订")?;
    if supported(&new).is_none() || old.external != new.external {
        return Err("声明头换成了另一种声明".into());
    }
    let DeclKind::Routine(after) = &mut new.kind else {
        unreachable!()
    };
    if before.name != after.name {
        return Err(format!("声明头写的是 {}", after.name.join(".")));
    }
    if after.body.is_some() {
        return Err("声明头不含函数体，请用 revise 修订函数体".into());
    }
    if before.implementation != after.implementation {
        return Err("声明头换成了另一种声明".into());
    }
    if !same_generics(before, after) || before.implementation.is_some() && !plain_method(after) {
        return Err("实现方法不能声明自己的泛型、顺序或默认参数".into());
    }
    let mut kept = defaults.iter().map(String::as_str).collect::<BTreeSet<_>>();
    keep_params(&before.params, &mut after.params);
    for param in &mut after.params {
        let keep = kept.remove(param.binder.name.as_str());
        let mut same = before.params.iter();
        let Some(prior) = same.find(|p| p.binder.name == param.binder.name) else {
            if keep {
                return Err(format!("新形参 {} 没有可沿用的默认值", param.binder.name));
            }
            continue;
        };
        param.default = match (&prior.default, param.default.take()) {
            (Some(prior), _) if keep => Some(prior.clone()),
            (None, _) if keep => {
                return Err(format!("形参 {} 没有可沿用的默认值", param.binder.name));
            }
            (Some(prior), Some(next)) => {
                let blocks = [prior, &next].map(|expr| syntax::expression_block(file, expr));
                let [a, b] = blocks;
                Some(match same_body(&a?, &b?, &file.state_args)? {
                    true => prior.clone(),
                    false => next,
                })
            }
            (_, next) => next,
        };
    }
    if let Some(name) = kept.first() {
        return Err(format!("没有形参 {name}"));
    }
    keep_type(before.result.as_ref(), &mut after.result);
    if shape(&before.const_generics) == shape(&after.const_generics) {
        after.const_generics.clone_from(&before.const_generics);
    }
    after.name_pos = before.name_pos;
    after.body.clone_from(&before.body);
    new.pos = old.pos;
    Ok(new)
}

fn merge_notice(old: &Decl, new: Decl, clause: usize) -> Check<Decl> {
    let mut result = old.clone();
    let (DeclKind::Patch(before), DeclKind::Patch(mut after)) = (&mut result.kind, new.kind) else {
        return Err("声明头换成了另一种声明".into());
    };
    let (Some(prior), Some(mut next)) = (before.advice.get_mut(clause), after.advice.pop()) else {
        return Err("补丁没有这条通知".into());
    };
    if !same_notice_kind(prior, &next) || !after.advice.is_empty() {
        return Err("通知的种类不能单独改变".into());
    }
    match (&*prior, &mut next) {
        (
            Advice::Around {
                params: a,
                result: x,
                linear,
                ..
            },
            Advice::Around {
                params: b,
                result: y,
                linear: mark,
                ..
            },
        ) => {
            keep_binders(a, b);
            keep_type(x.as_ref(), y);
            mark.clone_from(linear);
        }
        (Advice::Replace { params: a, .. }, Advice::Replace { params: b, .. }) => {
            keep_binders(a, b);
        }
        (Advice::After { result: a, .. }, Advice::After { result: b, .. }) => {
            keep_binders(a.as_slice(), b.as_mut_slice());
        }
        (Advice::Map { result: a, .. }, Advice::Map { result: b, .. }) => {
            keep_binders(std::slice::from_ref(a), std::slice::from_mut(b));
        }
        _ => return Err("这种通知没有可以修订的头部".into()),
    }
    let body = advice_body(prior).ok_or("通知没有体")?.clone();
    *advice_body(&mut next).ok_or("通知没有体")? = body;
    *prior = next;
    Ok(result)
}

// 声明在文件中的位置。补丁另有通知的下标，用声明形式登记的回调单独存放。
enum Place {
    Decl(usize, usize),
    Application(usize),
}

impl Place {
    fn clause(&self) -> usize {
        match self {
            Place::Decl(_, clause) => *clause,
            Place::Application(_) => 0,
        }
    }
}

// 登记的回调就是普通函数，按同样的声明头比较和改写。没有函数体的登记只有表内的键。
fn callback(app: &ast::Application) -> Option<Decl> {
    app.routine.body.as_ref()?;
    Some(Decl {
        pos: app.pos,
        was: None,
        private: false,
        external: false,
        kind: DeclKind::Routine(app.routine.clone()),
    })
}

fn view<'a>(file: &'a File, place: &Place) -> Option<Cow<'a, Decl>> {
    Some(match place {
        Place::Decl(at, _) => Cow::Borrowed(file.decls.get(*at)?),
        Place::Application(at) => Cow::Owned(callback(&file.applications.get(*at)?.1)?),
    })
}

fn place(file: &File, name: &str) -> Option<Place> {
    let written = |decl: Decl| routine(&decl).is_some_and(|r| r.name.join(".") == name);
    if let Some((at, clause)) = position(file, name) {
        return Some(Place::Decl(at, clause));
    }
    let mut apps = file.applications.iter();
    let at = apps.position(|(_, app)| callback(app).is_some_and(written))?;
    Some(Place::Application(at))
}

fn position(file: &File, name: &str) -> Option<(usize, usize)> {
    let (base, clause) = clause(name);
    let patch = file.decls.iter().position(
        |decl| matches!(&decl.kind, DeclKind::Patch(p) if p.name == base && clause < p.advice.len()),
    );
    patch.map(|at| (at, clause)).or_else(|| {
        let named = |decl: &Decl| match routine(decl) {
            Some(routine) => routine.name.join(".") == name,
            None => interface(decl).is_some_and(|(other, ..)| other == name),
        };
        Some((file.decls.iter().position(named)?, 0))
    })
}

/// 名字为 name 的函数、接口或补丁，包括登记的回调。
pub(super) fn declaration<'a>(file: &'a File, name: &str) -> Option<Cow<'a, Decl>> {
    view(file, &place(file, name)?)
}

// 实现中的方法和登记的回调在源码里没有写 private 的地方。
fn hideable(place: &Place, decl: &Decl) -> bool {
    matches!(place, Place::Decl(..)) && routine(decl).is_none_or(|r| r.implementation.is_none())
}

/// 换上新的声明头，返回改动前后的声明。
fn apply(
    file: &mut File,
    name: &str,
    head: &Function,
    defaults: &BTreeSet<String>,
) -> Check<(Decl, Decl)> {
    let missing = "找不到要修订头部的声明";
    let place = place(file, name).ok_or(missing)?;
    let next = head.adopt(file)?;
    let old = view(file, &place).ok_or(missing)?.into_owned();
    if next.private && !hideable(&place, &old) {
        return Err("实现中的方法和登记的回调不能写 private".into());
    }
    let merged = match &old.kind {
        DeclKind::Patch(_) | DeclKind::Interface { .. } if !defaults.is_empty() => {
            return Err("这种声明头没有默认值".into());
        }
        DeclKind::Interface { .. } => merge_interface(&old, next.clone())?,
        DeclKind::Patch(_) => merge_notice(&old, next.clone(), place.clause())?,
        _ => merge_routine(file, &old, next.clone(), defaults)?,
    };
    if json!(old) == json!(merged) {
        return Err("声明头没有变化".into());
    }
    // 换下的类型和默认值可以带状态实参，不能留在文件里。
    let kept = state_arguments(file, &merged)?;
    for part in [&old, &next] {
        for (id, _) in state_arguments(file, part)? {
            file.state_args.remove(&id);
        }
    }
    file.state_args.extend(kept);
    store(file, &place, merged.clone());
    Ok((old, merged))
}

fn store(file: &mut File, place: &Place, decl: Decl) {
    match (place, decl.kind) {
        (Place::Application(at), DeclKind::Routine(routine)) => {
            file.applications[*at].1.routine = routine
        }
        (Place::Decl(at, _), kind) => file.decls[*at] = Decl { kind, ..decl },
        _ => unreachable!(),
    }
}

/// 两份逐项对应的声明中只改了头部的部分。返回结构化编辑，以及换上新头部的旧语法。
/// 调用方再按通常的规则比较其余部分。
pub(in crate::release) fn differences(old: &File, new: &File) -> Check<Option<(Vec<Value>, File)>> {
    let pkg = old.module.join(".");
    let mut staged = None;
    let mut edits = vec![];
    // 登记的回调与普通函数一起比较，登记的子句另按实参修订。
    let callbacks = |file: &File| {
        let apps = file.applications.iter();
        apps.map(|(_, app)| (app.form.clone(), callback(app)))
            .collect::<Vec<_>>()
    };
    let (before, after) = (callbacks(old), callbacks(new));
    let pairs = before.iter().zip(&after).filter(|((a, _), (b, _))| a == b);
    let pairs = pairs.filter_map(|((_, a), (_, b))| Some((a.as_ref()?, b.as_ref()?)));
    for (a, b) in old.decls.iter().zip(&new.decls).chain(pairs) {
        let mut heads = vec![];
        match (&a.kind, &b.kind) {
            (DeclKind::Routine(x), DeclKind::Routine(y)) => {
                let editable = supported(a).is_some() && supported(b).is_some();
                let editable = editable && same_generics(x, y);
                if x.name == y.name && a.external == b.external && editable && !same_head(a, b) {
                    let kept = x.params.iter().filter(|p| p.default.is_some());
                    let kept = kept.filter(|p| {
                        let mut same = y.params.iter();
                        same.any(|q| q.binder.name == p.binder.name && q.default.is_some())
                    });
                    let kept = kept.map(|p| p.binder.name.clone()).collect::<BTreeSet<_>>();
                    heads.push((x.name.join("."), 0, kept));
                }
            }
            (DeclKind::Interface { name, .. }, DeclKind::Interface { .. })
                if paired(a, b).is_some() && !same_head(a, b) =>
            {
                heads.push((name.clone(), 0, BTreeSet::new()));
            }
            (DeclKind::Patch(x), DeclKind::Patch(y))
                if x.name == y.name && x.advice.len() == y.advice.len() =>
            {
                for (n, (before, after)) in x.advice.iter().zip(&y.advice).enumerate() {
                    if same_notice_kind(before, after) && notice(before) != notice(after) {
                        let name = match n {
                            0 => x.name.clone(),
                            _ => format!("{}@{}", x.name, n + 1),
                        };
                        heads.push((name, n, BTreeSet::new()));
                    }
                }
            }
            _ => {}
        }
        for (name, clause, defaults) in heads {
            let head = detached(new, b, clause)?;
            apply(
                staged.get_or_insert_with(|| old.clone()),
                &name,
                &head,
                &defaults,
            )
            .map_err(|why| format!("{pkg}::{name}：{why}"))?;
            let mut edit = json!({"signature":format!("{pkg}::{name}"),"declaration":head});
            if !defaults.is_empty() {
                edit["defaults"] = json!(defaults);
            }
            edits.push(edit);
        }
    }
    Ok(staged.map(|file| (edits, file)))
}

/// 两份语法中每条函数和接口的头部是否相同。
pub(super) fn same_heads(old: &File, new: &File) -> bool {
    let headed =
        |decl: &Decl| matches!(decl.kind, DeclKind::Routine(_) | DeclKind::Interface { .. });
    old.decls.len() == new.decls.len()
        && old
            .decls
            .iter()
            .zip(&new.decls)
            .all(|(a, b)| match (headed(a), headed(b)) {
                (true, true) => same_head(a, b),
                (a, b) => a == b,
            })
        && old.applications.len() == new.applications.len()
        && old
            .applications
            .iter()
            .zip(&new.applications)
            .all(|((_, a), (_, b))| match (callback(a), callback(b)) {
                (Some(a), Some(b)) => same_head(&a, &b),
                (a, b) => a.is_some() == b.is_some(),
            })
}

/// 现在的头部可以由 template 兼容地得到时，换回 template 的头部供逐字比较。
pub(super) fn settled<'a>(template: &File, file: &'a File) -> Check<Cow<'a, File>> {
    let mut result = Cow::Borrowed(file);
    let decls = (0..template.decls.len()).map(|at| Place::Decl(at, 0));
    for place in decls.chain((0..template.applications.len()).map(Place::Application)) {
        let (Some(before), Some(after)) = (view(template, &place), view(file, &place)) else {
            continue;
        };
        if same_head(&before, &after) || !extends(&before, &after) {
            continue;
        }
        // 默认值里的状态实参不在声明树中，随换下的头部一起去掉。
        let head = head(&after, 0).ok_or("函数没有可比较的头部")?;
        let dropped = state_arguments(file, &head)?;
        let result = result.to_mut();
        for (id, _) in dropped {
            result.state_args.remove(&id);
        }
        let mut decl = after.into_owned();
        decl.private = before.private;
        if let (DeclKind::Routine(now), Some(first)) = (&mut decl.kind, routine(&before)) {
            now.params.clone_from(&first.params);
            for param in &mut now.params {
                // 比较时只看有无默认值。
                if let Some(expr) = &mut param.default {
                    expr.kind = ast::ExprKind::None;
                }
            }
            now.result.clone_from(&first.result);
            now.const_generics.clone_from(&first.const_generics);
        } else {
            decl.kind = before.kind.clone();
        }
        store(result, &place, decl);
    }
    Ok(result)
}

/// 用 record 中的同名声明换下 file 中的那一条，连同它的状态实参。
pub(super) fn replace(file: &mut File, record: &File, name: &str) -> Check<()> {
    let missing = || format!("找不到声明 {name}");
    let place = place(file, name).ok_or_else(missing)?;
    let prior = view(file, &place).ok_or_else(missing)?.into_owned();
    for (id, _) in state_arguments(file, &prior)? {
        file.state_args.remove(&id);
    }
    store(
        file,
        &place,
        record.decls.first().ok_or_else(missing)?.clone(),
    );
    file.nodes = file.nodes.max(record.nodes);
    for (id, ty) in &record.state_args {
        if file.state_args.insert(*id, ty.clone()).is_some() {
            return Err(format!("状态实参重复：{name}"));
        }
    }
    Ok(())
}

impl Introduction {
    /// 头部重新引入过的函数，以最近一次的记录为准。
    pub(super) fn with_signatures(&self, template: &mut File, pkg: &str) -> Check<()> {
        let mut seen = BTreeSet::new();
        for (written, entry) in &self.signatures {
            let invalid = || format!("签名的引入记录无效：{pkg}::{written}");
            let mut record = entry.file(pkg);
            // 改签名以后可以再改名。记录保留当时的名字，核对和放回原处时换成现在的。
            let named = |decl: &Decl| headed(decl).as_deref() == Some(written);
            if !record.decls.iter().all(named) {
                return Err(invalid());
            }
            let name = &self.latest_name(written);
            if !seen.insert(name.clone()) {
                return Err(invalid());
            }
            if name != written
                && let [
                    Decl {
                        kind: DeclKind::Routine(routine),
                        ..
                    },
                ] = record.decls.as_mut_slice()
            {
                routine.name = name.split('.').map(str::to_owned).collect();
            }
            let [decl] = record.decls.as_slice() else {
                return Err(invalid());
            };
            // 实现中的方法与 impl 共用常量形参的节点，归属在放回原处后一起核对。
            let mut alone = record.clone();
            if let DeclKind::Routine(routine) = &mut alone.decls[0].kind {
                routine.implementation = None;
            }
            syntax::validate(&alone).map_err(|why| format!("{}：{why}", invalid()))?;
            let named = |decl: &Decl| headed(decl).as_deref() == Some(name);
            let place = place(template, name).ok_or_else(invalid)?;
            let prior = view(template, &place)
                .filter(|decl| named(decl))
                .ok_or_else(invalid)?;
            if self.group.is_none()
                || !named(decl)
                || decl.external != prior.external
                || decl.private && !hideable(&place, decl)
                || !entry.owner.is_empty()
                || !entry.binding.is_empty()
                || entry.batch.len() != 64
                || !entry.batch.bytes().all(|b| b.is_ascii_hexdigit())
            {
                return Err(invalid());
            }
            replace(template, &record, name).map_err(|why| format!("{}：{why}", invalid()))?;
        }
        Ok(())
    }
}

// 局部变量以引入它的节点区分，其余绑定由词法检查比较。
fn locals(file: usize, resolved: &Resolution) -> impl Fn(NodeId) -> Option<NodeId> {
    let binders = resolved
        .binders
        .iter()
        .filter(|((at, _), _)| *at == file)
        .map(|(&(_, node), local)| (local.0, node))
        .collect::<BTreeMap<_, _>>();
    move |node| match resolved.refs.get(&(file, node)) {
        Some(Target::Local(local)) => binders.get(&local.0).copied(),
        _ => None,
    }
}

// 节点在声明里的结构位置，与各自的编号无关。
fn places(decl: &Decl) -> BTreeMap<NodeId, String> {
    fn visit(value: &Value, path: &str, places: &mut BTreeMap<NodeId, String>) {
        match value {
            Value::Object(fields) => {
                let id = fields.get("id").and_then(Value::as_u64);
                if let Some(id) = id.and_then(|id| u32::try_from(id).ok()) {
                    places.insert(NodeId(id), path.to_owned());
                }
                for (key, item) in fields {
                    visit(item, &format!("{path}/{key}"), places);
                }
            }
            Value::Array(items) => {
                for (index, item) in items.iter().enumerate() {
                    visit(item, &format!("{path}/{index}"), places);
                }
            }
            _ => {}
        }
    }
    let mut places = BTreeMap::new();
    visit(&json!(decl), "", &mut places);
    places
}

// 声明中以裸名写出的引用，包括成员链开头的名字。
fn names(decl: &Decl) -> Vec<(NodeId, &str)> {
    let mut found = vec![];
    match &decl.kind {
        DeclKind::Routine(routine) => {
            for expr in routine.params.iter().filter_map(|p| p.default.as_ref()) {
                faux::walk::expr(expr, &mut |_| {}, &mut |expr| found.push(expr));
            }
            if let Some(body) = &routine.body {
                faux::walk::block(body, &mut |_| {}, &mut |expr| found.push(expr));
            }
        }
        DeclKind::Patch(patch) => {
            for body in patch.advice.iter().filter_map(Advice::body) {
                faux::walk::block(body, &mut |_| {}, &mut |expr| found.push(expr));
            }
        }
        _ => {}
    }
    let named = found.into_iter().filter_map(|expr| match &expr.kind {
        ast::ExprKind::Name(name) => Some((expr.id, name.as_str())),
        _ => None,
    });
    named.collect()
}

pub(super) fn root(mut id: &Id) -> &Id {
    while let Some(derived) = id.derivation() {
        id = &derived.owner;
    }
    id
}

impl Release {
    /// 编制后的变更只带语法，接收端不再解析文本。
    pub(in crate::release) fn pinned_signature(
        &self,
        edit: SignatureEdit,
        mut raw: Value,
    ) -> Check<Value> {
        let Input::Text(text) = &edit.declaration else {
            return Ok(raw);
        };
        let id = edit.id()?;
        let why = |why: String| format!("{}：{why}", edit.signature);
        let patch = self.patches().any(|patch| patch.id == id);
        let (name, _) = clause(&id.name);
        let parse = |text: String| -> Check<File> {
            let source = SourceFile {
                path: edit.signature.clone(),
                text: format!("module {} : sim\n{text}", id.pkg),
                is_mod: true,
            };
            Ok(parsed(&[source])?.remove(0).1)
        };
        let mut files = self.syntax().iter().map(|(_, file)| file);
        let current = files.find(|file| file.module.join(".") == id.pkg);
        let current = current.and_then(|file| declaration(file, name));
        let external = text.split_whitespace().take(2).any(|word| word == "extern");
        let whole = external
            || current
                .as_deref()
                .is_some_and(|decl| interface(decl).is_some());
        let mut file = parse(match (patch, whole) {
            (true, _) => format!("patch {name} on {name} {{ {text} {{}} }}"),
            (false, true) => text.clone(),
            (false, false) => format!("{text} {{}}"),
        })
        .map_err(&why)?;
        // 实现中的方法写作 `fn 方法(…)`，所属的实现以及它的泛型和约束沿用现有的声明。
        if let [
            Decl {
                kind: DeclKind::Routine(new),
                ..
            },
        ] = file.decls.as_mut_slice()
            && let Some(old) = current.as_deref().and_then(routine)
            && let (Some(owner), [symbol]) = (&old.implementation, old.name.as_slice())
            && symbol
                .strip_prefix(owner)
                .and_then(|name| name.strip_prefix('.'))
                == Some(&new.name.join("."))
            && new.generics.is_empty()
        {
            new.name.clone_from(&old.name);
            new.implementation.clone_from(&old.implementation);
            new.generics.clone_from(&old.generics);
            new.bounds.clone_from(&old.bounds);
            // 沿用的类型来自另一份语法，换成这里没有用过的编号。
            let mut types = json!(old.const_generics);
            syntax::nodes(&mut types, &mut |_, _| {
                file.nodes += 1;
                Ok(NodeId(file.nodes))
            })?;
            new.const_generics = serde_json::from_value(types).map_err(|e| e.to_string())?;
        }
        let [decl] = file.decls.as_slice() else {
            return Err(why("需要一条声明的头部".into()));
        };
        let empty = match &decl.kind {
            DeclKind::Routine(routine) => routine.body.as_ref().is_none_or(|b| b.stmts.is_empty()),
            DeclKind::Patch(patch) => {
                patch.advice.len() == 1
                    && patch.advice[0]
                        .body()
                        .is_some_and(|body| body.stmts.is_empty())
            }
            DeclKind::Interface { .. } => true,
            _ => false,
        };
        if !empty {
            return Err(why("声明头不含函数体，请用 revise 修订函数体".into()));
        }
        raw["declaration"] = json!(detached(&file, decl, 0).map_err(&why)?);
        Ok(raw)
    }

    /// 同批单独修订的默认值，包括其中的匿名函数，须在声明头里列为沿用。否则两处写法
    /// 只有一处生效。
    pub(in crate::release) fn check_signature_defaults(
        &self,
        signatures: &[SignatureEdit],
        revisions: &[BodyEdit],
    ) -> Check<()> {
        for edit in revisions {
            let id = batch::target(&edit.revise)?;
            let owner = key(root(&id));
            let Some(signature) = signatures.iter().find(|item| item.signature == owner) else {
                continue;
            };
            let mut files = self.syntax().iter().map(|(_, file)| file);
            let file = files.find(|file| file.module.join(".") == id.pkg);
            let within = file.and_then(|file| syntax::argument_lambda(file, &id));
            let parameter = edit.parameter.as_deref().or(within.map(|(name, _)| name));
            if let Some(name) = parameter.filter(|name| !signature.defaults.contains(*name)) {
                return Err(format!(
                    "{owner} 的形参 {name} 同时在声明头和 revise 中给出默认值，请列入 defaults 或去掉一处"
                ));
            }
        }
        Ok(())
    }

    /// 在已经修订过体的语法上换声明头。
    pub(in crate::release) fn sign(
        &self,
        files: &mut [Syntax],
        introductions: &mut Introductions,
        edits: &[SignatureEdit],
    ) -> Check<Signed> {
        let mut signed = Signed::default();
        for edit in edits {
            let id = edit.id()?;
            let why = |why: String| format!("{}：{why}", edit.signature);
            let (_, file) = files
                .iter_mut()
                .find(|(_, file)| file.module.join(".") == id.pkg)
                .filter(|_| self.modules().iter().any(|module| module.pkg == id.pkg))
                .ok_or_else(|| why("声明所在的模块不存在或已撤销".into()))?;
            if !signed.changed.insert(id.clone()) {
                return Err(why("重复修订声明头".into()));
            }
            let (old, new) = apply(file, &id.name, edit.head()?, &edit.defaults).map_err(why)?;
            if !matches!(new.kind, DeclKind::Patch(_)) && !extends(&old, &new) {
                signed.resigned.insert(id);
            }
        }
        if !edits.is_empty() {
            closures::prune(self, files, introductions);
        }
        Ok(signed)
    }

    /// 现在的声明头和引入时的声明头，都可以直接放回结构化编辑。
    pub(in crate::release) fn inspect_signature(&self, file: &File, id: &Id) -> Check<[Value; 2]> {
        let introduced = self.introduced_file(file, id);
        let [now, first] = [file, &*introduced].map(|file| {
            let place = place(file, &id.name);
            let Some((decl, place)) = place.and_then(|place| Some((view(file, &place)?, place)))
            else {
                return Ok(Value::Null);
            };
            let editable = match &decl.kind {
                DeclKind::Patch(patch) => !notice(&patch.advice[place.clause()]).is_null(),
                _ => headed(&decl).is_some(),
            };
            match editable {
                true => detached(file, &decl, place.clause()).map(|head| json!(head)),
                false => Ok(Value::Null),
            }
        });
        Ok([now?, first?])
    }

    /// 声明头里增减的名字会遮住体内原来引用的声明，或让局部引用改指同名声明。
    pub(in crate::release) fn check_signature_names(
        &self,
        next: &Release,
        signed: &Signed,
        written: &dyn Fn(&str, NodeId) -> Option<String>,
    ) -> Check<()> {
        if signed.is_empty() {
            return Ok(());
        }
        let resolve = |release: &Release| {
            faux::resolve_explicit_syntax(release.syntax().to_vec())
                .map(|(_, resolution)| resolution)
                .map_err(|errors| errors.join("\n"))
        };
        let (before, after) = (resolve(self)?, resolve(next)?);
        for id in &signed.changed {
            let find = |release: &Release| {
                let files = release.syntax();
                let at = files
                    .iter()
                    .position(|(_, f)| f.module.join(".") == id.pkg)?;
                Some((at, declaration(&files[at].1, &id.name)?.into_owned()))
            };
            let (Some((old, was)), Some((new, is))) = (find(self), find(next)) else {
                continue;
            };
            let (first, last) = (locals(old, &before), locals(new, &after));
            let retained = names(&was);
            let retained = retained.into_iter().collect::<BTreeMap<_, _>>();
            for (node, name) in names(&is) {
                if retained.get(&node) != Some(&name) || first(node) == last(node) {
                    continue;
                }
                let place = written(&id.pkg, node)
                    .or_else(|| self.node_location(old, node))
                    .map_or_else(|| format!("节点 {}", node.0), |at| at);
                let meaning = |local: Option<NodeId>| match local {
                    Some(_) => "局部变量",
                    None => "声明",
                };
                return Err(format!(
                    "{} 改签名后，{place} 的 {name} 从{}变为{}，请换用别的形参名或改写这处引用",
                    key(id),
                    meaning(first(node)),
                    meaning(last(node))
                ));
            }
        }
        Ok(())
    }

    /// 函数头中第 index 个类型约束或 touches 目标在 next 中的下标。前后可以增减别的项，
    /// 写法相同的路径仍是同一项。没有这种写法时由作者按新签名确定，不再比较。id 取引入时的
    /// 名字，两版之间可以改过名。
    pub(super) fn constraint_in(
        &self,
        next: &Release,
        id: &Id,
        index: usize,
        bound: bool,
    ) -> Option<usize> {
        let paths = |release: &Release| -> Option<Vec<ast::Path>> {
            let mut files = release.syntax().iter().map(|(_, file)| file);
            let file = files.find(|file| file.module.join(".") == id.pkg)?;
            let current = release.current_id(id);
            let decl = declaration(file, &current.as_ref().unwrap_or(id).name)?;
            let routine = routine(&decl)?;
            if bound {
                return Some(
                    routine
                        .bounds
                        .iter()
                        .map(|(_, path)| path.clone())
                        .collect(),
                );
            }
            let touches = routine.claims.iter().flat_map(|claim| match claim {
                ast::Claim::Touches(paths) => paths.as_slice(),
                _ => &[],
            });
            Some(touches.cloned().collect())
        };
        // 状态和实现的约束不写在函数头里，它们改写时模块会重新引入。
        let (Some(before), Some(after)) = (paths(self), paths(next)) else {
            return Some(index);
        };
        if before == after {
            return Some(index);
        }
        let path = before.get(index)?;
        after.iter().position(|other| other == path)
    }

    /// 到 next 为止改写过的定义。被调函数新增可选形参时，调用处的计划会多出默认槽，
    /// 调用方的源码没有动，不算改写。
    pub(in crate::release) fn rewritten(&self, next: &Release) -> Check<BTreeSet<String>> {
        let changed = self.changed_revisions(next)?.into_keys();
        let mut names = changed.collect::<BTreeSet<_>>();
        if next.signed_since(self).is_empty() {
            return Ok(names);
        }
        names.retain(|name| {
            // 名字按 next 书写，成员在两版中的地址可以不同。
            let Some(old) = next.address_in(self, name) else {
                return true;
            };
            let before = self.written_declaration(&old);
            // 保留下来的语法沿用原节点号，逐字相同才算没有改写。
            before.is_none()
                || before != next.written_declaration(name)
                || self.origins.get(&*old) != next.origins.get(name)
        });
        Ok(names)
    }

    /// 改写过的定义中，引用也可能变了的那些。只增减形参而函数体和原有形参都没有动时，其中的引用
    /// 仍是原来的，新形参写下的引用另按形参逐项核对。
    pub(in crate::release) fn rewritten_uses(&self, next: &Release) -> Check<BTreeSet<String>> {
        let mut names = self.rewritten(next)?;
        names.retain(|name| {
            let sides = [self, next].map(|release| {
                let Some(Value::Object(mut decl)) = release.written_declaration(name) else {
                    return None;
                };
                let routine = decl.get_mut("kind")?.get_mut("Routine")?;
                let params = routine.get_mut("params")?.as_array_mut()?;
                let params = std::mem::take(params).into_iter();
                let params = params.map(|param| (param["binder"]["id"].clone(), param));
                Some((routine.take(), params.collect::<Vec<_>>()))
            });
            let [Some((before, old)), Some((after, new))] = sides else {
                return true;
            };
            let kept = |(id, param): &(Value, Value)| {
                let mut same = old.iter().filter(|(other, _)| other == id);
                same.all(|(_, prior)| prior == param)
            };
            before != after || !new.iter().all(kept)
        });
        Ok(names)
    }

    /// 相对 base 新写或改了类型的形参，写作 `函数(形参)`。
    pub(in crate::release) fn rewritten_params(&self, base: &Release) -> BTreeSet<String> {
        let params = |release: &Release| {
            let decls = release
                .definitions_by_module()
                .flat_map(|module| &module.decls);
            let params = decls.flat_map(|decl| {
                let name = key(&decl.id);
                decl.api.params.iter().map(move |slot| {
                    let content = (slot.ty.clone(), slot.mode.clone());
                    (parameter_name(&name, &slot.key), content)
                })
            });
            params.collect::<BTreeMap<_, _>>()
        };
        let before = params(base);
        let changed = params(self)
            .into_iter()
            .filter(|(name, now)| before.get(name) != Some(now));
        changed.map(|(name, _)| name).collect()
    }

    // 写下这个定义的整条声明，字段和变体只取自己那一项。匿名函数取它所在的声明，登记展开出的
    // 定义没有对应。
    fn written_declaration(&self, name: &str) -> Option<Value> {
        let id = batch::target(name).ok()?;
        let owner = root(&id);
        let fields = self.fields();
        let member = self.target_member(owner).unwrap_or_else(|| key(owner));
        if let Some(field) = fields.get(&member) {
            let file = &self.syntax()[field.package].1;
            return field.written(file);
        }
        let mut files = self.syntax().iter().map(|(_, file)| file);
        let file = files.find(|file| file.module.join(".") == owner.pkg)?;
        let named = |decl: &Decl| match &decl.kind {
            DeclKind::Const { name, .. }
            | DeclKind::State { name, .. }
            | DeclKind::Generate { name, .. } => *name == owner.name,
            _ => false,
        };
        let decl = declaration(file, &owner.name);
        let decl = decl.or_else(|| {
            file.decls
                .iter()
                .find(|decl| named(decl))
                .map(Cow::Borrowed)
        })?;
        Some(json!(decl))
    }

    // 相对 base 改过头部的函数和通知。
    fn signed_since(&self, base: &Release) -> Signed {
        let mut signed = Signed::default();
        for (_, before) in base.syntax() {
            let pkg = before.module.join(".");
            let mut files = self.syntax().iter().map(|(_, file)| file);
            let Some(after) = files.find(|file| file.module == before.module) else {
                continue;
            };
            let callbacks = before
                .applications
                .iter()
                .filter_map(|(_, app)| callback(app));
            for decl in before
                .decls
                .iter()
                .map(Cow::Borrowed)
                .chain(callbacks.map(Cow::Owned))
            {
                let name = match &decl.kind {
                    DeclKind::Routine(routine) => routine.name.join("."),
                    DeclKind::Patch(patch) => patch.name.clone(),
                    DeclKind::Interface { name, .. } => name.clone(),
                    _ => continue,
                };
                let Some(now) = declaration(after, &name) else {
                    continue;
                };
                let id = Id::named(pkg.clone(), name);
                let same = match (&decl.kind, &now.kind) {
                    (DeclKind::Patch(a), DeclKind::Patch(b)) => {
                        a.advice.iter().map(notice).eq(b.advice.iter().map(notice))
                    }
                    _ => same_head(&decl, &now),
                };
                if !same {
                    signed.changed.insert(id.clone());
                }
                if base.signature_batch(&id) != self.signature_batch(&id) {
                    signed.resigned.insert(id);
                }
            }
        }
        signed
    }

    fn signature_batch(&self, id: &Id) -> Option<&str> {
        let intro = self.archive.introductions.get(&id.pkg)?;
        Some(intro.resigned(&id.name)?.batch.as_str())
    }

    /// 头部重新引入过的函数，写作完整名字。
    pub(in crate::release) fn resigned_functions(&self) -> impl Iterator<Item = String> {
        self.archive.introductions.iter().flat_map(|(pkg, intro)| {
            let names = intro.signatures.keys();
            names.map(move |name| format!("{pkg}::{}", intro.latest_name(name)))
        })
    }

    /// 两侧各自改了同一个函数的头部，合并出的签名没有一方核对过。views 是分别按两侧的改名换好
    /// 名字的本版。
    pub(in crate::release) fn signature_conflict(
        &self,
        views: [&Release; 2],
        sides: [&Release; 2],
    ) -> Option<Id> {
        // 本版的地址 → 一侧现在的声明。
        let changed = |at: usize| {
            let (view, side) = (views[at], sides[at]);
            let changed = side
                .signed_since(view)
                .changed
                .into_iter()
                .filter_map(|id| {
                    let original = side.renamed_in(self, &id).unwrap_or_else(|| id.clone());
                    let mut files = side.syntax().iter().map(|(_, file)| file);
                    let file = files.find(|file| file.module.join(".") == id.pkg)?;
                    let mut decl = declaration(file, &id.name)?.into_owned();
                    // 只有一侧改名时，比较其余部分。
                    if let DeclKind::Routine(routine) = &mut decl.kind
                        && original != id
                    {
                        routine.name = original.name.split('.').map(str::to_owned).collect();
                    }
                    Some((original, decl))
                });
            changed.collect::<BTreeMap<_, _>>()
        };
        let (left, right) = (changed(0), changed(1));
        let mut both = left.keys().filter(|id| right.contains_key(*id));
        let differs = |id: &&Id| match (left.get(id), right.get(id)) {
            (Some(x), Some(y)) => match (&x.kind, &y.kind) {
                (DeclKind::Patch(p), DeclKind::Patch(q)) => {
                    !p.advice.iter().map(notice).eq(q.advice.iter().map(notice))
                }
                _ => !same_head(&x, &y),
            },
            _ => false,
        };
        both.find(differs).cloned()
    }

    /// 独立编制的 part 与另一份变更组合成 next。part 没有见过对方的签名，它改过的函数和
    /// 引用不能直接套到新签名上。
    pub(in crate::release) fn check_independent_signatures(
        &self,
        part: &Release,
        others: &[&Release],
        confirmed: impl Fn(&Id) -> bool,
        next: &Release,
    ) -> Check<()> {
        // 各份变更都可以改名，先统一成本版的地址。
        let mut signed = Signed::default();
        for other in others {
            let more = other.signed_since(&*self.renamed_as(other)?);
            let original = |id: Id| other.renamed_in(self, &id).unwrap_or(id);
            signed
                .changed
                .extend(more.changed.into_iter().map(original));
            signed
                .resigned
                .extend(more.resigned.into_iter().map(original));
        }
        if signed.is_empty() {
            return Ok(());
        }
        let named_in = |release: &Release, ids: &BTreeSet<Id>| {
            let ids = ids.iter();
            let ids = ids.map(|id| self.renamed_in(release, id).unwrap_or_else(|| id.clone()));
            ids.collect::<BTreeSet<_>>()
        };
        let base = self.renamed_as(part)?;
        let revised = base.rewritten(part)?;
        let using_changed = base.rewritten_uses(part)?;
        let params = part.rewritten_params(&base);
        let owner = |name: &str| batch::target(name).map_or(name.to_owned(), |id| key(root(&id)));
        let (users, _) = part.dependencies();
        // 实现和约束只在声明头里写出接口。
        let written = part.signature_users();
        let mentioned = Mentions::new(part)?.rewritten(&base);
        for id in &named_in(part, &signed.resigned) {
            let name = key(id);
            let mut using = [&users, &written]
                .into_iter()
                .filter_map(|users| users.get(&name))
                .flatten();
            let user = revised.iter().find(|item| owner(item) == name).or_else(|| {
                using.find(|user| {
                    !part.registers(user, &name)
                        && (using_changed.contains(*user) || params.contains(*user))
                })
            });
            // 新写的默认值等只在原文中写出引用，不一定属于改写过的定义。
            let written = || {
                let mut mentioned = mentioned.iter();
                let (_, user, _) = mentioned.find(|(_, _, names)| names.contains(&name))?;
                Some(user)
            };
            let user = user.or_else(written);
            if let Some(user) = user {
                return Err(format!(
                    "{} 按 {name} 的旧签名修订，另一份变更改了它的签名，请在同一批编辑中提交",
                    owner(user)
                ));
            }
        }
        let part = part.renamed_as(next)?;
        part.check_signature_targets(next, &named_in(next, &signed.resigned), confirmed)?;
        self.check_foreign_names(&part, next, &named_in(next, &signed.changed))
    }

    // part 新写的裸名在合并结果中按同一结构位置比较绑定。另一份变更只改了头部，体和默认值
    // 的结构没有动。
    fn check_foreign_names(
        &self,
        part: &Release,
        next: &Release,
        changed: &BTreeSet<Id>,
    ) -> Check<()> {
        let resolve = |release: &Release| {
            faux::resolve_explicit_syntax(release.syntax().to_vec())
                .map(|(_, resolution)| resolution)
                .map_err(|errors| errors.join("\n"))
        };
        let (before, after) = (resolve(part)?, resolve(next)?);
        for id in changed {
            let find = |release: &Release| {
                let files = release.syntax();
                let at = files
                    .iter()
                    .position(|(_, f)| f.module.join(".") == id.pkg)?;
                Some((at, declaration(&files[at].1, &id.name)?.into_owned()))
            };
            let (Some((old, own)), Some((new, now))) = (find(part), find(next)) else {
                continue;
            };
            let mut files = self.syntax().iter().map(|(_, file)| file);
            let file = files.find(|file| file.module.join(".") == id.pkg);
            let limit = file.map_or(0, |file| file.nodes);
            let (from, to) = (places(&own), places(&now));
            let written = names(&now).into_iter();
            let written = written
                .map(|(node, name)| (&to[&node], (node, name)))
                .collect::<BTreeMap<_, _>>();
            let (first, last) = (locals(old, &before), locals(new, &after));
            // 局部变量以引入它的位置比较，两份语法各自编号。
            let binder = |places: &BTreeMap<NodeId, String>, node: Option<NodeId>| {
                node.map(|node| places.get(&node).cloned())
            };
            let fresh = names(&own).into_iter().filter(|(node, _)| node.0 > limit);
            for (node, name) in fresh {
                let found = written.get(&from[&node]);
                let found = found.filter(|(_, other)| *other == name);
                let same = found
                    .is_some_and(|(at, _)| binder(&from, first(node)) == binder(&to, last(*at)));
                if !same {
                    return Err(format!(
                        "{} 新写的体引用 {name}，另一份变更改了声明头中的名字，组合后含义不同，请在同一批编辑中提交",
                        key(id)
                    ));
                }
            }
        }
        Ok(())
    }
}

impl Addition {
    /// 函数最近一次重新引入时的声明。
    pub(super) fn signed(file: &File, decl: &Decl, batch: String) -> Check<Self> {
        let state_args = state_arguments(file, decl)?;
        Ok(Self::function(decl.clone(), file.nodes, batch, state_args))
    }
}
