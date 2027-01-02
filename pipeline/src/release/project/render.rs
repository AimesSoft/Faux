//! 从未展开的模块语法生成可再次解析的 Faux 代码。写回能沿用原文时只生成被换掉的部分。
mod expr;

pub(super) use expr::{block, expr, param, stmt};
use expr::{indent, params, pattern, ty};
use faux::ast::*;

type Text = Result<String, String>;

pub(super) fn file(file: &File) -> Text {
    let mut header = format!("module {} : {}", file.module.join("."), file.domain);
    for item in &file.uses {
        header.push_str(&format!("\n{}", import(item)));
    }
    let mut parts = vec![header];
    for form in &file.forms {
        let fields = form
            .fields
            .iter()
            .map(|(name, field)| format!("{name}: {field}"))
            .collect();
        parts.push(format!(
            "form {} for {} {}",
            form.name,
            form.registry.join("."),
            braces(fields, ",\n")
        ));
    }

    // 形式应用在解析时记录其后的声明下标。实现中的方法在树里是单独的例程，
    // 源码中则要和实现一起写出，不能在它们之间插入形式应用。
    let mut applications = file.applications.iter().peekable();
    let mut at = 0;
    loop {
        while let Some((_, app)) = applications.next_if(|(index, _)| *index == at) {
            parts.push(application(file, app)?);
        }
        let Some(item) = file.decls.get(at) else {
            break;
        };
        if matches!(&item.kind, DeclKind::Routine(r) if r.implementation.is_some()) {
            return Err(format!("第 {} 个声明中的方法脱离了实现", at + 1));
        }
        if !matches!(item.kind, DeclKind::Removed) {
            parts.push(decl(file, item)?);
        }
        if let DeclKind::Impl { methods, .. } = &item.kind {
            at += methods.len();
        }
        at += 1;
    }
    if let Some((_, app)) = applications.next() {
        return Err(format!("形式应用 {} 的位置无法写入源码", app.form));
    }
    Ok(parts.join("\n\n") + "\n")
}

pub(super) fn import(item: &Use) -> String {
    let suffix = match &item.names {
        Imported::Itself => String::new(),
        Imported::All => ".*".into(),
        Imported::Some(names) => format!(".{{{}}}", names.join(", ")),
    };
    format!("use {}{suffix}", item.path.join("."))
}

fn braces(items: Vec<String>, separator: &str) -> String {
    if items.is_empty() {
        "{}".into()
    } else {
        format!("{{\n{}\n}}", indent(&items.join(separator)))
    }
}

fn was(path: &Option<Path>) -> String {
    path.as_ref()
        .map_or_else(String::new, |p| format!(" was {}", p.join(".")))
}

pub(super) fn field(file: &File, field: &Field) -> Text {
    let mut text = format!(
        "{}{}: {}",
        field.name,
        was(&field.was),
        ty(file, &field.ty)?
    );
    if let Some(value) = &field.default {
        text.push_str(&format!(" = {}", expr(file, value)?));
    }
    Ok(text)
}

pub(super) fn variant(file: &File, variant: &Variant) -> Text {
    let mut text = variant.name.clone();
    if !variant.payload.is_empty() {
        let mut items = vec![];
        for (binder, t) in &variant.payload {
            let mut item = String::new();
            if let Some(binder) = binder {
                item.push_str(&format!("{}: ", binder.name));
            }
            item.push_str(&ty(file, t)?);
            items.push(item);
        }
        text.push_str(&format!("({})", items.join(", ")));
    }
    if let Some(fallback) = &variant.fallback {
        text.push_str(&format!(" else {}", expr(file, fallback)?));
    }
    Ok(text)
}

fn members(file: &File, fields: &[Field], variants: &[Variant]) -> Text {
    let mut items = vec![];
    for f in fields {
        items.push(field(file, f)?);
    }
    for v in variants {
        items.push(variant(file, v)?);
    }
    Ok(braces(items, ",\n"))
}

fn orders(order: &[Order]) -> String {
    let mut text = String::new();
    for item in order {
        text.push_str(if item.after { " after " } else { " before " });
        if item.optional {
            text.push_str("optional ");
        }
        text.push_str(&item.target.join("."));
    }
    text
}

fn generic<'a>(
    file: &File,
    name: &str,
    constant: Option<&Type>,
    bounds: impl Iterator<Item = &'a Path>,
) -> Text {
    let constraints = bounds.map(|p| p.join(".")).collect::<Vec<_>>();
    if let Some(t) = constant {
        if !constraints.is_empty() {
            return Err(format!("常量形参 {name} 无法同时声明接口约束"));
        }
        Ok(format!("const {name}: {}", ty(file, t)?))
    } else if constraints.is_empty() {
        Ok(name.into())
    } else {
        Ok(format!("{name}: {}", constraints.join(" + ")))
    }
}

fn angles(args: Vec<String>) -> String {
    if args.is_empty() {
        String::new()
    } else {
        format!("<{}>", args.join(", "))
    }
}

fn result_type(file: &File, result: &Option<Type>) -> Text {
    match result {
        None => Ok(String::new()),
        Some(t) => Ok(format!(" -> {}", ty(file, t)?)),
    }
}

/// 名字后面尖括号中的泛型。
pub(super) fn generics(file: &File, r: &Routine) -> Text {
    let mut generics = vec![];
    for name in &r.generics {
        let t = r
            .const_generics
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, t)| t.as_ref());
        let bounds = r.bounds.iter().filter(|(n, _)| n == name).map(|(_, p)| p);
        generics.push(generic(file, name, t, bounds)?);
    }
    Ok(angles(generics))
}

/// 形参表之后、函数体之前的结果、先后约束和承诺。
pub(super) fn promises(file: &File, r: &Routine) -> Text {
    let result = result_type(file, &r.result)?;
    Ok(format!("{result}{}{}", orders(&r.order), claims(&r.claims)))
}

fn signature(file: &File, r: &Routine) -> Text {
    let mut angled = String::new();
    let name = if let Some(owner) = &r.implementation {
        // 实现的泛型及约束由外层 impl 声明，不能在每个方法上重复一遍。
        let [symbol] = r.name.as_slice() else {
            return Err("实现方法名无效".into());
        };
        symbol
            .strip_prefix(owner)
            .and_then(|s| s.strip_prefix('.'))
            .ok_or_else(|| format!("方法 {symbol} 不属于实现 {owner}"))?
            .into()
    } else {
        angled = generics(file, r)?;
        r.name.join(".")
    };
    Ok(format!(
        "{name}{angled}{}{}",
        params(file, &r.params)?,
        result_type(file, &r.result)?
    ))
}

fn claims(claims: &[Claim]) -> String {
    let mut text = String::new();
    for claim in claims {
        match claim {
            Claim::Pure => text.push_str(" pure"),
            Claim::NoSuspend => text.push_str(" nosuspend"),
            Claim::Touches(paths) => {
                text.push_str(" touches ");
                text.push_str(
                    &paths
                        .iter()
                        .map(|p| p.join("."))
                        .collect::<Vec<_>>()
                        .join(", "),
                );
            }
        }
    }
    text
}

fn claims_and_body(file: &File, r: &Routine) -> Text {
    let mut text = claims(&r.claims);
    if let Some(body) = &r.body {
        text.push(' ');
        text.push_str(&block(file, body)?);
    }
    Ok(text)
}

fn routine(file: &File, r: &Routine) -> Text {
    let keyword = match r.flavor {
        RoutineKind::Fn => "fn",
        RoutineKind::Action => "action",
        RoutineKind::Task => "task",
        RoutineKind::System => return Err("已展开的系统例程缺少原始形式应用".into()),
    };
    Ok(format!(
        "{keyword} {}{}{}",
        signature(file, r)?,
        orders(&r.order),
        claims_and_body(file, r)?
    ))
}

pub(super) fn application(file: &File, app: &Application) -> Text {
    let mut text = format!("{} {}", app.form, signature(file, &app.routine)?);
    for (keyword, values) in &app.clauses {
        let mut args = vec![];
        for (optional, value) in values {
            let mut arg = expr(file, value)?;
            if *optional {
                arg = format!("optional {arg}");
            } else if arg.starts_with("optional") {
                arg = format!("({arg})");
            }
            args.push(arg);
        }
        text.push_str(&format!(" {keyword} {}", args.join(", ")));
    }
    text.push_str(&claims_and_body(file, &app.routine)?);
    Ok(text)
}

fn implementation(file: &File, item: &Decl) -> Text {
    let DeclKind::Impl {
        name,
        generics,
        iface,
        for_type,
        assoc,
        store,
        methods,
    } = &item.kind
    else {
        unreachable!()
    };
    let index = file
        .decls
        .iter()
        .position(|d| matches!(&d.kind, DeclKind::Impl { name: n, .. } if n == name))
        .ok_or_else(|| format!("模块中找不到实现 {name}"))?;
    let mut args = vec![];
    for (n, t, bounds) in generics {
        args.push(generic(file, n, t.as_deref(), bounds.iter())?);
    }
    let mut text = format!("impl{} {}", angles(args), iface.join("."));
    let owner = if store.is_some() {
        let Type::Tuple(pair) = for_type else {
            return Err(format!("实现 {name} 缺少类型下标"));
        };
        let [owner, key] = pair.as_slice() else {
            return Err(format!("实现 {name} 的类型下标无效"));
        };
        text.push_str(&format!("<{}>", ty(file, key)?));
        owner
    } else {
        for_type
    };
    text.push_str(&format!(" for {}", ty(file, owner)?));
    if *name != format!("$impl.{index}") {
        text.push_str(&format!(" as {name}"));
    }
    let mut items = vec![];
    for (key, value) in assoc {
        items.push(format!("type {key} = {}", ty(file, value)?));
    }
    if let Some(place) = store {
        items.push(format!("alias store = {}", expr(file, place)?));
    }
    for (i, (_, symbol)) in methods.iter().enumerate() {
        let Some(DeclKind::Routine(r)) = file.decls.get(index + 1 + i).map(|d| &d.kind) else {
            return Err(format!("实现 {name} 缺少紧随其后的方法 {symbol}"));
        };
        if r.name.as_slice() != std::slice::from_ref(symbol)
            || r.implementation.as_ref() != Some(name)
        {
            return Err(format!("实现 {name} 的方法 {symbol} 顺序或归属不符"));
        }
        items.push(routine(file, r)?);
    }
    Ok(format!("{text} {}", braces(items, "\n")))
}

pub(super) fn decl(file: &File, item: &Decl) -> Text {
    use DeclKind::*;
    let mut text = String::new();
    if item.private {
        text.push_str("private ");
    }
    if let Some(old) = &item.was {
        text.push_str(&format!("was {} ", old.join(".")));
    }
    if item.external {
        text.push_str("extern ");
    }
    let body = match &item.kind {
        Record {
            flavor,
            name,
            fields,
        } => {
            let keyword = match flavor {
                faux::ast::Record::Struct => "struct",
                faux::ast::Record::Unique => "unique struct",
                _ => return Err(format!("{name} 缺少展开前的结构声明")),
            };
            if item.external {
                if !fields.is_empty() {
                    return Err(format!("外部结构 {name} 不能写出字段"));
                }
                format!("{keyword} {name}")
            } else {
                format!("{keyword} {name} {}", members(file, fields, &[])?)
            }
        }
        Enum { name, variants } => format!("enum {name} {}", members(file, &[], variants)?),
        Extend {
            target,
            fields,
            variants,
        } => format!(
            "extend {} {}",
            target.join("."),
            members(file, fields, variants)?
        ),
        Interface {
            name,
            assoc,
            methods,
        } => {
            let mut items = vec![];
            let indexed = name == "TypeIndex" && assoc.as_slice() == ["Store"];
            if indexed {
                items.push("type Store: Index<Self>".into());
                items.push("alias store: Store".into());
            } else {
                items.extend(assoc.iter().map(|a| format!("type {a}")));
            }
            for method in methods {
                items.push(routine(file, method)?);
            }
            format!(
                "interface {name}{} {}",
                if indexed { "<T>" } else { "" },
                braces(items, "\n")
            )
        }
        Impl { .. } => implementation(file, item)?,
        Registry { name, entry } => format!("registry {name}: {}", ty(file, entry)?),
        Stage { name, order } => format!("stage {name}{}", orders(order)),
        Phase { name, .. } => return Err(format!("阶段 {name} 缺少展开前的形式应用")),
        Removed => return Err("空位没有原文".into()),
        Define(d) => format!(
            "define {} = {}",
            expr(file, &d.target)?,
            expr(file, &d.value)?
        ),
        Generate {
            name,
            stage,
            order,
            body,
        } => format!(
            "generate {name} in {}{} {}",
            stage.join("."),
            orders(order),
            block(file, body)?
        ),
        Const { name, ty: t, value } => {
            format!("const {name}: {} = {}", ty(file, t)?, expr(file, value)?)
        }
        State {
            name,
            transient,
            param,
            ty: t,
            value,
        } => {
            if *transient {
                text.push_str("transient ");
            }
            let generics = match param {
                Some((n, bounds)) => format!("<{}>", generic(file, n, None, bounds.iter())?),
                None => String::new(),
            };
            let init = if let Some(value) = value {
                let arg = expr(file, value)?;
                if arg.starts_with("default") {
                    format!("({arg})")
                } else {
                    arg
                }
            } else {
                "default".into()
            };
            format!("var {name}{generics}: {} = {init}", ty(file, t)?)
        }
        Routine(r) => routine(file, r)?,
        Patch(p) => patch(file, p)?,
    };
    Ok(text + &body)
}

// 字符串选择器的匹配键使用 Rust Debug 表示，包含 Faux 没有的 Unicode 等转义。
// 先还原字符串，再和普通表达式用同一套 Faux 转义。
fn selector_name(name: &str) -> Text {
    let Some(literal) = name
        .strip_prefix("lit \"")
        .and_then(|s| s.strip_suffix('"'))
    else {
        return Ok(name.into());
    };
    let invalid = || format!("选择器字面量 {name} 的转义无效");
    let mut chars = literal.chars();
    let mut value = String::new();
    while let Some(c) = chars.next() {
        if c != '\\' {
            value.push(c);
            continue;
        }
        value.push(match chars.next() {
            Some('n') => '\n',
            Some('t') => '\t',
            Some('r') => '\r',
            Some('0') => '\0',
            Some(c @ ('"' | '\\')) => c,
            Some('u') if chars.next() == Some('{') => {
                let digits: String = chars.by_ref().take_while(|c| *c != '}').collect();
                u32::from_str_radix(&digits, 16)
                    .ok()
                    .and_then(char::from_u32)
                    .ok_or_else(invalid)?
            }
            _ => return Err(invalid()),
        });
    }
    if format!("lit {value:?}") != name {
        return Err(invalid());
    }
    Ok(format!("lit {}", expr::string(&value)))
}

/// 只生成选择器，不含 `at`。声明边界不写选择器。
pub(super) fn site(site: &Site) -> Text {
    Ok(match site {
        Site::Boundary => String::new(),
        Site::Anchor { name, whole } => format!("{}#{name}", if *whole { "expr " } else { "" }),
        Site::Call { callee, nth } => {
            let index = nth.map_or_else(String::new, |i| format!("[{i}]"));
            format!("call {}{index}", callee.join("."))
        }
        Site::Match { scrutinee } => format!("match {}", scrutinee.join(".")),
        Site::Init { local } => format!("init {local}"),
        Site::Position(p) => format!("@{}:{}", p.line, p.col),
        Site::Structure(steps) => {
            let mut items = vec![];
            for step in steps {
                let mut text = selector_name(&step.name)?;
                if let Some(n) = step.nth {
                    text.push_str(&format!(" #{n}"));
                }
                items.push(text);
            }
            items.join(" > ")
        }
        Site::Clause(index) => {
            let n = u32::try_from(*index)
                .ok()
                .and_then(|i| i.checked_add(1))
                .ok_or_else(|| format!("补丁子句序号 {index} 超出源码可表示的范围"))?;
            format!("clause {n}")
        }
        Site::Node { id: NodeId(0), .. } => return Err("补丁目标节点号不能为零".into()),
        Site::Node { id, whole } => format!("{}node {}", if *whole { "expr " } else { "" }, id.0),
    })
}

fn binders(params: &[Binder]) -> String {
    let names = params.iter().map(|p| p.name.as_str()).collect::<Vec<_>>();
    format!("({})", names.join(", "))
}

pub(super) fn target(path: &[String]) -> Text {
    let Some((name, module)) = path.split_last() else {
        return Err("补丁目标路径为空".into());
    };
    if name.starts_with('$') {
        if module.is_empty() {
            return Err(format!("生成目标 {name} 缺少声明模块"));
        }
        Ok(format!(
            "{}.#generated.{}",
            module.join("."),
            expr::string(name)
        ))
    } else {
        Ok(path.join("."))
    }
}

pub(super) fn advice(file: &File, advice: &Advice) -> Text {
    Ok(match advice {
        Advice::Around {
            params,
            result,
            body,
            linear,
        } => {
            let prefix = if linear.is_some() { "linear " } else { "" };
            format!(
                "{prefix}around{}{} {}",
                binders(params),
                result_type(file, result)?,
                block(file, body)?
            )
        }
        Advice::Before(body) => format!("before {}", block(file, body)?),
        Advice::After { result, body } => {
            let arg = result
                .as_ref()
                .map_or_else(String::new, |b| format!("({})", b.name));
            format!("after{arg} {}", block(file, body)?)
        }
        Advice::Map { result, body } => format!("map({}) {}", result.name, block(file, body)?),
        Advice::Replace { params, body } => {
            format!("replace{} {}", binders(params), block(file, body)?)
        }
        Advice::Case { pattern: p, body } => {
            format!("case {} {}", pattern(file, p)?, block(file, body)?)
        }
        Advice::Adjust { op, amount } => {
            let op = match op {
                Adjust::Add => "add",
                Adjust::Scale => "scale",
                Adjust::AtLeast => "at_least",
                Adjust::AtMost => "at_most",
            };
            format!("{op} {}", expr(file, amount)?)
        }
    })
}

fn patch(file: &File, patch: &Patch) -> Text {
    let mut text = format!("patch {}", patch.name);
    if let Some(condition) = &patch.when {
        text.push_str(&format!(" when {}", expr(file, condition)?));
    }
    text.push_str(&format!(" on {}", target(&patch.target)?));
    if !matches!(patch.site, Site::Boundary) {
        text.push_str(&format!(" at {}", site(&patch.site)?));
    }
    let mut items = vec![];
    if !patch.order.is_empty() {
        items.push(format!("order{}", orders(&patch.order)));
    }
    for clause in &patch.advice {
        items.push(advice(file, clause)?);
    }
    Ok(format!("{text} {}", braces(items, "\n")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    const HEADER: &str = "module test : sim\n";

    pub(super) fn parse(input: &str) -> File {
        let source = faux::SourceFile {
            text: format!("{HEADER}{input}\n"),
            path: "test.fox".into(),
            is_mod: false,
        };
        faux::parse_sources(&[source])
            .unwrap_or_else(|errors| panic!("{input}\n{errors:?}"))
            .remove(0)
            .1
    }

    // 仅忽略语法自身的坐标。保留位置选择器、线性标记、节点号和状态实参。
    fn syntax(file: &File) -> Value {
        fn strip(value: &mut Value) {
            match value {
                Value::Object(fields) => {
                    fields.remove("pos");
                    fields.remove("name_pos");
                    if let Some(mark) = fields.get_mut("linear") {
                        *mark = Value::Bool(!mark.is_null());
                    }
                    fields.values_mut().for_each(strip);
                }
                Value::Array(items) => items.iter_mut().for_each(strip),
                _ => {}
            }
        }
        let mut tree = serde_json::to_value(file).unwrap();
        strip(&mut tree);
        tree
    }

    pub(super) fn round_trip(input: &str) -> String {
        let original = parse(input);
        let source = file(&original).unwrap();
        let body = source.strip_prefix(HEADER).unwrap().trim();
        let rebuilt = parse(body);
        assert_eq!(syntax(&original), syntax(&rebuilt), "{source}");
        assert_eq!(source, file(&rebuilt).unwrap());
        body.into()
    }

    #[test]
    fn declarations_registrations_and_generated_inputs() {
        round_trip(
            r#"
            use lib.core
            use support.*
            use app.data.{Item, Key}
            registry Items: Item
            form item for Items { score: value, has: tags }
            item first score 3 has optional module.key, (optional)
            item second(x: i32) -> i32 score x pure { x }
            stage initialize before base.load after optional setup
            generate insert in initialize after extra { define Items.third = 0 }
            define Items.fourth = Item { value: 0 }
            private was old.Table transient var table<T: Read + core.Index>: [T] = default
            var defaulted: i32 = (default)
            const limit: i32 = 16
            extern unique struct Handle
            private was Value struct Datum { id was key: Key, value: i32 = limit }
            enum Code { Pending, Known(Data, i32) }
            extend Code { Unknown(x: Key, i32) else Code.Pending }
            extend Datum { seen: bool = false }
            extern fn open(name: Text) -> Handle pure
            fn Datum.go<T: Read + Sized, const N: i32>(self: ref Datum, xs: [T; N]) -> i32 { N }
            task tick() after optional prepare touches app.x, y { yield }
            action work() before optional tick nosuspend { return }
            item end score 4
        "#,
        );
    }

    #[test]
    fn implementation_methods_remain_inside_their_owner() {
        let text = round_trip(
            r#"
            interface Head { type Item; fn head(self: ref Self) -> Item }
            impl<T: A + B, const N: i32> Head for [T; N] {
                type Item = T
                fn head(self: ref Self) -> T { self[0] }
            }
            impl Head for (i32, bool) as Pair {
                type Item = i32
                fn head(self) -> i32 { 7 }
            }
            interface TypeIndex<T> { type Store: Index<Self>; alias store: Store }
            impl<T: Item> TypeIndex<T> for Key {
                type Store = Map<Key, T>
                alias store = root.data
            }
        "#,
        );
        assert!(!text.contains("$impl"));
        assert_eq!(text.matches("fn head(").count(), 3);
    }

    #[test]
    fn selectors_and_operation_clauses() {
        round_trip(
            r#"
            patch around when enabled on math.#method.Value.get at call util.rate[2] {
                order after optional first before last
                before { record() }
                after { finish() }
                after(v) { see(v) }
                linear around(a, b) -> i32 { next(a, b) }
                map(v) { v * 2 }
                replace(a, b) { a + b }
            }
            patch clamp on things.Value.#member.total {
                add 2, scale 3, at_least 4, at_most 5
            }
            patch by_anchor on f at expr #weight { around { next() } }
            patch slot on f at #slot { add 1 }
            patch local on f at init x { add 1 }
            patch cases on f at match modules.Result { case More(value) { value } }
            patch point on f at @9:1 { add 2 }
            patch child on f at if > .. > call f #2 > arg 1 > lit "a\n" { add 2 }
        "#,
        );
    }

    #[test]
    fn selector_strings_recover_unicode_and_plain_backslashes() {
        let input = "patch special on f at .. > lit \"a\u{308}\0\r\\\\u{308}\\n\" { add 1 }";
        round_trip(input);
    }

    #[test]
    fn structured_addresses_use_one_based_ordinals_and_explicit_generated_names() {
        round_trip(
            r#"
            patch layer on hooks.extra at clause 2 { add 10 }
            patch leaf on app.rules.#generated."$Entries.cost" at node 7 { replace { 0 } }
            patch exact on data.#generated."$impl.0.apply" at expr node 9 { add 3 }
        "#,
        );
        assert_eq!(site(&Site::Clause(1)).unwrap(), "clause 2");
        assert!(site(&Site::Clause(usize::MAX)).is_err());
        let node = |id, whole| {
            site(&Site::Node {
                id: NodeId(id),
                whole,
            })
        };
        assert_eq!(node(7, false).unwrap(), "node 7");
        assert_eq!(node(9, true).unwrap(), "expr node 9");
        assert!(node(0, true).is_err());
        let generated = ["app".into(), "rules".into(), "$Entries.cost".into()];
        assert_eq!(
            target(&generated).unwrap(),
            r#"app.rules.#generated."$Entries.cost""#
        );
    }

    #[test]
    fn incompatible_expansions_are_not_silently_discarded() {
        let mut data = parse("impl Tag for i32 { fn test() {} }\nitem last score 1");
        data.applications[0].0 = 1;
        assert!(file(&data).unwrap_err().contains("item"));
        data.decls.pop();
        assert!(file(&data).unwrap_err().contains("test"));
    }
}
