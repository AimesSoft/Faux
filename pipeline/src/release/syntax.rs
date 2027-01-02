//! 结构化块的节点号只在该块内有效。移入另一个声明时先分配新号，
//! 再在目标的参数、局部变量、控制流和类型环境中重新解析绑定。
use super::*;
use ast::{Advice, Block, DeclKind, Expr, ExprKind, File, NodeId, Stmt, StmtKind, Type};

pub(super) fn empty(pkg: &str) -> File {
    ast::File {
        module: pkg.split('.').map(str::to_owned).collect(),
        implicit: false,
        domain: "sim".into(),
        uses: vec![],
        forms: vec![],
        applications: vec![],
        nodes: 0,
        state_args: Default::default(),
        decls: vec![],
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct EditableBody {
    pub(super) block: Block,
    #[serde(default)]
    state_args: Vec<(NodeId, Type)>,
    // 单独解析文本时根块最后编号。保留相对编号，使预检的未命名位置及旧变更可复现。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    relative: bool,
}

#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub(super) enum Input {
    Implicit { default: bool },
    Required { required: bool },
    Text(String),
    Structured(EditableBody),
}

// AST 线协议的 id 均是文件内定义，只有 Site::Node 是另一份文件里的目标号。
// 语法树中同号复用会破坏类型与名称解析对节点的唯一索引。
pub(super) fn nodes(value: &mut Value, visit: &mut impl FnMut(NodeId, bool) -> Check<NodeId>) -> Check<()> {
    match value {
        Value::Object(fields) => {
            // 状态根的类型实参只允许附着到名字或限定名。其余节点
            // （包括绑定、类型和语句）不会进入名称解析器的表达式检查。
            let path = fields
                .get("kind")
                .is_some_and(|kind| kind.get("Name").is_some() || kind.get("Field").is_some());
            if let Some(id) = fields.get_mut("id") {
                let number: NodeId =
                    serde_json::from_value(id.clone()).map_err(|e| e.to_string())?;
                if number.0 == 0 {
                    return Err("节点号必须为正".into());
                }
                *id = json!(visit(number, path)?);
            }
            for (key, value) in fields {
                if key == "Node" && value.get("whole").is_some() {
                    continue;
                }
                if matches!(
                    key.as_str(),
                    "name"
                        | "module"
                        | "path"
                        | "target"
                        | "callee"
                        | "iface"
                        | "stage"
                        | "registry"
                        | "scrutinee"
                        | "ty"
                        | "was"
                ) && let Value::Array(path) = value
                    && (path.is_empty()
                        || path
                            .iter()
                            .any(|name| name.as_str().is_none_or(str::is_empty)))
                {
                    return Err(format!("语法中的路径为空或无效：{key}"));
                }
                nodes(value, visit)?;
            }
        }
        Value::Array(items) => {
            for item in items {
                nodes(item, visit)?;
            }
        }
        _ => {}
    }
    Ok(())
}

// impl 展开的每个方法都带一份相同的常量形参类型。解析时这些类型共享 Arc，
// 归档后成为独立对象。先核对归属和完整类型，再只在实现声明中计入这些节点。
fn shared_method_types(file: &File, tree: &mut Value) -> Check<()> {
    let mut owners = BTreeMap::new();
    for decl in &file.decls {
        let DeclKind::Impl {
            name,
            generics,
            methods,
            ..
        } = &decl.kind
        else {
            continue;
        };
        for (method, symbol) in methods {
            if *symbol != format!("{name}.{method}")
                || owners.insert(symbol, (name, generics)).is_some()
            {
                return Err(format!("实现方法身份不符或重复：{symbol}"));
            }
        }
    }
    for (index, decl) in file.decls.iter().enumerate() {
        let DeclKind::Routine(routine) = &decl.kind else {
            continue;
        };
        let Some(owner) = &routine.implementation else {
            continue;
        };
        let [symbol] = routine.name.as_slice() else {
            return Err("实现方法名称不符".into());
        };
        let (_, params) = owners
            .remove(symbol)
            .filter(|(name, _)| *name == owner)
            .ok_or_else(|| format!("实现方法缺少对应声明：{symbol}"))?;
        let expected = params
            .iter()
            .filter_map(|(name, ty, _)| Some((name, ty.as_ref()?)))
            .collect::<Vec<_>>();
        let bounds = params
            .iter()
            .flat_map(|(name, _, bounds)| bounds.iter().map(move |path| (name, path)));
        let types = &mut tree["decls"][index]["kind"]["Routine"]["const_generics"];
        if *types != json!(expected)
            || !routine
                .generics
                .iter()
                .eq(params.iter().map(|(name, _, _)| name))
            || !routine
                .bounds
                .iter()
                .map(|(name, path)| (name, path))
                .eq(bounds)
        {
            return Err(format!("实现方法的泛型约束或常量形参类型不符：{symbol}"));
        }
        *types = Value::Null;
    }
    if let Some((symbol, _)) = owners.first_key_value() {
        return Err(format!("实现方法缺失：{symbol}"));
    }
    Ok(())
}

/// 已删除的声明留下的空位。它没有原文，位置一律为零。
pub(super) fn removed() -> ast::Decl {
    ast::Decl {
        pos: Pos { line: 0, col: 0 },
        was: None,
        private: false,
        external: false,
        kind: DeclKind::Removed,
    }
}

pub(super) fn validate(file: &File) -> Check<()> {
    if !matches!(file.domain.as_str(), "sim" | "view" | "gpu" | "any") {
        return Err(format!("未知声明域：{}", file.domain));
    }
    if file
        .applications
        .iter()
        .any(|(at, _)| *at > file.decls.len())
    {
        return Err("声明展开位置越界".into());
    }
    for decl in &file.decls {
        match &decl.kind {
            DeclKind::Routine(routine) if decl.external == routine.body.is_some() => {
                return Err("函数体与外部声明不符".into());
            }
            DeclKind::Patch(patch) if patch.advice.is_empty() => {
                return Err("补丁至少需要一个操作子句".into());
            }
            DeclKind::Removed if json!(decl) != json!(removed()) => {
                return Err("空位不能带有声明的内容".into());
            }
            _ => {}
        }
    }
    let mut used = BTreeSet::new();
    let mut tree = serde_json::to_value(file).map_err(|e| e.to_string())?;
    shared_method_types(file, &mut tree)?;
    nodes(&mut tree, &mut |id, path| {
        if id.0 > file.nodes || !used.insert(id) {
            return Err(format!("节点号重复或越界：{}", id.0));
        }
        if file.state_args.contains_key(&id) && !path {
            return Err(format!("状态实参没有绑定到名字表达式：{}", id.0));
        }
        Ok(id)
    })?;
    if file.state_args.keys().any(|id| !used.contains(id)) {
        return Err("状态实参缺少目标节点".into());
    }
    Ok(())
}

pub(super) fn extract(file: &File, body: &Block) -> EditableBody {
    let mut state_args = vec![];
    faux::walk::block(body, &mut |_| {}, &mut |expr| {
        if let Some(ty) = file.state_args.get(&expr.id) {
            state_args.push((expr.id, ty.clone()));
        }
    });
    EditableBody {
        relative: false,
        block: body.clone(),
        state_args,
    }
}

pub(super) fn parsed_body(text: &str, target: &str) -> Check<EditableBody> {
    let mut file = empty(&batch::target(target)?.pkg);
    let block =
        faux::parse_replacement(text, &mut file).map_err(|why| format!("{target}:{why}"))?;
    let mut body = extract(&file, &block);
    body.relative = true;
    Ok(body)
}

pub(super) fn application<'a>(file: &'a File, id: &Id) -> Option<&'a ast::Application> {
    // 无体登记的名字只是表内键，可以与另一张表的回调或普通函数同名。
    file.applications.iter().find_map(|(_, app)| {
        (app.routine.body.is_some() && app.routine.name.join(".") == id.name).then_some(app)
    })
}

pub(super) fn routine<'a>(file: &'a File, id: &Id) -> Option<&'a ast::Routine> {
    if id.derivation().is_some() {
        return None;
    }
    file.decls
        .iter()
        .find_map(|decl| match &decl.kind {
            DeclKind::Routine(routine) if routine.name.join(".") == id.name => Some(routine),
            _ => None,
        })
        .or_else(|| application(file, id).map(|app| &app.routine))
}

// 一个补丁的子句共用源码声明名，第二条起的发布身份带 @序号。
// 在原声明里按节点号定位，不能把所有匿名函数归到第一条子句。
pub(super) fn root(file: &File, id: &Id) -> Id {
    let mut owner = id;
    while let Some(derived) = owner.derivation() {
        owner = &derived.owner;
    }
    if let Some(patch) = file.decls.iter().find_map(|d| match &d.kind {
        DeclKind::Patch(patch) if patch.name == owner.name => Some(patch),
        _ => None,
    }) {
        for (i, advice) in patch.advice.iter().enumerate().skip(1) {
            if advice.body().and_then(|block| lambda(block, id)).is_some() {
                return Id::named(owner.pkg.clone(), format!("{}@{}", owner.name, i + 1));
            }
        }
    }
    owner.clone()
}

/// 标签、空的 with、取位置和取位置时的 move 不产生节点，结果就是里面的表达式。
pub(super) fn transparent(expr: &Expr) -> Option<&Expr> {
    match &expr.kind {
        ExprKind::Labeled { inner, .. } => Some(inner),
        ExprKind::Update { base, fields } if fields.is_empty() => Some(base),
        ExprKind::Unary { op: ast::UnOp::Place | ast::UnOp::Move, operand } => Some(operand),
        _ => None,
    }
}

fn lambda<'a>(block: &'a Block, id: &Id) -> Option<&'a Block> {
    let derived = id.derivation()?;
    let block = if derived.owner.derivation().is_some() {
        lambda(block, &derived.owner)?
    } else {
        block
    };
    let node = derived.node.strip_prefix('e')?.parse::<u32>().ok()?;
    let mut found = None;
    faux::walk::scope(block, &mut |_| {}, &mut |expr| {
        if expr.id.0 == node
            && let ExprKind::Lambda { body, .. } = &expr.kind
        {
            found = Some(body);
        }
    });
    found
}

impl EditableBody {
    pub(super) fn nested(&self, id: &Id) -> Option<EditableBody> {
        let block = lambda(&self.block, id)?;
        let mut nodes = BTreeSet::new();
        faux::walk::block(block, &mut |_| {}, &mut |expr| {
            nodes.insert(expr.id);
        });
        Some(Self {
            relative: false,
            block: block.clone(),
            state_args: self
                .state_args
                .iter()
                .filter(|(node, _)| nodes.contains(node))
                .cloned()
                .collect(),
        })
    }
}

pub(super) fn expression_lambda<'a>(expr: &'a Expr, id: &Id) -> Option<&'a Block> {
    let node = id
        .derivation()?
        .node
        .strip_prefix('e')?
        .parse::<u32>()
        .ok()?;
    let mut found = None;
    faux::walk::expr(expr, &mut |_| {}, &mut |item| {
        if item.id.0 == node
            && let ExprKind::Lambda { body, .. } = &item.kind
        {
            found = Some(body);
        }
    });
    found
}

pub(super) fn condition<'a>(file: &'a File, id: &Id) -> Option<&'a Expr> {
    let (name, _) = revision::clause(&id.name);
    file.decls.iter().find_map(|d| match &d.kind {
        DeclKind::Patch(patch) if patch.name == name => patch.when.as_ref(),
        _ => None,
    })
}

pub(super) fn condition_lambda<'a>(file: &'a File, id: &Id) -> Option<&'a Block> {
    id.derivation()?;
    expression_lambda(condition(file, &root(file, id))?, id)
}

pub(super) fn argument_lambda<'a>(file: &'a File, id: &Id) -> Option<(&'a str, &'a Block)> {
    id.derivation()?;
    let routine = routine(file, &root(file, id))?;
    routine.params.iter().find_map(|param| {
        Some((
            param.binder.name.as_str(),
            expression_lambda(param.default.as_ref()?, id)?,
        ))
    })
}

impl Release {
    // 同一类型的各成员共用声明身份。扩展成员的声明和引入它的源码还可能
    // 分属不同的包。按表达式内唯一的节点号恢复真正可以修订的成员。
    fn member_lambda<'a>(&self, file: &'a File, id: &Id) -> Option<(Id, &'a Block)> {
        id.derivation()?;
        let declared = |d: &ast::Decl| match &d.kind {
            DeclKind::Record { name, .. } | DeclKind::Enum { name, .. } => *name == id.name,
            _ => false,
        };
        if !id.name.starts_with("$extend.") && !file.decls.iter().any(declared) {
            return None;
        }
        self.fields().into_values().find_map(|field| {
            if self.modules()[field.package].pkg != id.pkg {
                return None;
            }
            Some((field.id(), expression_lambda(field.expression(file)?, id)?))
        })
    }

    pub(super) fn closure_owner(&self, file: &File, id: &Id) -> Id {
        self.member_lambda(file, id)
            .map_or_else(|| root(file, id), |(owner, _)| owner)
    }

    pub(super) fn body<'a>(&self, file: &'a File, id: &Id) -> Option<&'a Block> {
        if id.derivation().is_some() {
            let root = root(file, id);
            return self
                .body(file, &root)
                .and_then(|outer| lambda(outer, id))
                .or_else(|| argument_lambda(file, id).map(|(_, block)| block))
                .or_else(|| condition_lambda(file, id))
                .or_else(|| self.member_lambda(file, id).map(|(_, block)| block))
                .or_else(|| self.form_lambda(file, id).map(|(_, block)| block))
                .or_else(|| expression_lambda(self.value_expression(file, &root)?, id));
        }
        let (name, number) = revision::clause(&id.name);
        file.decls
            .iter()
            .find_map(|decl| match &decl.kind {
                DeclKind::Routine(routine) if routine.name.join(".") == id.name => {
                    routine.body.as_ref()
                }
                DeclKind::Generate { name, body, .. } if name == &id.name => Some(body),
                DeclKind::Patch(patch) if patch.name == name => patch.advice.get(number)?.body(),
                _ => None,
            })
            .or_else(|| application(file, id)?.routine.body.as_ref())
    }
}

pub(super) fn single_expression(body: &Block) -> bool {
    matches!(
        body.stmts.as_slice(),
        [Stmt {
            label: None,
            kind: StmtKind::Expr(_),
            ..
        }]
    )
}

pub(super) fn expression_block(file: &File, expr: &Expr) -> Check<Block> {
    // 写回表达式时会剥掉单表达式块。若原表达式本身就是这样的块，
    // 仍须再包一层，才能区分 x 和 { x } 并保留内部的块节点。
    if let ExprKind::Block(body) = &expr.kind
        && !single_expression(body)
    {
        return Ok(body.clone());
    }
    let pos = expr.pos;
    // 对外单独传递的块以其自身为编号范围。其他体新增节点，不能改变这里的
    // 包装块或其中匿名函数的来源。
    // 状态实参的类型节点不在表达式树中，却随这个块一起导出。
    let mut types = vec![];
    if !file.state_args.is_empty() {
        faux::walk::expr(expr, &mut |_| {}, &mut |e| {
            if let Some(ty) = file.state_args.get(&e.id) {
                types.push(ty);
            }
        });
    }
    let mut used = BTreeSet::new();
    let mut tree = serde_json::to_value((expr, types)).map_err(|e| e.to_string())?;
    nodes(&mut tree, &mut |id, _| {
        used.insert(id);
        Ok(id)
    })?;
    let mut fresh = (1..=u32::MAX).map(NodeId).filter(|id| !used.contains(id));
    let mut id = || fresh.next().ok_or("节点号耗尽");
    Ok(Block {
        id: id()?,
        pos,
        stmts: vec![Stmt {
            id: id()?,
            pos,
            label: None,
            kind: StmtKind::Expr(expr.clone()),
        }],
    })
}

pub(super) fn expression<'a>(file: &'a File, id: &Id) -> Option<&'a Expr> {
    if id.derivation().is_some() {
        return None;
    }
    let (name, number) = revision::clause(&id.name);
    file.decls.iter().find_map(|decl| match &decl.kind {
        DeclKind::Const { name, value, .. }
        | DeclKind::State {
            name,
            value: Some(value),
            ..
        } if name == &id.name => Some(value),
        DeclKind::Patch(patch) if patch.name == name => match patch.advice.get(number)? {
            Advice::Adjust { amount, .. } => Some(amount),
            _ => None,
        },
        _ => None,
    })
}

pub(super) fn state(file: &File, id: &Id) -> Option<usize> {
    if id.derivation().is_some() {
        return None;
    }
    file.decls
        .iter()
        .position(|decl| matches!(&decl.kind, DeclKind::State { name, .. } if name == &id.name))
}

impl Release {
    // 先找发射出的取值声明，再按目标节点回到展开前的 define。
    // 声明形式生成的登记没有独立的 define，其体仍在原应用上。
    pub(super) fn entry_index(&self, file: &File, id: &Id) -> Option<usize> {
        let target = self.entry_values.get(id)?;
        file.decls.iter().position(
            |d| matches!(&d.kind, DeclKind::Define(define) if define.target.id == *target),
        )
    }

    pub(super) fn value_expression<'a>(&self, file: &'a File, id: &Id) -> Option<&'a Expr> {
        match self.entry_index(file, id).map(|i| &file.decls[i].kind) {
            Some(DeclKind::Define(registration)) => Some(&registration.value),
            _ => expression(file, id),
        }
    }

    pub(super) fn editable_body(&self, file: &File, id: &Id) -> Check<Option<EditableBody>> {
        if let Some(body) = self.body(file, id) {
            return Ok(Some(extract(file, body)));
        }
        self.value_expression(file, id)
            .map(|expr| expression_block(file, expr).map(|b| extract(file, &b)))
            .transpose()
    }

    // default 由声明类型与字段默认值共同决定，不能把它折叠成一次读取到的具体值。
    pub(super) fn published_body(&self, file: &File, id: &Id) -> Check<Value> {
        if let Some(body) = self.editable_body(file, id)? {
            Ok(json!(body))
        } else if state(file, id).is_some() {
            Ok(json!({"default":true}))
        } else {
            Ok(Value::Null)
        }
    }
}
impl Input {
    pub(super) fn insert(&self, file: &mut File, target: &str) -> Check<Block> {
        match self {
            Input::Implicit { .. } => Err(format!("{target}: 只有状态根可以改为 default")),
            Input::Required { .. } => Err(format!("{target}: 只有记录字段可以改为必填")),
            // 兼容旧版已保存的文本变更。新变更编制时已固定为结构化块。
            Input::Text(text) => {
                faux::parse_replacement(text, file).map_err(|e| format!("{target}:{e}"))
            }
            Input::Structured(body) => {
                let mut tree = serde_json::to_value(body).map_err(|e| e.to_string())?;
                let mut mapped = BTreeMap::new();
                let offset = file.nodes;
                nodes(&mut tree, &mut |old, _| {
                    let next = if body.relative {
                        if old.0 > body.block.id.0 {
                            return Err(format!("相对节点号越界：{}", old.0));
                        }
                        offset.checked_add(old.0)
                    } else {
                        file.nodes.checked_add(1)
                    };
                    let new = NodeId(next.filter(|n| *n < u32::MAX).ok_or("节点号耗尽")?);
                    file.nodes = file.nodes.max(new.0);
                    if mapped.insert(old, new).is_some() {
                        return Err(format!("节点号重复：{}", old.0));
                    }
                    Ok(new)
                })?;
                let result: EditableBody =
                    serde_json::from_value(tree).map_err(|e| e.to_string())?;
                for (id, ty) in result.state_args {
                    let destination = *mapped.get(&id).ok_or("状态实参引用不存在的节点")?;
                    if file.state_args.insert(destination, ty).is_some() {
                        return Err("同一位置的状态实参重复".into());
                    }
                }
                let restored = extract(file, &result.block);
                if restored.state_args.len() != body.state_args.len() {
                    return Err("状态实参没有绑定到表达式".into());
                }
                Ok(result.block)
            }
        }
    }
}
