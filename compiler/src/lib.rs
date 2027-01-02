//! Faux 的编译器和解释器。

use std::collections::BTreeMap;
use std::ops::Range;

pub mod ast;
pub mod core;
pub mod emit;
pub mod check;
pub mod code;
#[cfg(not(faux_structured_only))]
pub mod lexer;
#[cfg(faux_structured_only)]
pub mod lexer {
    pub use crate::ast::Pos;
}
pub mod library;
pub mod lineage;
pub mod instances;
pub mod lower;
#[cfg(not(faux_structured_only))]
pub mod parser;
pub mod resolve;
pub mod run;
pub mod save;
pub mod standard;
pub mod types;
pub mod vm;
pub mod walk;
mod selector;
pub use selector::selector_positions;
mod number;
#[path = "../../exec/src/document.rs"]
mod document;
#[path = "../../exec/src/exact.rs"]
mod exact;
mod effects;
mod fallback;
pub use fallback::check_fallback_exits;
mod forms;
mod framework;
mod linear;
mod ownership;
pub use ownership::check_ownership;
pub use linear::check_linear;
mod downstream;
mod monomorph;
pub use monomorph::{closure_instances, instances as program_instances, validate_instances};

/// 一个源文件：路径，内容，是不是模组的。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceFile {
    pub path: String,
    pub text: String,
    pub is_mod: bool,
}

/// 检查通过的程序。
pub struct Built {
    pub program: resolve::Program,
    pub resolution: resolve::Resolution,
    pub signatures: types::Signatures,
    pub checked: check::Checked,
    pub code: code::Program,
}

/// 从源码一路做到可以执行的程序。出错时返回各条错误信息。
pub fn build(sources: &[SourceFile]) -> Result<Built, Vec<String>> {
    let (program, resolution, signatures, mut checked) = frontend(sources)?;
    let needs_instances = signatures.implementations.values().any(|item| {
        !resolution.runner.columns.contains_key(&item.iface) && item.store.is_none()
    });
    let nested_linear = checked.bindings.iter().any(|b| resolution.symbols[b.target.0].kind == resolve::SymKind::Patch)
        && checked.bindings.iter().any(|b| {
            let owner = &resolution.symbols[b.patch.0];
            b.binds || matches!(&program.files[owner.file].1.decls[owner.decl].kind,
                ast::DeclKind::Patch(p) if p.advice.iter().any(|a| matches!(a, ast::Advice::Around { linear: Some(_), .. })))
        });
    let woven_ownership = !checked.bindings.is_empty() && (checked.has_transfers
        || checked.bindings.iter().any(|b| b.params.iter().any(|(_,mode)| *mode == ast::Mode::Own)));
    let woven_fallback = checked.bindings.iter().any(|b| matches!(resolution.symbols[b.target.0].kind, resolve::SymKind::Fallback(_)));
    if !checks_instances_early(&program, &resolution, &checked)
        && (nested_linear || woven_ownership || woven_fallback || needs_instances || checked.calls.values().any(|call| {
        let symbol = &resolution.symbols[call.target.0];
        call.method.is_some() || !call.types.is_empty() && (!program.files[symbol.file].1.decls[symbol.decl].external
            || signatures.routines.get(&call.target).is_some_and(|signature| !signature.bounds.is_empty()))
    })) {
        let artifacts = emit::artifacts(&program, &resolution, &signatures, &checked, true, None).map_err(|error| vec![error])?;
        let instances = program_instances(&artifacts).map_err(|error| vec![error])?;
        checked.action_instances = instances.actions;
        checked.closure_instances = instances.closures;
    }
    let mods: Vec<usize> = sources.iter().enumerate().filter(|(_, source)| source.is_mod).map(|(index, _)| index).collect();
    match lower::lower(&program, &resolution, &signatures, &checked, &mods) {
        Ok(code) => Ok(Built { program, resolution, signatures, checked, code }),
        Err(diagnostics) => Err(report(&program, &diagnostics)),
    }
}

/// 从源码在内存中编译并生成格式 1 核心形制品（不写入磁盘）。
/// 制品顺序与输入 `sources` 一致。
pub fn emit_artifacts(sources: &[SourceFile]) -> Result<Vec<core::Artifact>, Vec<String>> {
    emit_syntax(parse_sources(sources)?)
}

/// 编译已构造的语法图。解析源码与读取发布物从此处共用同一检查路径。
pub fn emit_syntax(files: Vec<(String, ast::File)>) -> Result<Vec<core::Artifact>, Vec<String>> {
    emit_checked(files, None)
}

/// 编译可编辑发布物时，保留不会出现在执行图中的条件绑定。
pub fn emit_release(files: Vec<(String, ast::File)>) -> Result<(Vec<core::Artifact>, emit::PatchConditions), Vec<String>> {
    let (modules, bindings) = emit_release_bindings(files)?;
    Ok((modules, bindings.conditions))
}

pub fn emit_release_bindings(files: Vec<(String, ast::File)>) -> Result<(Vec<core::Artifact>, emit::ReleaseBindings), Vec<String>> {
    let mut bindings = emit::ReleaseBindings::default();
    Ok((emit_checked(files, Some(&mut bindings))?, bindings))
}

fn emit_checked(files: Vec<(String, ast::File)>, mut bindings: Option<&mut emit::ReleaseBindings>) -> Result<Vec<core::Artifact>, Vec<String>> {
    // 可编辑发布物在编制时已经携带所需库，复核时不能改用接收方的隐式模块。
    let (program, resolution, signatures, checked) = if let Some(bindings) = &mut bindings {
        check_explicit_syntax(files, Some(&mut bindings.forms))?
    } else { check_syntax(files)? };
    lower::validate(&program, &resolution, &signatures, &checked)
        .map_err(|diagnostics| report(&program, &diagnostics))?;
    emit::artifacts(&program, &resolution, &signatures, &checked, false, bindings)
        .map_err(|error| vec![error])
}

fn report(program: &resolve::Program, diagnostics: &[resolve::Diagnostic]) -> Vec<String> {
    diagnostics.iter().map(|d| format!("{}:{}:{}: {}", program.files[d.file].0, d.pos.line, d.pos.col, d.message)).collect()
}

fn frontend(sources: &[SourceFile]) -> Result<(resolve::Program, resolve::Resolution, types::Signatures, check::Checked), Vec<String>> {
    check_syntax(parse_sources(sources)?)
}

/// 当前构建是否提供源码的词法和语法分析。
pub const HAS_SOURCE_FRONTEND: bool = !cfg!(faux_structured_only);

#[cfg(faux_structured_only)]
const NO_SOURCE: &str = "此运行器没有文本前端，请提供完整发布物或结构化编辑";

/// 一份原文对应的 UTF-8 字节区间，左闭右开，不含外围的空白、注释和分隔符。
/// 顺序和节点号对应刚解析的文件，展开表单或修改原文后需要重新定位。
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SourceRanges {
    pub uses: Vec<Range<usize>>,
    pub forms: Vec<Range<usize>>,
    pub applications: Vec<Range<usize>>,
    /// impl 和其中的方法各占一项，与 File.decls 一一对应。
    pub decls: Vec<Range<usize>>,
    /// 单项括号不产生节点，内部表达式的区间也不含这对括号。
    pub nodes: BTreeMap<ast::NodeId, Range<usize>>,
    /// 以绑定节点为键，含参数类型和默认值。
    pub params: BTreeMap<ast::NodeId, Range<usize>>,
    /// 以实参值的节点为键，只含具名实参的名字，不含冒号。
    #[serde(default)]
    pub argument_labels: BTreeMap<ast::NodeId, Range<usize>>,
    /// 以声明下标为键，按原文次序记录字段、变体或接口方法。
    pub members: BTreeMap<usize, Vec<Range<usize>>>,
    /// 常量和状态的初值，含 default，不含等号。
    pub initializers: BTreeMap<usize, Range<usize>>,
    /// 补丁的子句，不含 order。
    pub advice: BTreeMap<usize, Vec<Range<usize>>>,
    /// 声明中的先后约束，每项从 before 或 after 开始，按原文排列。
    #[serde(default)]
    pub orders: BTreeMap<usize, Vec<Range<usize>>>,
    /// 含 when。省略时指向补丁名后的空区间。
    pub patch_conditions: BTreeMap<usize, Range<usize>>,
    /// 不含 on 和 at。
    pub patch_targets: BTreeMap<usize, Range<usize>>,
    /// 含 at。省略时指向目标后的空区间。
    pub patch_sites: BTreeMap<usize, Range<usize>>,
}

#[cfg(faux_structured_only)]
pub fn parse_with_ranges(_: &str) -> Result<(ast::File, SourceRanges), String> {
    Err(NO_SOURCE.into())
}

/// 解析单个源码文件，并在别名替换、字符串解码等处理前定位原文。
#[cfg(not(faux_structured_only))]
pub fn parse_with_ranges(text: &str) -> Result<(ast::File, SourceRanges), String> {
    let at = |pos: ast::Pos, message: String| format!("{}:{}: {message}", pos.line, pos.col);
    let (tokens, spans) = lexer::lex_with_ranges(text).map_err(|e| at(e.pos, e.message))?;
    parser::parse_with_ranges(tokens, spans).map_err(|e| at(e.pos, e.message))
}

#[cfg(faux_structured_only)]
pub fn token_ranges(_: &str) -> Result<Vec<Range<usize>>, String> {
    Err(NO_SOURCE.into())
}

/// 原文中记号的区间，包含参与语法分析的换行，略过空白、注释和文件结尾。
#[cfg(not(faux_structured_only))]
pub fn token_ranges(text: &str) -> Result<Vec<Range<usize>>, String> {
    let (_, mut spans) = lexer::lex_with_ranges(text)
        .map_err(|e| format!("{}:{}: {}", e.pos.line, e.pos.col, e.message))?;
    spans.pop();
    Ok(spans)
}

#[cfg(faux_structured_only)]
pub fn parse_sources(_: &[SourceFile]) -> Result<Vec<(String, ast::File)>, Vec<String>> {
    Err(vec![NO_SOURCE.into()])
}

#[cfg(faux_structured_only)]
pub fn parse_replacement(_: &str, _: &mut ast::File) -> Result<ast::Block, String> {
    Err(NO_SOURCE.into())
}

#[cfg(not(faux_structured_only))]
pub fn parse_replacement(text: &str, file: &mut ast::File) -> Result<ast::Block, String> {
    let at = |pos: ast::Pos, message: String| format!("{}:{}: {message}", pos.line, pos.col);
    let tokens = lexer::lex(text).map_err(|e| at(e.pos, e.message))?;
    parser::parse_body(tokens, file).map_err(|e| at(e.pos, e.message))
}

#[cfg(not(faux_structured_only))]
pub fn parse_sources(sources: &[SourceFile]) -> Result<Vec<(String, ast::File)>, Vec<String>> {
    let mut files = vec![];
    let mut errors = vec![];
    for source in sources {
        let at = |pos: lexer::Pos, message: String| format!("{}:{}:{}: {message}", source.path, pos.line, pos.col);
        let parsed = lexer::lex(&source.text)
            .map_err(|e| at(e.pos, e.message))
            .and_then(|tokens| parser::parse(tokens).map_err(|e| at(e.pos, e.message)));
        match parsed {
            Ok(file) => files.push((source.path.clone(), file)),
            Err(message) => errors.push(message),
        }
    }
    if !errors.is_empty() {
        return Err(errors);
    }
    Ok(files)
}

/// 结构化替换尚未生成形参时，先在整批语法中取得选择器所对应的调用槽数。
/// 这是给编辑器的推断信息，允许体尚未通过检查。发射制品仍需完整检查。
pub fn patch_arities(files: Vec<(String, ast::File)>) -> Result<std::collections::BTreeMap<core::Id, usize>, Vec<String>> {
    let (_, resolution, _, checked) = infer_syntax(files, None)?;
    Ok(checked.bindings.into_iter().map(|binding| {
        let patch = &resolution.symbols[binding.patch.0];
        (core::Id::named(patch.module.clone(), patch.name.clone()), binding.params.len())
    }).collect())
}

/// 取得显式文件集在声明展开后的词法绑定，不再自动添加本机的库。
/// 不返回类型推断才决定的成员调用或关联位置。成员调用见
/// `ReleaseBindings::member_calls`，关联位置需另查这些使用点的类型图。
pub fn resolve_explicit_syntax(files: Vec<(String, ast::File)>) -> Result<(resolve::Program, resolve::Resolution), Vec<String>> {
    resolve_files(files, None)
}

/// 一次调用怎样对应被调者的形参。
#[derive(Clone)]
pub struct Arguments {
    pub callee: String,
    /// 各个写出的实参落到的形参，按实参的先后排列。
    pub taken: Vec<Option<String>>,
    /// 可以写出的形参，按声明的先后排列，不含接收者。
    pub params: Vec<String>,
}

/// 检查后的引用。名称解析给不出其中的类型，也不知道 `host.x` 指哪个变量。
pub struct CheckedUses {
    pub resolution: resolve::Resolution,
    /// 补丁中的 `host.x` → 引入该宿主变量的文件和节点。
    pub hosts: BTreeMap<(usize, ast::NodeId), (usize, ast::NodeId)>,
    /// 名字和成员表达式的类型。被调者取这次调用的结果和类型实参，成员还包括接收者的
    /// 类型。接口派发、内建操作和字段都由它们决定。
    pub types: BTreeMap<(usize, ast::NodeId), String>,
    /// 按接收者的类型选中成员的表达式：`x.n`、`x[i]` 和 `x.f(…)` 中的 `x.f`。
    pub members: std::collections::BTreeSet<(usize, ast::NodeId)>,
    /// 每个表达式的类型、推断出的类型实参和状态的类型实参中写到的声明，不限于名字。
    pub mentions: BTreeMap<(usize, ast::NodeId), std::collections::BTreeSet<String>>,
    /// 表达式自身的结构或枚举类型，字段由它决定。
    pub records: BTreeMap<(usize, ast::NodeId), String>,
    /// 写到的变体，依次为枚举和变体名。
    pub variants: BTreeMap<(usize, ast::NodeId), (String, String)>,
    /// 自己就绑定到声明的表达式，包括选中方法的 `x.f`。同名字段与它无关。
    pub resolved: std::collections::BTreeSet<(usize, ast::NodeId)>,
    /// 补丁声明的名字，按登记展开后的下标。选择器按同一下标存放。
    pub patches: BTreeMap<(usize, usize), String>,
    /// 写到扩展字段和变体的位置，以及贡献它们的模块。
    pub providers: BTreeMap<(usize, ast::NodeId), std::collections::BTreeSet<String>>,
    /// 实现中写出的关联位置 → 依次经过的字段，各写作所属类型和字段名。
    pub stores: BTreeMap<(usize, ast::NodeId), Vec<(String, String)>>,
    /// 调用 → 没有写出的实参所取的默认值表达式。
    pub omitted: BTreeMap<(usize, ast::NodeId), Vec<(usize, ast::NodeId)>>,
    /// 每处调用的被调者和实参。补丁的 `next` 按位置接收，形参写作序号。
    pub arguments: BTreeMap<(usize, ast::NodeId), Arguments>,
    /// 数值字面量按推断出的类型取得的值。同一个数可以有几种写法。
    pub literals: BTreeMap<(usize, ast::NodeId), String>,
    /// 这些表达式中接收者 x 的类型。
    pub receivers: BTreeMap<(usize, ast::NodeId), String>,
}

/// 与 `resolve_explicit_syntax` 相同，另逐处给出检查后才确定的含义。只供比较两份
/// 原文，不发射制品。
pub fn resolve_uses(files: Vec<(String, ast::File)>) -> Result<CheckedUses, Vec<String>> {
    let (program, resolution, signatures, checked) = infer_syntax(files, None)?;
    let binders: BTreeMap<_, _> = resolution.binders.iter().map(|(&at, local)| (local.0, at)).collect();
    let hosts = checked.host_reads.iter().filter_map(|(&at, local)| Some((at, *binders.get(&local.0)?))).collect();
    let written = |at: &(usize, ast::NodeId)| Some(written_type(&resolution, checked.types.get(at)?));
    let members: std::collections::BTreeSet<_> = checked.receivers.iter()
        .filter(|((file, _), base)| checked.types.contains_key(&(*file, **base))).map(|(at, _)| *at).collect();
    let receivers = checked.receivers.iter()
        .filter_map(|(at, base)| Some((*at, written(&(at.0, *base))?))).collect();
    let names = resolution.refs.keys().chain(checked.host_reads.keys());
    let types = names.chain(checked.callees.keys()).chain(&members).filter_map(|at| {
        let call = checked.callees.get(at).map(|call| (at.0, *call));
        let mut text = written(at).or_else(|| written(&call?))?;
        if let Some(plan) = call.and_then(|call| checked.calls.get(&call)) && !plan.types.is_empty() {
            let args = plan.types.iter().map(|ty| written_type(&resolution, ty)).collect::<Vec<_>>();
            text += &format!("（类型实参 {}）", args.join("、"));
        }
        if let Some(ty) = checked.receivers.get(at).and_then(|base| written(&(at.0, *base))) {
            text += &format!("（接收者 {ty}）");
        }
        Some((*at, text))
    }).collect();
    let mut mentions = BTreeMap::<_, std::collections::BTreeSet<_>>::new();
    let inferred = checked.calls.iter().flat_map(|(at, plan)| plan.types.iter().map(move |ty| (at, ty)));
    for (at, ty) in checked.types.iter().chain(&checked.state_args).chain(inferred) {
        mention(&resolution, ty, mentions.entry(*at).or_default());
    }
    let mut omitted = BTreeMap::new();
    let mut arguments = BTreeMap::new();
    for (at, slots) in &checked.next_slots {
        let count = slots.iter().max().map_or(0, |last| last + 1);
        arguments.insert(*at, Arguments {
            callee: "next".into(),
            taken: slots.iter().map(|slot| Some(slot.to_string())).collect(),
            params: (0..count).map(|slot| slot.to_string()).collect(),
        });
    }
    for (at, plan) in &checked.calls {
        let name = |id: &resolve::SymId| format!("{}::{}", resolution.symbols[id.0].module, resolution.symbols[id.0].name);
        let (callee, signature) = match &plan.method {
            Some((iface, method, _)) => (format!("{}.{method}", name(iface)),
                signatures.interfaces[iface].iter().find(|(name, _)| name == method).map(|(_, signature)| signature)),
            None => (name(&plan.target), signatures.routines.get(&plan.target)),
        };
        let (mut taken, mut params) = (vec![], vec![]);
        for (param, slot) in signature.into_iter().flat_map(|signature| &signature.params).zip(&plan.slots) {
            if slot.from != check::Source::Receiver { params.push(param.name.clone()); }
            if let check::Source::Arg(index) = slot.from {
                taken.resize(taken.len().max(index + 1), None);
                taken[index] = Some(param.name.clone());
            }
        }
        arguments.insert(*at, Arguments { callee, taken, params });
        if let Some((iface, _, receiver)) = &plan.method {
            let names = mentions.entry(*at).or_default();
            mention(&resolution, receiver, names);
            names.insert(format!("{}::{}", resolution.symbols[iface.0].module, resolution.symbols[iface.0].name));
        }
        let target = &resolution.symbols[plan.target.0];
        let ast::DeclKind::Routine(routine) = &program.files[target.file].1.decls[target.decl].kind else { continue };
        let defaults = routine.params.iter().zip(&plan.slots)
            .filter(|(_, slot)| slot.from == check::Source::Default)
            .filter_map(|(param, _)| Some((target.file, param.default.as_ref()?.id))).collect::<Vec<_>>();
        if !defaults.is_empty() { omitted.insert(*at, defaults); }
    }
    let literals = checked.literals.iter().map(|(at, value)| (*at, format!("{value:?}"))).collect();
    let variants = resolution.refs.iter().filter_map(|(&at, target)| match target {
        resolve::Target::Variant(owner, name) => {
            let owner = &resolution.symbols[owner.0];
            Some((at, (format!("{}::{}", owner.module, owner.name), name.clone())))
        }
        _ => None,
    }).collect();
    let calls = checked.member_calls.iter().filter(|(_, call)| !matches!(call, check::MemberCall::Field(..)));
    let named = resolution.refs.iter().filter(|(_, target)| !matches!(target, resolve::Target::Local(_)));
    let resolved = calls.map(|(at, _)| *at).chain(named.map(|(at, _)| *at)).collect();
    let mut providers = BTreeMap::<_, std::collections::BTreeSet<_>>::new();
    let field = |owner: &resolve::SymId, name: &str| {
        let mut fields = signatures.fields[owner].iter();
        fields.find(|field| field.name == name)?.added_by.clone()
    };
    for (at, (owner, name)) in &checked.extension_sites {
        providers.entry(*at).or_default().extend(field(owner, name));
    }
    for (at, target) in &resolution.refs {
        if let resolve::Target::Variant(owner, name) = target {
            let variant = signatures.variants[owner].iter().find(|variant| variant.name == *name);
            if let Some(provider) = variant.and_then(|variant| variant.added_by.clone()) {
                providers.entry(*at).or_default().insert(provider);
            }
        }
    }
    let name = |id: &resolve::SymId| format!("{}::{}", resolution.symbols[id.0].module, resolution.symbols[id.0].name);
    let mut stores = BTreeMap::<_, Vec<_>>::new();
    // 关联位置在取得签名时定下，不经过表达式检查。
    for (id, implementation) in &signatures.implementations {
        let symbol = &resolution.symbols[id.0];
        let decl = &program.files[symbol.file].1.decls[symbol.decl].kind;
        if let (ast::DeclKind::Impl { store: Some(written), .. }, Some(store)) = (decl, &implementation.store) {
            for pair in store.steps.windows(2) {
                if let types::Ty::Record(owner) = &pair[0].1 {
                    stores.entry((symbol.file, written.id)).or_default().push((name(owner), pair[1].0.clone()));
                    providers.entry((symbol.file, written.id)).or_default().extend(field(owner, &pair[1].0));
                }
            }
        }
    }
    let records = checked.types.iter().filter_map(|(at, ty)| match ty {
        types::Ty::Record(id) | types::Ty::Enum(id) => {
            let symbol = &resolution.symbols[id.0];
            Some((*at, format!("{}::{}", symbol.module, symbol.name)))
        }
        _ => None,
    }).collect();
    let files = program.files.iter().enumerate();
    let patches = files.flat_map(|(at, (_, file))| file.decls.iter().enumerate().filter_map(move |(index, decl)| match &decl.kind {
        ast::DeclKind::Patch(patch) => Some(((at, index), patch.name.clone())),
        _ => None,
    })).collect();
    Ok(CheckedUses { resolution, hosts, types, members, receivers, mentions, records, variants, resolved, patches, providers, stores, omitted, arguments, literals })
}

fn mention(res: &resolve::Resolution, ty: &types::Ty, output: &mut std::collections::BTreeSet<String>) {
    use types::Ty;
    let mut name = |sym: &resolve::SymId| {
        let symbol = &res.symbols[sym.0];
        output.insert(format!("{}::{}", symbol.module, symbol.name));
    };
    match ty {
        Ty::Record(sym) | Ty::Enum(sym) | Ty::Id(sym) => name(sym),
        Ty::Associated(owner, iface, _) => {
            name(iface);
            mention(res, owner, output);
        }
        Ty::Wrap(inner) | Ty::Sat(inner) | Ty::Array(inner) | Ty::Optional(inner) | Ty::Set(inner) | Ty::Range(inner) =>
            mention(res, inner, output),
        Ty::FixedArray(left, right) | Ty::Map(left, right) | Ty::OrderedMap(left, right) => {
            mention(res, left, output);
            mention(res, right, output);
        }
        Ty::Tuple(items) => items.iter().for_each(|ty| mention(res, ty, output)),
        Ty::Function { params, result, .. } => {
            params.iter().for_each(|(_, ty)| mention(res, ty, output));
            mention(res, result, output);
        }
        _ => {}
    }
}

// 声明写出模块名，两份程序各自的内部编号不进入结果。
fn written_type(res: &resolve::Resolution, ty: &types::Ty) -> String {
    use types::Ty;
    let show = |ty: &Ty| written_type(res, ty);
    let name = |sym: &resolve::SymId| format!("{}::{}", res.symbols[sym.0].module, res.symbols[sym.0].name);
    let list = |items: &[Ty]| items.iter().map(show).collect::<Vec<_>>().join(", ");
    match ty {
        Ty::Record(sym) | Ty::Enum(sym) => name(sym),
        Ty::Id(sym) => format!("Id<{}>", name(sym)),
        Ty::Wrap(inner) => format!("Wrap<{}>", show(inner)),
        Ty::Sat(inner) => format!("Sat<{}>", show(inner)),
        Ty::Array(inner) => format!("[{}]", show(inner)),
        Ty::FixedArray(inner, size) => format!("[{}; {}]", show(inner), show(size)),
        Ty::Tuple(items) => format!("({})", list(items)),
        Ty::Optional(inner) => format!("{}?", show(inner)),
        Ty::Map(key, item) => format!("Map<{}, {}>", show(key), show(item)),
        Ty::OrderedMap(key, item) => format!("OrderedMap<{}, {}>", show(key), show(item)),
        Ty::Set(inner) => format!("Set<{}>", show(inner)),
        Ty::Range(inner) => format!("{0}..{0}", show(inner)),
        Ty::Associated(owner, iface, item) => format!("{}.{}.{item}", show(owner), name(iface)),
        Ty::Function { params, result, sim, escaping } => {
            let params = params.iter().map(|(mode, ty)| format!("{mode:?} {}", show(ty))).collect::<Vec<_>>();
            format!("fn({}) -> {}{}{}", params.join(", "), show(result),
                if *sim { " sim" } else { "" }, if *escaping { " escaping" } else { "" })
        }
        other => other.to_string(),
    }
}

/// 方法所属的类型，以及它是否只在声明模块内可见。
pub struct MethodOwner {
    pub owner: core::Id,
    pub private: bool,
}

/// 各个方法声明所属的记录或枚举，内建类型不列。只查找声明名，函数体和选择器
/// 可以还有未解决的引用，供检查失败后解释原因。
pub fn method_owners(files: Vec<(String, ast::File)>) -> BTreeMap<core::Id, MethodOwner> {
    let program = resolve::Program { files };
    let names = resolve::TopLevel::new(&program);
    let mut owners = BTreeMap::new();
    for (at, (_, file)) in program.files.iter().enumerate() {
        for decl in &file.decls {
            let ast::DeclKind::Routine(routine) = &decl.kind else { continue };
            let Some((_, owner)) = routine.name.split_last().filter(|(_, owner)| !owner.is_empty()) else { continue };
            let Some((host, index)) = names.declaration(at, &owner.to_vec()) else { continue };
            let (ast::DeclKind::Record { name, .. } | ast::DeclKind::Enum { name, .. }) =
                &program.files[host].1.decls[index].kind else { continue };
            owners.insert(
                core::Id::named(file.module.join("."), routine.name.join(".")),
                MethodOwner {
                    owner: core::Id::named(program.files[host].1.module.join("."), name.clone()),
                    private: decl.private,
                },
            );
        }
    }
    owners
}

/// 逐条扩展声明所扩展的类型，按文件和声明的下标排列。与 `method_owners` 相同，只查找声明名，
/// 语法没有展开，其他引用可以还未解决。
pub fn extension_targets(files: Vec<(String, ast::File)>) -> BTreeMap<(usize, usize), core::Id> {
    let program = resolve::Program { files };
    let names = resolve::TopLevel::new(&program);
    let mut targets = BTreeMap::new();
    for (at, (_, file)) in program.files.iter().enumerate() {
        for (index, decl) in file.decls.iter().enumerate() {
            let ast::DeclKind::Extend { target, .. } = &decl.kind else { continue };
            let Some((host, found)) = names.declaration(at, target) else { continue };
            let (ast::DeclKind::Record { name, .. } | ast::DeclKind::Enum { name, .. }) =
                &program.files[host].1.decls[found].kind else { continue };
            targets.insert((at, index), core::Id::named(program.files[host].1.module.join("."), name.clone()));
        }
    }
    targets
}

/// 仅展开显式工程声明，供草稿位置对应使用。函数体可能仍需同一批的
/// 结构化修订才能通过解析和检查。发布时必须检查整批的最终语法。
pub fn expand_explicit_syntax(files: Vec<(String, ast::File)>) -> Result<resolve::Program, Vec<String>> {
    expand_files(files, None)
}

fn expand_files(
    files: Vec<(String, ast::File)>,
    forms: Option<&mut emit::FormBindings>,
) -> Result<resolve::Program, Vec<String>> {
    let mut program = resolve::Program { files };
    forms::expand(&mut program, forms)?;
    framework::registrations(&mut program)?;
    forms::entries(&mut program.files)?;
    resolve::default_fields::expand(&mut program)?;
    Ok(program)
}

fn resolve_files(
    files: Vec<(String, ast::File)>,
    forms: Option<&mut emit::FormBindings>,
) -> Result<(resolve::Program, resolve::Resolution), Vec<String>> {
    let program = expand_files(files, forms)?;
    let resolution = resolve::resolve(&program);
    if !resolution.diagnostics.is_empty() {
        return Err(report(&program, &resolution.diagnostics));
    }
    Ok((program, resolution))
}

fn infer_syntax(
    files: Vec<(String, ast::File)>,
    forms: Option<&mut emit::FormBindings>,
) -> Result<(resolve::Program, resolve::Resolution, types::Signatures, check::Checked), Vec<String>> {
    let (mut program, resolution) = resolve_files(files, forms)?;
    framework::columns(&mut program, &resolution)?;
    let (signatures, diagnostics) = types::signatures(&program, &resolution);
    if !diagnostics.is_empty() {
        return Err(report(&program, &diagnostics));
    }
    let checked = check::check(&program, &resolution, &signatures);
    Ok((program, resolution, signatures, checked))
}

fn check_syntax(mut files: Vec<(String, ast::File)>) -> Result<(resolve::Program, resolve::Resolution, types::Signatures, check::Checked), Vec<String>> {
    framework::imports(&mut files)?;
    check_explicit_syntax(files, None)
}

// 这些约束等到实例确定才能复核。源码执行、编辑语法图与发射制品都要
// 在这里检查同一组实参与织入通知，避免显式类型标注擦掉泛型形参来源。
fn checks_instances_early(program: &resolve::Program, resolution: &resolve::Resolution, checked: &check::Checked) -> bool {
    use types::Ty;
    !checked.state_args.is_empty() || monomorph::checks_snapshots(program)
        || resolution.lambda_ids.keys().any(|key| {
            matches!(checked.types.get(key), Some(Ty::Function { params, .. }) if params.iter()
                .any(|(_, ty)| matches!(ty, Ty::Param(_) | Ty::Associated(..))))
        })
}

fn check_explicit_syntax(
    files: Vec<(String, ast::File)>,
    forms: Option<&mut emit::FormBindings>,
) -> Result<(resolve::Program, resolve::Resolution, types::Signatures, check::Checked), Vec<String>> {
    let (program, mut resolution, signatures, mut checked) = infer_syntax(files, forms)?;
    if !checked.diagnostics.is_empty() {
        return Err(report(&program, &checked.diagnostics));
    }
    resolution.refs.extend(checked.store_roots.drain());
    if checks_instances_early(&program, &resolution, &checked) {
        let artifacts = emit::artifacts(&program, &resolution, &signatures, &checked, true, None).map_err(|e| vec![e])?;
        let instances = program_instances(&artifacts).map_err(|e| vec![e])?;
        checked.action_instances = instances.actions;
        checked.closure_instances = instances.closures;
        for (index, sym) in resolution.symbols.iter().enumerate() {
            if sym.kind == resolve::SymKind::Routine && instances.snapshot_functions.contains(&(sym.module.clone(), sym.name.clone())) {
                checked.snapshot_functions.insert(resolve::SymId(index));
            }
        }
        for (id, arg) in instances.roots {
            let index = resolution.symbols.iter().position(|sym| sym.module == id.pkg && sym.name == id.name).unwrap();
            checked.instances.push((resolve::SymId(index), arg));
        }
    }
    Ok((program, resolution, signatures, checked))
}
