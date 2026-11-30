use crate::source::{Source, format_expr, format_mode, format_type_plain};
use faux::{
    ast::{Decl, DeclKind, File, GenericParams, Imported, Record, RoutineKind, Type, Use},
    lexer::{self, Pos, Tok, Token},
    parser,
};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DeclCategory {
    Interface,
    Struct,
    UniqueStruct,
    Component,
    Resource,
    Event,
    Enum,
    Impl,
    Registry,
    Const,
    Stage,
    Phase,
    Fn,
    Task,
    Action,
    System,
    Generate,
    Define,
    Extend,
    Patch,
}

impl DeclCategory {
    pub const ALL: &'static [DeclCategory] = &[
        DeclCategory::Interface,
        DeclCategory::Struct,
        DeclCategory::UniqueStruct,
        DeclCategory::Component,
        DeclCategory::Resource,
        DeclCategory::Event,
        DeclCategory::Enum,
        DeclCategory::Impl,
        DeclCategory::Registry,
        DeclCategory::Const,
        DeclCategory::Stage,
        DeclCategory::Phase,
        DeclCategory::Fn,
        DeclCategory::Task,
        DeclCategory::Action,
        DeclCategory::System,
        DeclCategory::Generate,
        DeclCategory::Define,
        DeclCategory::Extend,
        DeclCategory::Patch,
    ];

    pub fn label(self) -> &'static str {
        match self {
            DeclCategory::Interface => "接口",
            DeclCategory::Struct => "结构",
            DeclCategory::UniqueStruct => "唯一结构",
            DeclCategory::Component => "组件",
            DeclCategory::Resource => "资源",
            DeclCategory::Event => "事件",
            DeclCategory::Enum => "枚举",
            DeclCategory::Impl => "接口实现",
            DeclCategory::Registry => "注册表",
            DeclCategory::Const => "常量",
            DeclCategory::Stage => "数据阶段",
            DeclCategory::Phase => "系统阶段",
            DeclCategory::Fn => "函数",
            DeclCategory::Task => "任务",
            DeclCategory::Action => "动作",
            DeclCategory::System => "系统",
            DeclCategory::Generate => "生成器",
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
            DeclCategory::Component => "section-component",
            DeclCategory::Resource => "section-resource",
            DeclCategory::Event => "section-event",
            DeclCategory::Enum => "section-enum",
            DeclCategory::Impl => "section-impl",
            DeclCategory::Registry => "section-registry",
            DeclCategory::Const => "section-const",
            DeclCategory::Stage => "section-stage",
            DeclCategory::Phase => "section-phase",
            DeclCategory::Fn => "section-fn",
            DeclCategory::Task => "section-task",
            DeclCategory::Action => "section-action",
            DeclCategory::System => "section-system",
            DeclCategory::Generate => "section-generate",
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
            DeclCategory::Component => "component",
            DeclCategory::Resource => "resource",
            DeclCategory::Event => "event",
            DeclCategory::Enum => "enum",
            DeclCategory::Impl => "impl",
            DeclCategory::Registry => "registry",
            DeclCategory::Const => "const",
            DeclCategory::Stage => "stage",
            DeclCategory::Phase => "phase",
            DeclCategory::Fn => "fn",
            DeclCategory::Task => "task",
            DeclCategory::Action => "action",
            DeclCategory::System => "system",
            DeclCategory::Generate => "generate",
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

pub fn format_impl_title(
    generics: &GenericParams,
    iface: &[String],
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
    out.push_str(" for ");
    out.push_str(&format_type_plain(for_type));
    if !name.starts_with("$impl.") {
        out.push_str(" as ");
        out.push_str(name);
    }
    out
}

pub struct DeclMeta {
    /// 对应 `file.decls` 的索引。
    pub decl_index: usize,
    /// 对应在顶层声明序列中的起止 token 下标 `[token_start..token_end)`。
    pub token_start: usize,
    pub token_end: usize,
    pub category: DeclCategory,
    /// 例如 `extern unique struct`、`fn`、`impl` 等语法前缀标签。
    pub kind_keyword: &'static str,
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

        let mut starts: Vec<usize> = top_indices
            .iter()
            .map(|&idx| {
                let pos = file.decls[idx].pos;
                tokens.partition_point(|token| (token.pos.line, token.pos.col) < (pos.line, pos.col))
            })
            .collect();
        starts.push(tokens.len().saturating_sub(1));

        let mut used_anchors: HashMap<String, usize> = HashMap::new();
        let mut decl_metas = Vec::with_capacity(top_indices.len());
        for (pos_in_top, &decl_index) in top_indices.iter().enumerate() {
            let decl = &file.decls[decl_index];
            let (category, kind_keyword, display_name, symbol_name, base_slug) =
                classify_decl(decl);
            let raw_anchor = format!("{}-{}", category.anchor_prefix(), slugify(&base_slug));
            let count = used_anchors.entry(raw_anchor.clone()).or_insert(0);
            *count += 1;
            let anchor = if *count == 1 {
                raw_anchor
            } else {
                format!("{raw_anchor}-{}", *count)
            };
            decl_metas.push(DeclMeta {
                decl_index,
                token_start: starts[pos_in_top],
                token_end: starts[pos_in_top + 1],
                category,
                kind_keyword,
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
            Record::Component => (
                DeclCategory::Component,
                "component",
                name.clone(),
                Some(name.clone()),
                name.clone(),
            ),
            Record::Resource => (
                DeclCategory::Resource,
                "resource",
                name.clone(),
                Some(name.clone()),
                name.clone(),
            ),
            Record::Event => (
                DeclCategory::Event,
                "event",
                name.clone(),
                Some(name.clone()),
                name.clone(),
            ),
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
            ..
        } => {
            let explicit_name = (!name.starts_with("$impl.")).then(|| name.clone());
            let title = format_impl_title(generics, iface, for_type, name);
            let base_slug = if let Some(alias) = &explicit_name {
                alias.clone()
            } else {
                format!("{}-for-{}", iface.join("-"), format_type_plain(for_type))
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
        DeclKind::Phase { name, .. } => (
            DeclCategory::Phase,
            "phase",
            name.clone(),
            Some(name.clone()),
            name.clone(),
        ),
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
        DeclKind::Routine(routine) => {
            let full = routine.name.join(".");
            let (cat, kw) = match routine.flavor {
                RoutineKind::Fn => (
                    DeclCategory::Fn,
                    if decl.external { "extern fn" } else { "fn" },
                ),
                RoutineKind::Task => (DeclCategory::Task, "task"),
                RoutineKind::Action => (DeclCategory::Action, "action"),
                RoutineKind::System => (DeclCategory::System, "system"),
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

pub struct SymbolIndex {
    pub modules: BTreeSet<String>,
    pub by_module: BTreeMap<String, BTreeMap<String, SymbolTarget>>,
    unique_global: HashMap<String, Option<SymbolTarget>>,
    /// `(iface_module, iface_name)` -> 实现列表。
    pub impls_by_interface: BTreeMap<(String, String), Vec<ImplRecord>>,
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
                        module: parsed.module_name.clone(),
                        anchor: meta.anchor.clone(),
                        name: sym_name.clone(),
                    };
                    mod_entry.entry(sym_name.clone()).or_insert_with(|| target.clone());
                    unique_global
                        .entry(sym_name.clone())
                        .and_modify(|slot| *slot = None)
                        .or_insert(Some(target));
                }
            }
        }

        let mut index = Self {
            modules: mod_set,
            by_module,
            unique_global,
            impls_by_interface: BTreeMap::new(),
        };

        // 第二遍：解析所有 `impl Iface for Target`，建立接口到实现的反向索引。
        for parsed in modules {
            for meta in &parsed.decl_metas {
                if let DeclKind::Impl {
                    generics,
                    iface,
                    for_type,
                    ..
                } = &parsed.file.decls[meta.decl_index].kind
                {
                    let generic_names: HashSet<String> =
                        generics.iter().map(|(n, _, _)| n.clone()).collect();
                    let ctx = LinkContext::new(&index, &parsed.module_name, &parsed.file.uses)
                        .with_generics(generic_names);
                    if let Some(iface_target) = ctx.resolve_path(iface) {
                        let for_type_target = match for_type {
                            Type::Named { path, .. } => ctx.resolve_path(path),
                            _ => None,
                        };
                        index
                            .impls_by_interface
                            .entry((iface_target.module, iface_target.name))
                            .or_default()
                            .push(ImplRecord {
                                module: parsed.module_name.clone(),
                                anchor: meta.anchor.clone(),
                                title: meta.display_name.clone(),
                                for_type_text: format_type_plain(for_type),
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
    uses: &'a [Use],
    local_generics: HashSet<String>,
}

impl<'a> LinkContext<'a> {
    pub fn new(index: &'a SymbolIndex, current_module: &'a str, uses: &'a [Use]) -> Self {
        Self {
            index,
            current_module,
            uses,
            local_generics: HashSet::new(),
        }
    }

    pub fn with_generics(mut self, generics: HashSet<String>) -> Self {
        self.local_generics = generics;
        self
    }

    fn lookup_in_module(&self, module: &str, name: &str) -> Option<SymbolTarget> {
        self.index.by_module.get(module)?.get(name).cloned()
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
            // 1. 当前模块内声明
            if let Some(hit) = self.lookup_in_module(self.current_module, name) {
                return Some(hit);
            }
            // 2. 显式点名导入：`use a.b.{Name}` 或 `use a.b.Name`
            for u in self.uses {
                match &u.names {
                    Imported::Some(names) if names.iter().any(|n| n == name) => {
                        let m = u.path.join(".");
                        if let Some(hit) = self.lookup_in_module(&m, name) {
                            return Some(hit);
                        }
                    }
                    Imported::Itself if u.path.len() >= 2 && u.path.last().is_some_and(|l| l == name) => {
                        let m = u.path[..u.path.len() - 1].join(".");
                        if let Some(hit) = self.lookup_in_module(&m, name) {
                            return Some(hit);
                        }
                    }
                    _ => {}
                }
            }
            // 3. 通配导入：`use a.b.*`
            for u in self.uses {
                if matches!(u.names, Imported::All) {
                    let m = u.path.join(".");
                    if let Some(hit) = self.lookup_in_module(&m, name) {
                        return Some(hit);
                    }
                }
            }
            // 4. 自动引入的标准库 `std.core`
            if let Some(hit) = self.lookup_in_module("std.core", name) {
                return Some(hit);
            }
            // 5. 全局唯一符号兜底（避免跨模块歧义）
            if let Some(Some(hit)) = self.index.unique_global.get(name) {
                return Some(hit.clone());
            }
            return None;
        }

        // 多段路径：先尝试作为当前/导入模块内的带点符号名（例如 `SaveSlot.custom` / `Array.len`）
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

        // 尝试按模块别名：`use std.shell` 后使用 `shell.SaveSlot` / `shell.write_save`
        let head = &path[0];
        let rest = path[1..].join(".");
        for u in self.uses {
            if matches!(u.names, Imported::Itself) && u.path.last() == Some(head) {
                let mod_name = u.path.join(".");
                if self.index.modules.contains(&mod_name)
                    && let Some(hit) = self.lookup_in_module(&mod_name, &rest)
                {
                    return Some(hit);
                }
            }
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
        let href = SymbolIndex::href(self.current_module, target);
        format!("[{}]({})", inline_code(label), href)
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
                    out.push_link(&label, &SymbolIndex::href(self.current_module, &target));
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
                out.push_code(") -> ");
                self.write_type(out, result);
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
