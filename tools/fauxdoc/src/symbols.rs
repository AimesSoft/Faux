use crate::source::{Source, extract_define_registry_path, format_expr, format_mode, format_type_plain, is_unit};
use faux::{
    ast::{
        Application, Decl, DeclKind, Expr, ExprKind, File, Form, GenericParams, Imported, Record,
        RoutineKind, Type, Use,
    },
    lexer::{self, Pos, Tok, Token},
    parser,
};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DeclCategory {
    Interface,
    Struct,
    UniqueStruct,
    Enum,
    Impl,
    Registry,
    Const,
    State,
    Stage,
    Fn,
    Task,
    Action,
    Generate,
    Form,
    Entry,
    Define,
    Extend,
    Patch,
}

impl DeclCategory {
    pub const ALL: &'static [DeclCategory] = &[
        DeclCategory::Interface,
        DeclCategory::Struct,
        DeclCategory::UniqueStruct,
        DeclCategory::Enum,
        DeclCategory::Impl,
        DeclCategory::Registry,
        DeclCategory::Const,
        DeclCategory::State,
        DeclCategory::Stage,
        DeclCategory::Fn,
        DeclCategory::Task,
        DeclCategory::Action,
        DeclCategory::Generate,
        DeclCategory::Form,
        DeclCategory::Entry,
        DeclCategory::Define,
        DeclCategory::Extend,
        DeclCategory::Patch,
    ];

    pub fn label(self) -> &'static str {
        match self {
            DeclCategory::Interface => "接口",
            DeclCategory::Struct => "结构",
            DeclCategory::UniqueStruct => "唯一结构",
            DeclCategory::Enum => "枚举",
            DeclCategory::Impl => "接口实现",
            DeclCategory::Registry => "注册表",
            DeclCategory::Const => "常量",
            DeclCategory::State => "模块状态",
            DeclCategory::Stage => "数据阶段",
            DeclCategory::Fn => "函数",
            DeclCategory::Task => "任务",
            DeclCategory::Action => "动作",
            DeclCategory::Generate => "生成器",
            DeclCategory::Form => "声明形式",
            DeclCategory::Entry => "用声明形式登记的条目",
            DeclCategory::Define => "条目定义",
            DeclCategory::Extend => "类型扩展",
            DeclCategory::Patch => "补丁",
        }
    }

    pub fn section_anchor(self) -> &'static str {
        match self {
            DeclCategory::Interface => "section-interface",
            DeclCategory::Struct => "section-struct",
            DeclCategory::UniqueStruct => "section-unique-struct",
            DeclCategory::Enum => "section-enum",
            DeclCategory::Impl => "section-impl",
            DeclCategory::Registry => "section-registry",
            DeclCategory::Const => "section-const",
            DeclCategory::State => "section-var",
            DeclCategory::Stage => "section-stage",
            DeclCategory::Fn => "section-fn",
            DeclCategory::Task => "section-task",
            DeclCategory::Action => "section-action",
            DeclCategory::Generate => "section-generate",
            DeclCategory::Form => "section-form",
            DeclCategory::Entry => "section-entry",
            DeclCategory::Define => "section-define",
            DeclCategory::Extend => "section-extend",
            DeclCategory::Patch => "section-patch",
        }
    }

    pub fn anchor_prefix(self) -> &'static str {
        match self {
            DeclCategory::Interface => "interface",
            DeclCategory::Struct => "struct",
            DeclCategory::UniqueStruct => "unique-struct",
            DeclCategory::Enum => "enum",
            DeclCategory::Impl => "impl",
            DeclCategory::Registry => "registry",
            DeclCategory::Const => "const",
            DeclCategory::State => "var",
            DeclCategory::Stage => "stage",
            DeclCategory::Fn => "fn",
            DeclCategory::Task => "task",
            DeclCategory::Action => "action",
            DeclCategory::Generate => "generate",
            DeclCategory::Form => "form",
            DeclCategory::Entry => "entry",
            DeclCategory::Define => "define",
            DeclCategory::Extend => "extend",
            DeclCategory::Patch => "patch",
        }
    }
}

pub fn slugify(text: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if ch == '_' {
            out.push('_');
            prev_dash = false;
        } else if ch.is_ascii() {
            if !prev_dash && !out.is_empty() {
                out.push('-');
                prev_dash = true;
            }
        } else {
            if !prev_dash && !out.is_empty() {
                out.push('-');
            }
            out.push_str(&format!("u{:x}", ch as u32));
            prev_dash = false;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    if out.is_empty() {
        "item".into()
    } else {
        out
    }
}

/// 类型下标的实现在语法树里把 `impl I<T> for S` 记成目标类型 `(S, T)`；这里还原成 `(S, Some(T))`。
pub fn impl_target<'a>(for_type: &'a Type, store: &Option<Expr>) -> (&'a Type, Option<&'a Type>) {
    match for_type {
        Type::Tuple(items) if store.is_some() => (&items[0], Some(&items[1])),
        _ => (for_type, None),
    }
}

pub fn format_impl_title(
    generics: &GenericParams,
    iface: &[String],
    index: Option<&Type>,
    for_type: &Type,
    name: &str,
) -> String {
    let mut out = String::from("impl");
    if !generics.is_empty() {
        out.push('<');
        for (i, (gname, cty, bounds)) in generics.iter().enumerate() {
            if i > 0 {
                out.push_str(", ");
            }
            if let Some(ty) = cty {
                out.push_str(&format!("const {gname}: {}", format_type_plain(ty)));
            } else {
                out.push_str(gname);
                if !bounds.is_empty() {
                    out.push_str(": ");
                    let b: Vec<_> = bounds.iter().map(|p| p.join(".")).collect();
                    out.push_str(&b.join(" + "));
                }
            }
        }
        out.push('>');
    }
    out.push(' ');
    out.push_str(&iface.join("."));
    if let Some(ty) = index {
        out.push_str(&format!("<{}>", format_type_plain(ty)));
    }
    out.push_str(" for ");
    out.push_str(&format_type_plain(for_type));
    if !name.starts_with("$impl.") {
        out.push_str(" as ");
        out.push_str(name);
    }
    out
}

/// 一项声明在语法树里的位置。声明形式和用它写的条目不在 `file.decls` 里。
#[derive(Clone, Copy)]
pub enum Item {
    Decl(usize),
    Form(usize),
    Entry(usize),
}

pub struct DeclMeta {
    pub item: Item,
    /// 对应在顶层声明序列中的起止 token 下标 `[token_start..token_end)`。
    pub token_start: usize,
    pub token_end: usize,
    pub category: DeclCategory,
    /// 例如 `extern unique struct`、`fn`、`impl` 等语法前缀标签；条目用它的形式名。
    pub kind_keyword: String,
    pub external: bool,
    pub private: bool,
    /// 用于标题、目录和索引展示的名称（不会出现 `$impl.N`）。
    pub display_name: String,
    /// 注册进全局符号表的可引用名称；`extend` / `define` / 匿名 `impl` 为 `None`。
    pub symbol_name: Option<String>,
    pub anchor: String,
}

pub struct ParsedModule {
    pub text: String,
    pub tokens: Vec<Token>,
    pub file: File,
    pub module_name: String,
    pub module_docs: String,
    pub decl_metas: Vec<DeclMeta>,
    /// `impl_internal_name` -> 该 `impl` 内各方法在 `file.decls` 中的下标。
    pub impl_routines: HashMap<String, Vec<usize>>,
}

impl ParsedModule {
    pub fn parse(text: String) -> Result<Self, String> {
        let error = |pos: Pos, msg: String| format!("{}:{}: {msg}", pos.line, pos.col);
        let tokens = lexer::lex(&text).map_err(|err| error(err.pos, err.message))?;
        let file = parser::parse(tokens.clone()).map_err(|err| error(err.pos, err.message))?;
        let source = Source::new(&text);
        let module_name = file.module.join(".");
        let module_docs = tokens
            .iter()
            .find(|token| token.tok != Tok::Newline)
            .map(|token| source.docs(token.pos))
            .unwrap_or_default();

        // 过滤 parser 追加到 file.decls 中的 impl 方法重复条目，仅按 impl_name 索引留作方法签名与跨链元数据。
        let mut top_indices = Vec::new();
        let mut impl_routines: HashMap<String, Vec<usize>> = HashMap::new();
        for (idx, decl) in file.decls.iter().enumerate() {
            if let DeclKind::Routine(routine) = &decl.kind
                && let Some(impl_name) = &routine.implementation
            {
                impl_routines.entry(impl_name.clone()).or_default().push(idx);
                continue;
            }
            top_indices.push(idx);
        }

        let mut items: Vec<(Pos, Item)> = top_indices
            .iter()
            .map(|&idx| (file.decls[idx].pos, Item::Decl(idx)))
            .collect();
        items.extend(file.forms.iter().enumerate().map(|(i, form)| (form.pos, Item::Form(i))));
        items.extend(file.applications.iter().enumerate().map(|(i, (_, app))| (app.pos, Item::Entry(i))));
        items.sort_by_key(|(pos, _)| (pos.line, pos.col));

        let mut starts: Vec<usize> = items
            .iter()
            .map(|(pos, _)| {
                tokens.partition_point(|token| (token.pos.line, token.pos.col) < (pos.line, pos.col))
            })
            .collect();
        starts.push(tokens.len().saturating_sub(1));

        let mut used_anchors: HashMap<String, usize> = HashMap::new();
        let mut decl_metas = Vec::with_capacity(items.len());
        for (pos_in_top, &(_, item)) in items.iter().enumerate() {
            let external = matches!(item, Item::Decl(idx) if file.decls[idx].external);
            let (category, kind_keyword, display_name, symbol_name, base_slug) = match item {
                Item::Decl(idx) => {
                    let (category, keyword, display, symbol, slug) = classify_decl(&file.decls[idx]);
                    (category, keyword.to_string(), display, symbol, slug)
                }
                Item::Form(idx) => {
                    let name = &file.forms[idx].name;
                    (DeclCategory::Form, "form".into(), name.clone(), Some(name.clone()), name.clone())
                }
                Item::Entry(idx) => {
                    let app = &file.applications[idx].1;
                    let name = &app.routine.name[0];
                    // 带块的条目同时是一个同名函数，可以按名字引用；不带块的只是注册表里的一项。
                    let symbol = app.routine.body.is_some().then(|| name.clone());
                    (DeclCategory::Entry, app.form.clone(), name.clone(), symbol, name.clone())
                }
            };
            let prefix = match item {
                Item::Entry(_) => slugify(&kind_keyword),
                _ => category.anchor_prefix().to_string(),
            };
            let raw_anchor = format!("{prefix}-{}", slugify(&base_slug));
            let count = used_anchors.entry(raw_anchor.clone()).or_insert(0);
            *count += 1;
            let anchor = if *count == 1 {
                raw_anchor
            } else {
                format!("{raw_anchor}-{}", *count)
            };
            decl_metas.push(DeclMeta {
                item,
                token_start: starts[pos_in_top],
                token_end: starts[pos_in_top + 1],
                category,
                kind_keyword,
                external,
                private: matches!(item, Item::Decl(idx) if file.decls[idx].private),
                display_name,
                symbol_name,
                anchor,
            });
        }

        Ok(Self {
            text,
            tokens,
            file,
            module_name,
            module_docs,
            decl_metas,
            impl_routines,
        })
    }
}

fn classify_decl(
    decl: &Decl,
) -> (DeclCategory, &'static str, String, Option<String>, String) {
    match &decl.kind {
        DeclKind::Record { flavor, name, .. } => match flavor {
            Record::Struct => (
                DeclCategory::Struct,
                if decl.external { "extern struct" } else { "struct" },
                name.clone(),
                Some(name.clone()),
                name.clone(),
            ),
            Record::Unique => (
                DeclCategory::UniqueStruct,
                if decl.external {
                    "extern unique struct"
                } else {
                    "unique struct"
                },
                name.clone(),
                Some(name.clone()),
                name.clone(),
            ),
            Record::Component | Record::Event => {
                unreachable!("组件和事件由接口实现标明，语法分析只产生普通结构")
            }
        },
        DeclKind::Enum { name, .. } => (
            DeclCategory::Enum,
            "enum",
            name.clone(),
            Some(name.clone()),
            name.clone(),
        ),
        DeclKind::Interface { name, .. } => (
            DeclCategory::Interface,
            "interface",
            name.clone(),
            Some(name.clone()),
            name.clone(),
        ),
        DeclKind::Impl {
            name,
            generics,
            iface,
            for_type,
            store,
            ..
        } => {
            let (owner, index) = impl_target(for_type, store);
            let explicit_name = (!name.starts_with("$impl.")).then(|| name.clone());
            let title = format_impl_title(generics, iface, index, owner, name);
            let base_slug = if let Some(alias) = &explicit_name {
                alias.clone()
            } else {
                format!("{}-for-{}", iface.join("-"), format_type_plain(owner))
            };
            (DeclCategory::Impl, "impl", title, explicit_name, base_slug)
        }
        DeclKind::Registry { name, .. } => (
            DeclCategory::Registry,
            "registry",
            name.clone(),
            Some(name.clone()),
            name.clone(),
        ),
        DeclKind::Stage { name, .. } => (
            DeclCategory::Stage,
            "stage",
            name.clone(),
            Some(name.clone()),
            name.clone(),
        ),
        DeclKind::Phase { .. } => unreachable!("阶段由库的声明形式写出，语法分析不单独产生"),
        DeclKind::Removed => unreachable!("空位只出现在归档的语法里"),
        DeclKind::Define(define) => {
            let target = format_expr(&define.target);
            (DeclCategory::Define, "define", target.clone(), None, target)
        }
        DeclKind::Generate { name, .. } => (
            DeclCategory::Generate,
            "generate",
            name.clone(),
            Some(name.clone()),
            name.clone(),
        ),
        DeclKind::Const { name, .. } => (
            DeclCategory::Const,
            "const",
            name.clone(),
            Some(name.clone()),
            name.clone(),
        ),
        DeclKind::State { name, .. } => (
            DeclCategory::State,
            "var",
            name.clone(),
            Some(name.clone()),
            name.clone(),
        ),
        DeclKind::Routine(routine) => {
            let full = routine.name.join(".");
            let (cat, kw) = match routine.flavor {
                RoutineKind::Fn => (
                    DeclCategory::Fn,
                    if decl.external { "extern fn" } else { "fn" },
                ),
                RoutineKind::Task => (DeclCategory::Task, "task"),
                RoutineKind::Action => (DeclCategory::Action, "action"),
                RoutineKind::System => unreachable!("系统由库的声明形式写出，语法分析不单独产生"),
            };
            (cat, kw, full.clone(), Some(full.clone()), full)
        }
        DeclKind::Extend { target, .. } => {
            let t = target.join(".");
            (DeclCategory::Extend, "extend", t.clone(), None, t)
        }
        DeclKind::Patch(patch) => (
            DeclCategory::Patch,
            "patch",
            patch.name.clone(),
            Some(patch.name.clone()),
            patch.name.clone(),
        ),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SymbolTarget {
    private: bool,
    pub module: String,
    pub anchor: String,
    pub name: String,
}

#[derive(Clone, Debug)]
pub struct ImplRecord {
    pub module: String,
    pub anchor: String,
    pub title: String,
    pub for_type_text: String,
    pub for_type_target: Option<SymbolTarget>,
}

/// 一个类型实现的一个接口。
#[derive(Clone, Debug)]
pub struct Implemented {
    pub module: String,
    pub anchor: String,
    /// 接口连同类型下标实参，例如 `TypeIndex<T>`。
    pub iface_text: String,
    /// 标准游戏库给这个接口的含义。
    pub role: Option<&'static str>,
}

/// `(模块名, 名字)`。
type Key = (String, String);

/// 一种声明形式：它登记到哪个注册表，各子句引用哪个注册表的编号。
struct FormSchema {
    registry: Key,
    clauses: HashMap<String, Key>,
    field_types: HashMap<String, String>,
}

pub struct SymbolIndex {
    pub modules: BTreeSet<String>,
    pub by_module: BTreeMap<String, BTreeMap<String, SymbolTarget>>,
    unique_global: HashMap<String, Option<SymbolTarget>>,
    /// `(iface_module, iface_name)` -> 实现列表。
    pub impls_by_interface: BTreeMap<(String, String), Vec<ImplRecord>>,
    /// `(类型所在模块, 类型名)` -> 它实现的接口。
    implemented: HashMap<Key, Vec<Implemented>>,
    /// 没有给出运行器时按标准库导入解释，给出替代模块时遵循该模块的实际契约。
    column_roles: HashMap<&'static str, &'static str>,
    forms: HashMap<Key, FormSchema>,
    /// 注册表 -> 条目名 -> 登记它的各处。
    entries: HashMap<Key, HashMap<String, Vec<SymbolTarget>>>,
}

/// 按各声明所在模块解析路径，最后把字段类型链接写回声明形式所在的页面。
fn form_schema(
    modules: &BTreeMap<&str, &ParsedModule>,
    index: &SymbolIndex,
    parsed: &ParsedModule,
    form: &Form,
) -> Option<FormSchema> {
    let ctx = LinkContext::new(index, &parsed.module_name, &parsed.file.uses);
    let registry = ctx.resolve_path(&form.registry)?;
    let table = modules.get(registry.module.as_str())?;
    let entry = table.file.decls.iter().find_map(|decl| match &decl.kind {
        DeclKind::Registry { name, entry: Type::Named { path, .. } } if name == &registry.name => Some(path),
        _ => None,
    })?;
    let mut schema = FormSchema {
        registry: (registry.module, registry.name),
        clauses: HashMap::new(),
        field_types: HashMap::new(),
    };
    let table_ctx = LinkContext::new(index, &table.module_name, &table.file.uses);
    // 输入可以只有注册表，没有条目记录的源码；此时仍为登记保留到注册表的链接。
    let Some(record) = table_ctx.resolve_path(entry) else { return Some(schema) };
    let owner = modules.get(record.module.as_str())?;
    let Some(fields) = owner.file.decls.iter().find_map(|decl| match &decl.kind {
        DeclKind::Record { name, fields, .. } if name == &record.name => Some(fields),
        _ => None,
    }) else { return Some(schema) };
    let mut ctx = LinkContext::new(index, &owner.module_name, &owner.file.uses);
    ctx.output_module = &parsed.module_name;
    for (clause, field) in &form.fields {
        let Some(field) = fields.iter().find(|f| &f.name == field) else { continue };
        schema.field_types.insert(field.name.clone(), ctx.render_type(&field.ty));
        let ty = match &field.ty {
            Type::Array(item) => item.as_ref(),
            ty => ty,
        };
        if let Type::Named { path, args, .. } = ty
            && path == &["Id"]
            && let [Type::Named { path, .. }] = args.as_slice()
            && let Some(target) = ctx.resolve_path(path)
        {
            schema.clauses.insert(clause.clone(), (target.module, target.name));
        }
    }
    Some(schema)
}

impl SymbolIndex {
    pub fn build(modules: &[ParsedModule]) -> Self {
        let mut mod_set = BTreeSet::new();
        let mut by_module: BTreeMap<String, BTreeMap<String, SymbolTarget>> = BTreeMap::new();
        let mut unique_global: HashMap<String, Option<SymbolTarget>> = HashMap::new();

        for parsed in modules {
            mod_set.insert(parsed.module_name.clone());
            let mod_entry = by_module.entry(parsed.module_name.clone()).or_default();
            for meta in &parsed.decl_metas {
                if let Some(sym_name) = &meta.symbol_name {
                    let target = SymbolTarget {
                        private: meta.private,
                        module: parsed.module_name.clone(),
                        anchor: meta.anchor.clone(),
                        name: sym_name.clone(),
                    };
                    mod_entry.entry(sym_name.clone()).or_insert_with(|| target.clone());
                    if meta.private { continue; }
                    unique_global
                        .entry(sym_name.clone())
                        .and_modify(|slot| *slot = None)
                        .or_insert(Some(target));
                }
            }
        }

        let runner = modules.iter().find(|m| m.module_name == "std.game");
        let column_roles = [("Component", "组件"), ("Event", "事件")]
            .into_iter()
            .filter(|(name, _)| runner.is_none_or(|m| faux::library::column_role(&m.file, name).is_some()))
            .collect();
        let mut index = Self {
            modules: mod_set,
            by_module,
            unique_global,
            impls_by_interface: BTreeMap::new(),
            implemented: HashMap::new(),
            column_roles,
            forms: HashMap::new(),
            entries: HashMap::new(),
        };

        let sources = modules.iter().map(|m| (m.module_name.as_str(), m)).collect();
        for parsed in modules {
            for form in &parsed.file.forms {
                if let Some(schema) = form_schema(&sources, &index, parsed, form) {
                    index.forms.insert((parsed.module_name.clone(), form.name.clone()), schema);
                }
            }
        }
        index.collect_entries(modules);

        // 第二遍：解析所有 `impl Iface for Target`，建立接口到实现的反向索引。
        for parsed in modules {
            for meta in &parsed.decl_metas {
                if let Item::Decl(decl_index) = meta.item
                    && let DeclKind::Impl {
                        generics,
                        iface,
                        for_type,
                        store,
                        ..
                    } = &parsed.file.decls[decl_index].kind
                {
                    let (owner, type_index) = impl_target(for_type, store);
                    let generic_names: HashSet<String> =
                        generics.iter().map(|(n, _, _)| n.clone()).collect();
                    let ctx = LinkContext::new(&index, &parsed.module_name, &parsed.file.uses)
                        .with_generics(generic_names);
                    let for_type_target = match owner {
                        Type::Named { path, .. } => ctx.resolve_path(path),
                        _ => None,
                    };
                    let implemented = Implemented {
                        module: parsed.module_name.clone(),
                        anchor: meta.anchor.clone(),
                        iface_text: match type_index {
                            Some(ty) => format!("{}<{}>", iface.join("."), format_type_plain(ty)),
                            None => iface.join("."),
                        },
                        role: ctx.game_role(iface),
                    };
                    let iface_target = ctx.resolve_path(iface);
                    if let Some(target) = &for_type_target {
                        index
                            .implemented
                            .entry((target.module.clone(), target.name.clone()))
                            .or_default()
                            .push(implemented);
                    }
                    if let Some(iface_target) = iface_target {
                        index
                            .impls_by_interface
                            .entry((iface_target.module, iface_target.name))
                            .or_default()
                            .push(ImplRecord {
                                module: parsed.module_name.clone(),
                                anchor: meta.anchor.clone(),
                                title: meta.display_name.clone(),
                                for_type_text: format_type_plain(owner),
                                for_type_target,
                            });
                    }
                }
            }
        }

        for list in index.impls_by_interface.values_mut() {
            list.sort_by(|a, b| (&a.module, &a.anchor).cmp(&(&b.module, &b.anchor)));
        }

        index
    }

    /// 收集各注册表的条目：用声明形式写的，以及直接写 `define R.x` 的。
    fn collect_entries(&mut self, modules: &[ParsedModule]) {
        let mut found = vec![];
        for parsed in modules {
            let ctx = LinkContext::new(self, &parsed.module_name, &parsed.file.uses);
            for meta in &parsed.decl_metas {
                let (registry, name) = match meta.item {
                    Item::Entry(idx) => {
                        let app = &parsed.file.applications[idx].1;
                        let Some(schema) = ctx.form(&app.form) else { continue };
                        (schema.registry.clone(), app.routine.name[0].clone())
                    }
                    Item::Decl(idx) => {
                        let DeclKind::Define(define) = &parsed.file.decls[idx].kind else { continue };
                        let ExprKind::Field { name, .. } = &define.target.kind else { continue };
                        let Some(registry) = extract_define_registry_path(&define.target)
                            .and_then(|path| ctx.resolve_path(&path))
                        else {
                            continue;
                        };
                        ((registry.module, registry.name), name.clone())
                    }
                    Item::Form(_) => continue,
                };
                let target = SymbolTarget {
                    private: false,
                    module: parsed.module_name.clone(),
                    anchor: meta.anchor.clone(),
                    name: name.clone(),
                };
                found.push((registry, name, target));
            }
        }
        for (registry, name, target) in found {
            self.entries.entry(registry).or_default().entry(name).or_default().push(target);
        }
    }

    /// 某个类型实现的接口。
    pub fn implemented_by(&self, module: &str, name: &str) -> &[Implemented] {
        self.implemented
            .get(&(module.to_string(), name.to_string()))
            .map_or(&[], Vec::as_slice)
    }

    pub fn impls_for(&self, module: &str, interface_name: &str) -> &[ImplRecord] {
        self.impls_by_interface
            .get(&(module.to_string(), interface_name.to_string()))
            .map_or(&[], Vec::as_slice)
    }

    pub fn href(from_module: &str, target: &SymbolTarget) -> String {
        if from_module == target.module {
            format!("#{}", target.anchor)
        } else {
            format!("{}.md#{}", target.module, target.anchor)
        }
    }
}

pub struct LinkContext<'a> {
    index: &'a SymbolIndex,
    current_module: &'a str,
    output_module: &'a str,
    uses: &'a [Use],
    local_generics: HashSet<String>,
}

enum Binding {
    Member(String),
    Module(String),
}

const RUNNER: &str = "std.game";

impl<'a> LinkContext<'a> {
    pub fn new(index: &'a SymbolIndex, current_module: &'a str, uses: &'a [Use]) -> Self {
        Self {
            index,
            current_module,
            output_module: current_module,
            uses,
            local_generics: HashSet::new(),
        }
    }

    pub fn with_generics(mut self, generics: HashSet<String>) -> Self {
        self.local_generics = generics;
        self
    }

    fn lookup_in_module(&self, module: &str, name: &str) -> Option<SymbolTarget> {
        let target = self.index.by_module.get(module)?.get(name)?;
        (!target.private || module == self.current_module).then(|| target.clone())
    }

    /// `name` 是否由 `use` 从 `module` 引入。
    fn imported(&self, module: &str, name: &str) -> bool {
        self.uses.iter().any(|u| match &u.names {
            Imported::All => u.path.join(".") == module,
            Imported::Some(names) => u.path.join(".") == module && names.iter().any(|n| n == name),
            Imported::Itself => {
                u.path.last().is_some_and(|last| last == name)
                    && u.path[..u.path.len() - 1].join(".") == module
            }
        })
    }

    // 与解析器一致，同名点名引入最后一项生效，然后才是本模块和按顺序查找的通配引入。
    // 文档输入可以省略标准调度库，此时保留对其标记接口的归属，不链接其他同名声明。
    fn binding(&self, name: &str) -> Option<Binding> {
        for u in self.uses.iter().rev() {
            match &u.names {
                Imported::Some(names) if names.iter().any(|n| n == name) => {
                    return Some(Binding::Member(u.path.join(".")));
                }
                Imported::Itself if u.path.last().is_some_and(|last| last == name) => {
                    let module = u.path.join(".");
                    if self.index.modules.contains(&module)
                        || module == RUNNER && self.lookup_in_module("std", "game").is_none()
                    {
                        return Some(Binding::Module(module));
                    }
                    return Some(Binding::Member(u.path[..u.path.len() - 1].join(".")));
                }
                _ => {}
            }
        }
        if self.lookup_in_module(self.current_module, name).is_some() {
            return Some(Binding::Member(self.current_module.to_owned()));
        }
        for u in self.uses {
            if !matches!(u.names, Imported::All) { continue; }
            let module = u.path.join(".");
            if self.lookup_in_module(&module, name).is_some()
                || module == RUNNER && !self.index.modules.contains(RUNNER) && self.index.column_roles.contains_key(name)
            {
                return Some(Binding::Member(module));
            }
        }
        None
    }

    /// 标准游戏库的标记接口。提供了同名替代包时，还要核对接口对应的运行器签名。
    pub fn game_role(&self, iface: &[String]) -> Option<&'static str> {
        let (name, prefix) = iface.split_last()?;
        let from_game = match prefix {
            [] => matches!(self.binding(name), Some(Binding::Member(module)) if module == RUNNER),
            [alias] => matches!(self.binding(alias), Some(Binding::Module(module)) if module == RUNNER),
            _ => prefix.join(".") == RUNNER,
        };
        if !from_game {
            return None;
        }
        self.index.column_roles.get(name.as_str()).copied()
    }

    fn form(&self, name: &str) -> Option<&'a FormSchema> {
        let index = self.index;
        index.forms.get(&(self.current_module.to_string(), name.to_string())).or_else(|| {
            index
                .forms
                .iter()
                .find(|((module, form), _)| form == name && self.imported(module, name))
                .map(|(_, schema)| schema)
        })
    }

    pub fn form_field_type(&self, form: &Form, field: &str) -> Option<&str> {
        self.form(&form.name)?.field_types.get(field).map(String::as_str)
    }

    /// 条目所用的形式和它登记到的注册表。
    pub fn link_form(&self, app: &Application) -> (String, Option<String>) {
        let form = self.link_path(std::slice::from_ref(&app.form));
        let registry = self.form(&app.form).map(|schema| {
            let (module, name) = &schema.registry;
            match self.lookup_in_module(module, name) {
                Some(target) => self.link_target(name, &target),
                None => inline_code(name),
            }
        });
        (form, registry)
    }

    /// 子句里引用的条目。同名条目不止一处时，先取本模块的，再取引入模块的；仍不唯一就不加链接。
    pub fn link_clause(&self, form: &str, clause: &str, path: &[String]) -> String {
        let label = path.join(".");
        let targets = self
            .form(form)
            .and_then(|schema| schema.clauses.get(clause))
            .and_then(|registry| self.index.entries.get(registry))
            .and_then(|entries| entries.get(path.last()?))
            .map_or(&[][..], Vec::as_slice);
        let used = |target: &&SymbolTarget| {
            self.uses.iter().any(|u| {
                let path = u.path.join(".");
                path == target.module || path == format!("{}.{}", target.module, target.name)
            })
        };
        let hit = targets
            .iter()
            .find(|target| target.module == self.current_module)
            .or_else(|| targets.iter().find(used))
            .or_else(|| match targets {
                [only] => Some(only),
                _ => None,
            });
        match hit {
            Some(target) => self.link_target(&label, target),
            None => inline_code(&label),
        }
    }

    pub fn resolve_path(&self, path: &[String]) -> Option<SymbolTarget> {
        if path.is_empty() {
            return None;
        }
        if path.len() == 1 {
            let name = path[0].as_str();
            if name == "Self" || self.local_generics.contains(name) {
                return None;
            }
            match self.binding(name) {
                Some(Binding::Member(module)) => return self.lookup_in_module(&module, name),
                Some(Binding::Module(_)) => return None,
                None => {}
            }
            // 自动引入的标准库 `std.core`
            if let Some(hit) = self.lookup_in_module("std.core", name) {
                return Some(hit);
            }
            // 全局唯一符号兜底（避免跨模块歧义）
            if let Some(Some(hit)) = self.index.unique_global.get(name) {
                return Some(hit.clone());
            }
            return None;
        }

        if let Some(Binding::Module(module)) = self.binding(&path[0]) {
            return self.lookup_in_module(&module, &path[1..].join("."));
        }
        // 当前/导入模块内的带点符号名（例如 `SaveSlot.custom` / `Array.len`）
        let full = path.join(".");
        if let Some(hit) = self.lookup_in_module(self.current_module, &full) {
            return Some(hit);
        }
        for u in self.uses {
            if matches!(u.names, Imported::All) {
                let m = u.path.join(".");
                if let Some(hit) = self.lookup_in_module(&m, &full) {
                    return Some(hit);
                }
            }
        }
        if let Some(hit) = self.lookup_in_module("std.core", &full) {
            return Some(hit);
        }

        // 尝试按完整模块前缀切分：`a.b.Decl` 或 `a.b.Type.method`
        for split in (1..path.len()).rev() {
            let mod_name = path[..split].join(".");
            let decl_name = path[split..].join(".");
            if let Some(hit) = self.lookup_in_module(&mod_name, &decl_name) {
                return Some(hit);
            }
        }

        None
    }

    pub fn link_target(&self, label: &str, target: &SymbolTarget) -> String {
        let href = SymbolIndex::href(self.output_module, target);
        format!("[{}]({})", inline_code(label), href)
    }

    pub fn link_edit_target(&self, path: &[String]) -> String {
        if let [module @ .., name] = path
            && name.starts_with('$')
        {
            return inline_code(&format!("{}.#generated.{name:?}", module.join(".")));
        }
        if self.resolve_path(path).is_none() {
            for split in (1..path.len()).rev() {
                if let Some(module) = self.index.by_module.get(&path[..split].join("."))
                    && let Some(target) = module.get(&path[split..].join("."))
                    && target.private
                {
                    return self.link_target(&path.join("."), target);
                }
            }
        }
        self.link_path(path)
    }

    pub fn link_path(&self, path: &[String]) -> String {
        let label = path.join(".");
        if let Some(target) = self.resolve_path(path) {
            self.link_target(&label, &target)
        } else {
            inline_code(&label)
        }
    }

    pub fn render_type(&self, ty: &Type) -> String {
        let mut md = InlineMd::new();
        self.write_type(&mut md, ty);
        md.finish()
    }

    fn write_type(&self, out: &mut InlineMd, ty: &Type) {
        match ty {
            Type::Named { path, args, .. } => {
                let label = path.join(".");
                if let Some(target) = self.resolve_path(path) {
                    out.push_link(&label, &SymbolIndex::href(self.output_module, &target));
                } else {
                    out.push_code(&label);
                }
                if !args.is_empty() {
                    out.push_code("<");
                    for (i, arg) in args.iter().enumerate() {
                        if i > 0 {
                            out.push_code(", ");
                        }
                        self.write_type(out, arg);
                    }
                    out.push_code(">");
                }
            }
            Type::EntryOf { registry, .. } => out.push_code(&registry.join(".")),
            Type::Array(elem) => {
                out.push_code("[");
                self.write_type(out, elem);
                out.push_code("]");
            }
            Type::FixedArray(elem, len) => {
                out.push_code("[");
                self.write_type(out, elem);
                out.push_code(&format!("; {}]", format_expr(len)));
            }
            Type::Tuple(items) => {
                out.push_code("(");
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        out.push_code(", ");
                    }
                    self.write_type(out, item);
                }
                out.push_code(")");
            }
            Type::Optional(inner) => {
                self.write_type(out, inner);
                out.push_code("?");
            }
            Type::Function {
                params,
                result,
                sim,
                escaping,
            } => {
                if *escaping {
                    out.push_code("escaping ");
                }
                if *sim {
                    out.push_code("sim ");
                }
                out.push_code("fn(");
                for (i, (mode, pty)) in params.iter().enumerate() {
                    if i > 0 {
                        out.push_code(", ");
                    }
                    let m = format_mode(*mode);
                    if !m.is_empty() {
                        out.push_code(m);
                        out.push_code(" ");
                    }
                    self.write_type(out, pty);
                }
                out.push_code(")");
                if !is_unit(result) {
                    out.push_code(" -> ");
                    self.write_type(out, result);
                }
            }
        }
    }
}

pub fn inline_code(text: &str) -> String {
    let max_ticks = text
        .split(|c| c != '`')
        .map(str::len)
        .max()
        .unwrap_or(0);
    let ticks = "`".repeat(max_ticks + 1);
    if text.starts_with('`') || text.ends_with('`') {
        format!("{ticks} {text} {ticks}")
    } else {
        format!("{ticks}{text}{ticks}")
    }
}

struct InlineMd {
    out: String,
    pending_code: String,
}

impl InlineMd {
    fn new() -> Self {
        Self {
            out: String::new(),
            pending_code: String::new(),
        }
    }

    fn flush_code(&mut self) {
        if !self.pending_code.is_empty() {
            self.out.push_str(&inline_code(&self.pending_code));
            self.pending_code.clear();
        }
    }

    fn push_code(&mut self, text: &str) {
        self.pending_code.push_str(text);
    }

    fn push_link(&mut self, label: &str, href: &str) {
        self.flush_code();
        self.out.push_str(&format!("[{}]({})", inline_code(label), href));
    }

    fn finish(mut self) -> String {
        self.flush_code();
        self.out
    }
}
