use crate::{
    source::{
        MemberSlice, Source, as_path, extract_define_registry_path, extract_enum_variants,
        extract_impl_items, extract_initializer, extract_interface_items, extract_param_defaults,
        extract_patch_when, extract_record_fields, find_matching_open_brace, first_paragraph,
        format_expr, format_mode, format_pattern, trim_edges,
    },
    symbols::{
        DeclCategory, DeclMeta, Item, LinkContext, ParsedModule, SymbolIndex,
        impl_target, inline_code,
    },
};
use faux::ast::{
    Adjust, Advice, Application, Claim, Decl, DeclKind, Field, Form, GenericParams, Order, Param,
    Routine, Site, Variant,
};
use std::collections::{BTreeMap, HashSet};

fn code_block(out: &mut String, text: &str) {
    if text.is_empty() {
        return;
    }
    let fence = "`".repeat(
        3.max(
            1 + text
                .split(|ch| ch != '`')
                .map(str::len)
                .max()
                .unwrap_or(0),
        ),
    );
    out.push_str(&format!("\n{fence}fx\n{text}\n{fence}\n"));
}

fn description(out: &mut String, text: &str) {
    if !text.is_empty() {
        out.push_str(&format!("\n{text}\n"));
    }
}

fn escape_table_cell(text: &str) -> String {
    text.replace('|', "\\|").replace('\r', "").replace('\n', " ")
}

fn render_orders(orders: &[Order], ctx: &LinkContext) -> String {
    orders
        .iter()
        .map(|order| {
            let dir = if order.after { "after" } else { "before" };
            let kw = if order.optional {
                format!("{dir} optional")
            } else {
                dir.to_string()
            };
            format!("{} {}", inline_code(&kw), ctx.link_path(&order.target))
        })
        .collect::<Vec<_>>()
        .join("、")
}

fn render_claims(claims: &[Claim], ctx: &LinkContext) -> String {
    claims
        .iter()
        .map(|claim| match claim {
            Claim::Pure => inline_code("pure"),
            Claim::NoSuspend => inline_code("nosuspend"),
            Claim::Touches(paths) => {
                let targets: Vec<_> = paths.iter().map(|p| ctx.link_path(p)).collect();
                format!("{} {}", inline_code("touches"), targets.join("、"))
            }
        })
        .collect::<Vec<_>>()
        .join("、")
}

fn render_generic_params(generics: &GenericParams, ctx: &LinkContext) -> String {
    generics
        .iter()
        .map(|(name, cty, bounds)| {
            if let Some(ty) = cty {
                format!("{} : {}", inline_code(&format!("const {name}")), ctx.render_type(ty))
            } else if bounds.is_empty() {
                inline_code(name)
            } else {
                let b: Vec<_> = bounds.iter().map(|p| ctx.link_path(p)).collect();
                format!("{}: {}", inline_code(name), b.join(" + "))
            }
        })
        .collect::<Vec<_>>()
        .join("、")
}

fn render_routine_generics(routine: &Routine, ctx: &LinkContext) -> String {
    routine
        .generics
        .iter()
        .map(|name| {
            if let Some((_, cty)) = routine.const_generics.iter().find(|(cn, _)| cn == name) {
                format!(
                    "{}: {}",
                    inline_code(&format!("const {name}")),
                    ctx.render_type(cty)
                )
            } else {
                let bounds: Vec<_> = routine
                    .bounds
                    .iter()
                    .filter(|(bn, _)| bn == name)
                    .map(|(_, path)| ctx.link_path(path))
                    .collect();
                if bounds.is_empty() {
                    inline_code(name)
                } else {
                    format!("{}: {}", inline_code(name), bounds.join(" + "))
                }
            }
        })
        .collect::<Vec<_>>()
        .join("、")
}

fn render_params_table(
    out: &mut String,
    params: &[Param],
    defaults: &[Option<&str>],
    ctx: &LinkContext,
) {
    if params.is_empty() {
        return;
    }
    out.push_str("\n| 参数 | 传递 | 类型 | 默认值 |\n| --- | --- | --- | --- |\n");
    for (idx, param) in params.iter().enumerate() {
        let mode_str = match format_mode(param.mode) {
            "" => "值".to_string(),
            other => inline_code(other),
        };
        let ty_md = escape_table_cell(&ctx.render_type(&param.ty));
        let default_md = if let Some(Some(raw)) = defaults.get(idx) {
            inline_code(&escape_table_cell(raw))
        } else if let Some(expr) = &param.default {
            inline_code(&escape_table_cell(&format_expr(expr)))
        } else {
            "—".to_string()
        };
        out.push_str(&format!(
            "| {} | {mode_str} | {ty_md} | {default_md} |\n",
            inline_code(&param.binder.name)
        ));
    }
}

fn render_site(site: &Site, ctx: &LinkContext) -> String {
    match site {
        Site::Boundary => "声明边界".to_string(),
        Site::Clause(index) => format!("第 {} 个子句入口", index + 1),
        Site::Anchor { name, whole } => {
            if *whole {
                inline_code(&format!("expr #{name}"))
            } else {
                inline_code(&format!("#{name}"))
            }
        }
        Site::Call { callee, nth } => {
            let suffix = nth.map_or(String::new(), |n| format!("[{n}]"));
            if suffix.is_empty() {
                format!("{} {}", inline_code("call"), ctx.link_path(callee))
            } else {
                format!(
                    "{} {}{}",
                    inline_code("call"),
                    ctx.link_path(callee),
                    inline_code(&suffix)
                )
            }
        }
        Site::Match { scrutinee } => {
            format!("{} {}", inline_code("match"), ctx.link_path(scrutinee))
        }
        Site::Init { local } => inline_code(&format!("init {local}")),
        Site::Structure(steps) => {
            let text = steps
                .iter()
                .map(|step| match step.nth {
                    Some(n) => format!("{}#{n}", step.name),
                    None => step.name.clone(),
                })
                .collect::<Vec<_>>()
                .join(" > ");
            inline_code(&text)
        }
        Site::Node { id, whole } => {
            let prefix = if *whole { "expr " } else { "" };
            inline_code(&format!("{prefix}node {}", id.0))
        }
        Site::Position(pos) => inline_code(&format!("@{}:{}", pos.line, pos.col)),
    }
}

fn render_advice_item(advice: &Advice, ctx: &LinkContext) -> String {
    match advice {
        Advice::Around {
            params,
            result,
            linear,
            ..
        } => {
            let kw = if linear.is_some() {
                "linear around"
            } else {
                "around"
            };
            let p = if params.is_empty() {
                String::new()
            } else {
                let names: Vec<_> = params.iter().map(|b| b.name.as_str()).collect();
                format!("({})", names.join(", "))
            };
            let head = inline_code(&format!("{kw}{p}"));
            if let Some(ret) = result {
                format!("{head} -> {}", ctx.render_type(ret))
            } else {
                head
            }
        }
        Advice::Before(_) => inline_code("before"),
        Advice::After { result, .. } => match result {
            Some(binder) => inline_code(&format!("after({})", binder.name)),
            None => inline_code("after"),
        },
        Advice::Map { result, .. } => inline_code(&format!("map({})", result.name)),
        Advice::Replace { params, .. } => {
            if params.is_empty() {
                inline_code("replace")
            } else {
                let names: Vec<_> = params.iter().map(|b| b.name.as_str()).collect();
                inline_code(&format!("replace({})", names.join(", ")))
            }
        }
        Advice::Case { pattern, .. } => {
            inline_code(&format!("case {}", format_pattern(pattern)))
        }
        Advice::Adjust { op, amount } => {
            let kw = match op {
                Adjust::Add => "add",
                Adjust::Scale => "scale",
                Adjust::AtLeast => "at_least",
                Adjust::AtMost => "at_most",
            };
            inline_code(&format!("{kw} {}", format_expr(amount)))
        }
    }
}

fn render_fields_list(
    out: &mut String,
    source: &Source,
    part: &[faux::lexer::Token],
    open: usize,
    fields: &[Field],
    ctx: &LinkContext,
) {
    let slices = extract_record_fields(source, part, open, fields);
    for (field, fslice) in fields.iter().zip(slices.iter()) {
        out.push_str(&format!("\n#### 字段 {}\n", inline_code(&field.name)));
        description(out, &source.docs(fslice.pos));
        let mut meta = vec![format!("类型：{}", ctx.render_type(&field.ty))];
        if let Some(raw_def) = fslice.default_snippet {
            if !raw_def.is_empty() {
                meta.push(format!("默认值：{}", inline_code(raw_def)));
            }
        } else if let Some(expr) = &field.default {
            meta.push(format!("默认值：{}", inline_code(&format_expr(expr))));
        }
        if let Some(was_path) = &field.was {
            meta.push(format!(
                "迁移自：{}",
                inline_code(&format!("was {}", was_path.join(".")))
            ));
        }
        out.push_str(&format!("\n- {}\n", meta.join(" · ")));
        code_block(out, fslice.snippet);
    }
}

fn render_variants_list(
    out: &mut String,
    source: &Source,
    part: &[faux::lexer::Token],
    open: usize,
    variants: &[Variant],
    ctx: &LinkContext,
) {
    let slices = extract_enum_variants(source, part, open, variants);
    for (variant, vslice) in variants.iter().zip(slices.iter()) {
        out.push_str(&format!("\n#### 变体 {}\n", inline_code(&variant.name)));
        description(out, &source.docs(vslice.pos));
        let mut meta = vec![];
        if !variant.payload.is_empty() {
            let payload_parts: Vec<_> = variant
                .payload
                .iter()
                .map(|(binder, ty)| match binder {
                    Some(b) => format!("{}: {}", inline_code(&b.name), ctx.render_type(ty)),
                    None => ctx.render_type(ty),
                })
                .collect();
            meta.push(format!("负载：{}", payload_parts.join("、")));
        }
        if let Some(fb_raw) = vslice.fallback_snippet {
            if !fb_raw.is_empty() {
                meta.push(format!("默认回退（`else`）：{}", inline_code(fb_raw)));
            }
        } else if let Some(fb_expr) = &variant.fallback {
            meta.push(format!(
                "默认回退（`else`）：{}",
                inline_code(&format_expr(fb_expr))
            ));
        }
        if !meta.is_empty() {
            out.push_str(&format!("\n- {}\n", meta.join(" · ")));
        }
        code_block(out, vslice.snippet);
    }
}

/// 类型实现的接口。标准游戏库的标记接口另外注明这个类型是组件还是事件。
fn render_implemented(out: &mut String, parsed: &ParsedModule, name: &str, index: &SymbolIndex) {
    let items: Vec<_> = index
        .implemented_by(&parsed.module_name, name)
        .iter()
        .map(|item| {
            let page = if item.module == parsed.module_name {
                String::new()
            } else {
                format!("{}.md", item.module)
            };
            let role = item.role.map_or(String::new(), |role| format!("（{role}）"));
            format!("[{}]({page}#{}){role}", inline_code(&item.iface_text), item.anchor)
        })
        .collect();
    if !items.is_empty() {
        out.push_str(&format!("\n- 实现接口：{}\n", items.join("、")));
    }
}

/// 目录和索引里跟在名字后面的说明。
fn item_note(parsed: &ParsedModule, meta: &DeclMeta, index: &SymbolIndex) -> String {
    let mut notes = vec![];
    if meta.private {
        notes.push("`private`".to_string());
    }
    if meta.external {
        notes.push("`extern`".to_string());
    }
    if meta.category == DeclCategory::Entry {
        notes.push(inline_code(&meta.kind_keyword));
    }
    let roles = index.implemented_by(&parsed.module_name, &meta.display_name);
    if matches!(meta.category, DeclCategory::Struct | DeclCategory::UniqueStruct | DeclCategory::Enum) {
        notes.extend(roles.iter().filter_map(|item| item.role).map(str::to_string));
    }
    if notes.is_empty() {
        String::new()
    } else {
        format!("（{}）", notes.join("、"))
    }
}

fn render_form(out: &mut String, form: &Form, snippet: &str, ctx: &LinkContext) {
    out.push_str(&format!("\n- 登记到：{}\n", ctx.link_path(&form.registry)));
    code_block(out, snippet);
    if form.fields.is_empty() {
        return;
    }
    out.push_str("\n| 子句 | 条目字段 | 类型 |\n| --- | --- | --- |\n");
    for (clause, field) in &form.fields {
        let clause = if clause == "body" { "函数体（`body`）".to_string() } else { inline_code(clause) };
        let ty = escape_table_cell(ctx.form_field_type(form, field).unwrap_or("—"));
        out.push_str(&format!("| {clause} | {} | {ty} |\n", inline_code(field)));
    }
}

fn render_entry(
    out: &mut String,
    source: &Source,
    part: &[faux::lexer::Token],
    app: &Application,
    ctx: &LinkContext,
) {
    let routine = &app.routine;
    let header = match find_matching_open_brace(part) {
        Some(open) if routine.body.is_some() => &part[..open],
        _ => part,
    };
    code_block(out, source.snippet(header));

    let (form, registry) = ctx.link_form(app);
    out.push_str(&format!("\n- 声明形式：{form}\n"));
    if let Some(registry) = registry {
        out.push_str(&format!("- 登记到：{registry}\n"));
    }
    for (clause, values) in &app.clauses {
        let values: Vec<_> = values
            .iter()
            .map(|(optional, value)| {
                let text = match as_path(value) {
                    Some(path) => ctx.link_clause(&app.form, clause, &path),
                    None => inline_code(&format_expr(value)),
                };
                if *optional { format!("`optional` {text}") } else { text }
            })
            .collect();
        out.push_str(&format!("- {}：{}\n", inline_code(clause), values.join("、")));
    }
    if !routine.claims.is_empty() {
        out.push_str(&format!("- 断言：{}\n", render_claims(&routine.claims, ctx)));
    }
    let defaults = extract_param_defaults(source, header, &routine.params);
    render_params_table(out, &routine.params, &defaults, ctx);
    if let Some(ret) = &routine.result {
        out.push_str(&format!("\n- 返回：{}\n", ctx.render_type(ret)));
    }
}

fn render_places(out: &mut String, source: &Source, places: &[MemberSlice]) {
    if places.is_empty() {
        return;
    }
    out.push_str("\n#### 关联位置\n");
    for place in places {
        let doc = source.docs(place.pos).replace('\n', " ");
        let doc = if doc.is_empty() { doc } else { format!("：{doc}") };
        out.push_str(&format!("\n- {}{doc}\n", inline_code(place.snippet)));
    }
}

fn render_decl(
    out: &mut String,
    parsed: &ParsedModule,
    meta: &DeclMeta,
    source: &Source,
    index: &SymbolIndex,
) {
    let part = trim_edges(&parsed.tokens[meta.token_start..meta.token_end]);

    out.push_str(&format!("\n<a id=\"{}\"></a>\n", meta.anchor));
    if meta.category == DeclCategory::Impl {
        out.push_str(&format!("### {}\n", inline_code(&meta.display_name)));
    } else {
        out.push_str(&format!(
            "### {} {}\n",
            inline_code(&meta.kind_keyword),
            inline_code(&meta.display_name)
        ));
    }
    let base_ctx = LinkContext::new(index, &parsed.module_name, &parsed.file.uses);
    let decl: &Decl = match meta.item {
        Item::Decl(idx) => &parsed.file.decls[idx],
        Item::Form(idx) => {
            let form = &parsed.file.forms[idx];
            description(out, &source.docs(form.pos));
            return render_form(out, form, source.snippet(part), &base_ctx);
        }
        Item::Entry(idx) => {
            let app = &parsed.file.applications[idx].1;
            description(out, &source.docs(app.pos));
            return render_entry(out, source, part, app, &base_ctx);
        }
    };
    description(out, &source.docs(decl.pos));

    match &decl.kind {
        DeclKind::Record { name, fields, .. } => {
            render_implemented(out, parsed, name, index);
            let mut tags = vec![];
            if decl.external {
                tags.push(format!("外部声明：{}", inline_code(&meta.kind_keyword)));
            }
            if let Some(was_path) = &decl.was {
                tags.push(format!(
                    "迁移自：{}",
                    inline_code(&format!("was {}", was_path.join(".")))
                ));
            }
            if !tags.is_empty() {
                out.push_str(&format!("\n- {}\n", tags.join(" · ")));
            }
            if decl.external {
                code_block(out, source.snippet(part));
            } else if let Some(open) = find_matching_open_brace(part) {
                code_block(out, source.snippet(&part[..open]));
                render_fields_list(out, source, part, open, fields, &base_ctx);
            } else {
                code_block(out, source.snippet(part));
            }
        }
        DeclKind::Enum { name, variants } => {
            render_implemented(out, parsed, name, index);
            if let Some(was_path) = &decl.was {
                out.push_str(&format!(
                    "\n- 迁移自：{}\n",
                    inline_code(&format!("was {}", was_path.join(".")))
                ));
            }
            if let Some(open) = find_matching_open_brace(part) {
                code_block(out, source.snippet(&part[..open]));
                render_variants_list(out, source, part, open, variants, &base_ctx);
            } else {
                code_block(out, source.snippet(part));
            }
        }
        DeclKind::Interface {
            name,
            assoc,
            methods,
        } => {
            if let Some(was_path) = &decl.was {
                out.push_str(&format!(
                    "\n- 迁移自：{}\n",
                    inline_code(&format!("was {}", was_path.join(".")))
                ));
            }
            if let Some(open) = find_matching_open_brace(part) {
                code_block(out, source.snippet(&part[..open]));
                let members = extract_interface_items(source, part, open);
                if !assoc.is_empty() {
                    out.push_str("\n#### 关联类型\n");
                    for (idx, assoc_name) in assoc.iter().enumerate() {
                        if let Some(mslice) = members.assoc.get(idx) {
                            let doc = source.docs(mslice.pos);
                            if doc.is_empty() {
                                out.push_str(&format!("\n- {}\n", inline_code(mslice.snippet)));
                            } else {
                                out.push_str(&format!(
                                    "\n- {}：{}\n",
                                    inline_code(mslice.snippet),
                                    doc.replace('\n', " ")
                                ));
                            }
                        } else {
                            out.push_str(&format!(
                                "\n- {}\n",
                                inline_code(&format!("type {assoc_name}"))
                            ));
                        }
                    }
                }
                render_places(out, source, &members.places);
                for (idx, method) in methods.iter().enumerate() {
                    let mname = method.name.join(".");
                    out.push_str(&format!("\n#### 方法 {}\n", inline_code(&mname)));
                    if let Some(mslice) = members.methods.get(idx) {
                        description(out, &source.docs(mslice.pos));
                        code_block(out, mslice.snippet);
                    }
                    let defaults = vec![None; method.params.len()];
                    render_params_table(out, &method.params, &defaults, &base_ctx);
                    if let Some(ret) = &method.result {
                        out.push_str(&format!("\n- 返回：{}\n", base_ctx.render_type(ret)));
                    }
                }
            } else {
                code_block(out, source.snippet(part));
            }

            let impls = index.impls_for(&parsed.module_name, name);
            if !impls.is_empty() {
                out.push_str("\n#### 已有实现\n\n");
                for imp in impls {
                    let impl_href = if imp.module == parsed.module_name {
                        format!("#{}", imp.anchor)
                    } else {
                        format!("{}.md#{}", imp.module, imp.anchor)
                    };
                    let target_md = if let Some(t) = &imp.for_type_target {
                        base_ctx.link_target(&imp.for_type_text, t)
                    } else {
                        inline_code(&imp.for_type_text)
                    };
                    let mod_note = if imp.module == parsed.module_name {
                        "本模块".to_string()
                    } else {
                        format!("模块 [{}]({}.md)", inline_code(&imp.module), imp.module)
                    };
                    out.push_str(&format!(
                        "- [{}]({})（目标类型：{}，{}）\n",
                        inline_code(&imp.title),
                        impl_href,
                        target_md,
                        mod_note
                    ));
                }
            }
        }
        DeclKind::Impl {
            name,
            generics,
            iface,
            for_type,
            assoc,
            store,
            methods,
        } => {
            let (owner, type_index) = impl_target(for_type, store);
            let generic_set: HashSet<String> = generics.iter().map(|(n, _, _)| n.clone()).collect();
            let ctx = LinkContext::new(index, &parsed.module_name, &parsed.file.uses)
                .with_generics(generic_set);

            let open = find_matching_open_brace(part);
            if let Some(open_idx) = open {
                code_block(out, source.snippet(&part[..open_idx]));
            } else {
                code_block(out, source.snippet(part));
            }

            out.push('\n');
            out.push_str(&format!("- 接口：{}\n", ctx.link_path(iface)));
            out.push_str(&format!("- 目标类型：{}\n", ctx.render_type(owner)));
            if let Some(ty) = type_index {
                out.push_str(&format!("- 类型下标：{}\n", ctx.render_type(ty)));
            }
            if !name.starts_with("$impl.") {
                out.push_str(&format!("- 别名（`as`）：{}\n", inline_code(name)));
            }
            if !generics.is_empty() {
                out.push_str(&format!(
                    "- 泛型：{}\n",
                    render_generic_params(generics, &ctx)
                ));
            }

            if let Some(open_idx) = open {
                let members = extract_impl_items(source, part, open_idx);
                if !assoc.is_empty() {
                    out.push_str("\n#### 关联类型绑定\n");
                    for (idx, (assoc_name, assoc_ty)) in assoc.iter().enumerate() {
                        let doc = members
                            .assoc
                            .get(idx)
                            .map(|s| source.docs(s.pos))
                            .unwrap_or_default();
                        if doc.is_empty() {
                            out.push_str(&format!(
                                "\n- {} = {}\n",
                                inline_code(&format!("type {assoc_name}")),
                                ctx.render_type(assoc_ty)
                            ));
                        } else {
                            out.push_str(&format!(
                                "\n- {} = {} — {}\n",
                                inline_code(&format!("type {assoc_name}")),
                                ctx.render_type(assoc_ty),
                                doc.replace('\n', " ")
                            ));
                        }
                    }
                }

                render_places(out, source, &members.places);

                let routines = parsed.impl_routines.get(name);
                for (idx, (method_name, _internal_sym)) in methods.iter().enumerate() {
                    out.push_str(&format!("\n#### 方法 {}\n", inline_code(method_name)));
                    if let Some(mslice) = members.methods.get(idx) {
                        description(out, &source.docs(mslice.pos));
                        code_block(out, mslice.snippet);
                    }
                    if let Some(routine_idx) = routines.and_then(|list| list.get(idx))
                        && let DeclKind::Routine(routine) = &parsed.file.decls[*routine_idx].kind
                    {
                        let defaults = vec![None; routine.params.len()];
                        render_params_table(out, &routine.params, &defaults, &ctx);
                        let mut extras = vec![];
                        if let Some(ret) = &routine.result {
                            extras.push(format!("返回：{}", ctx.render_type(ret)));
                        }
                        if !routine.claims.is_empty() {
                            extras.push(format!("断言：{}", render_claims(&routine.claims, &ctx)));
                        }
                        if !extras.is_empty() {
                            out.push_str(&format!("\n- {}\n", extras.join(" · ")));
                        }
                    }
                }
            }
        }
        DeclKind::Registry { entry, .. } => {
            let mut tags = vec![format!("条目类型：{}", base_ctx.render_type(entry))];
            if let Some(was_path) = &decl.was {
                tags.push(format!(
                    "迁移自：{}",
                    inline_code(&format!("was {}", was_path.join(".")))
                ));
            }
            out.push_str(&format!("\n- {}\n", tags.join(" · ")));
            code_block(out, source.snippet(part));
        }
        DeclKind::Stage { order, .. } => {
            let mut tags = vec![];
            if let Some(was_path) = &decl.was {
                tags.push(format!(
                    "迁移自：{}",
                    inline_code(&format!("was {}", was_path.join(".")))
                ));
            }
            if !order.is_empty() {
                tags.push(format!("顺序：{}", render_orders(order, &base_ctx)));
            }
            if !tags.is_empty() {
                out.push_str(&format!("\n- {}\n", tags.join(" · ")));
            }
            code_block(out, source.snippet(part));
        }
        DeclKind::Define(define) => {
            if let Some(reg_path) = extract_define_registry_path(&define.target) {
                out.push_str(&format!("\n- 注册表：{}\n", base_ctx.link_path(&reg_path)));
            }
            code_block(out, source.snippet(part));
        }
        DeclKind::Generate { stage, order, .. } => {
            let mut tags = vec![format!("数据阶段：{}", base_ctx.link_path(stage))];
            if !order.is_empty() {
                tags.push(format!("顺序：{}", render_orders(order, &base_ctx)));
            }
            if let Some(was_path) = &decl.was {
                tags.push(format!(
                    "迁移自：{}",
                    inline_code(&format!("was {}", was_path.join(".")))
                ));
            }
            out.push_str(&format!("\n- {}\n", tags.join(" · ")));
            if let Some(open) = find_matching_open_brace(part) {
                code_block(out, source.snippet(&part[..open]));
            } else {
                code_block(out, source.snippet(part));
            }
        }
        DeclKind::Const { ty, .. } => {
            let mut tags = vec![format!("类型：{}", base_ctx.render_type(ty))];
            if let Some(was_path) = &decl.was {
                tags.push(format!(
                    "迁移自：{}",
                    inline_code(&format!("was {}", was_path.join(".")))
                ));
            }
            out.push_str(&format!("\n- {}\n", tags.join(" · ")));
            code_block(out, source.snippet(part));
        }
        DeclKind::State { param, ty, value, .. } => {
            let generics: GenericParams =
                param.iter().map(|(name, bounds)| (name.clone(), None, bounds.clone())).collect();
            let ctx = LinkContext::new(index, &parsed.module_name, &parsed.file.uses)
                .with_generics(generics.iter().map(|(name, _, _)| name.clone()).collect());
            let mut tags = vec![format!("类型：{}", ctx.render_type(ty))];
            if !generics.is_empty() {
                tags.push(format!("泛型：{}（每个类型各有一份）", render_generic_params(&generics, &ctx)));
            }
            tags.push(match value {
                Some(_) => format!("初值：{}", inline_code(extract_initializer(source, part))),
                None => "初值：`default`（字段的默认值，没有默认值的取零值）".to_string(),
            });
            if let Some(was_path) = &decl.was {
                tags.push(format!(
                    "迁移自：{}",
                    inline_code(&format!("was {}", was_path.join(".")))
                ));
            }
            out.push_str(&format!("\n- {}\n", tags.join(" · ")));
            code_block(out, source.snippet(part));
        }
        DeclKind::Phase { .. } => unreachable!("阶段由库的声明形式写出，语法分析不单独产生"),
        DeclKind::Removed => unreachable!("空位只出现在归档的语法里"),
        DeclKind::Routine(routine) => {
            let generic_set: HashSet<String> = routine.generics.iter().cloned().collect();
            let ctx = LinkContext::new(index, &parsed.module_name, &parsed.file.uses)
                .with_generics(generic_set);

            let header_tokens = if routine.body.is_some()
                && let Some(open) = find_matching_open_brace(part)
            {
                &part[..open]
            } else {
                part
            };
            code_block(out, source.snippet(header_tokens));

            let mut tags = vec![];
            if decl.external {
                tags.push("外部声明：`extern`".to_string());
            }
            if let Some(was_path) = &decl.was {
                tags.push(format!(
                    "迁移自：{}",
                    inline_code(&format!("was {}", was_path.join(".")))
                ));
            }
            if !routine.generics.is_empty() {
                tags.push(format!("泛型：{}", render_routine_generics(routine, &ctx)));
            }
            if !routine.order.is_empty() {
                tags.push(format!("顺序：{}", render_orders(&routine.order, &ctx)));
            }
            if !routine.claims.is_empty() {
                tags.push(format!("断言：{}", render_claims(&routine.claims, &ctx)));
            }
            if !tags.is_empty() {
                out.push_str(&format!("\n- {}\n", tags.join(" · ")));
            }

            let defaults = extract_param_defaults(source, header_tokens, &routine.params);
            render_params_table(out, &routine.params, &defaults, &ctx);
            if let Some(ret) = &routine.result {
                out.push_str(&format!("\n- 返回：{}\n", ctx.render_type(ret)));
            }
        }
        DeclKind::Extend {
            target,
            fields,
            variants,
        } => {
            out.push_str(&format!("\n- 扩展目标：{}\n", base_ctx.link_path(target)));
            if let Some(open) = find_matching_open_brace(part) {
                code_block(out, source.snippet(&part[..open]));
                if !fields.is_empty() {
                    render_fields_list(out, source, part, open, fields, &base_ctx);
                }
                if !variants.is_empty() {
                    render_variants_list(out, source, part, open, variants, &base_ctx);
                }
            } else {
                code_block(out, source.snippet(part));
            }
        }
        DeclKind::Patch(patch) => {
            let header_tokens = find_matching_open_brace(part)
                .map(|open| &part[..open])
                .unwrap_or(part);
            code_block(out, source.snippet(header_tokens));

            out.push('\n');
            if let Some(when_expr) = &patch.when {
                let when_text = extract_patch_when(source, header_tokens)
                    .map(str::to_string)
                    .unwrap_or_else(|| format_expr(when_expr));
                out.push_str(&format!("- 条件（`when`）：{}\n", inline_code(&when_text)));
            }
            out.push_str(&format!(
                "- 目标（`on`）：{}\n",
                base_ctx.link_edit_target(&patch.target)
            ));
            out.push_str(&format!(
                "- 落点（`at`）：{}\n",
                render_site(&patch.site, &base_ctx)
            ));
            if !patch.order.is_empty() {
                out.push_str(&format!(
                    "- 顺序：{}\n",
                    render_orders(&patch.order, &base_ctx)
                ));
            }
            if !patch.advice.is_empty() {
                let summaries: Vec<_> = patch
                    .advice
                    .iter()
                    .map(|adv| render_advice_item(adv, &base_ctx))
                    .collect();
                out.push_str(&format!("- 修改摘要：{}\n", summaries.join("、")));
            }
        }
    }
}

pub fn render_module(parsed: &ParsedModule, index: &SymbolIndex) -> String {
    let source = Source::new(&parsed.text);
    let mut out = format!(
        "# {}\n\n执行域：{}\n",
        inline_code(&parsed.module_name),
        inline_code(&parsed.file.domain)
    );
    description(&mut out, &parsed.module_docs);

    if parsed.decl_metas.is_empty() {
        out.push_str("\n本模块没有声明。\n");
        return out;
    }

    // 按类别分组，同时保留各组内的源码声明顺序。
    let mut grouped: BTreeMap<DeclCategory, Vec<&DeclMeta>> = BTreeMap::new();
    for meta in &parsed.decl_metas {
        grouped.entry(meta.category).or_default().push(meta);
    }

    // 模块页内目录（TOC）
    out.push_str("\n## 目录\n\n");
    for &cat in DeclCategory::ALL {
        let Some(items) = grouped.get(&cat) else {
            continue;
        };
        out.push_str(&format!("- [{}](#{})\n", cat.label(), cat.section_anchor()));
        for meta in items {
            let suffix = item_note(parsed, meta, index);
            out.push_str(&format!(
                "  - [{}](#{}){suffix}\n",
                inline_code(&meta.display_name),
                meta.anchor
            ));
        }
    }

    for &cat in DeclCategory::ALL {
        let Some(items) = grouped.get(&cat) else {
            continue;
        };
        out.push_str(&format!(
            "\n<a id=\"{}\"></a>\n## {}\n",
            cat.section_anchor(),
            cat.label()
        ));
        for meta in items {
            render_decl(&mut out, parsed, meta, &source, index);
        }
    }

    out
}

pub fn render_index(modules: &[ParsedModule], index: &SymbolIndex) -> String {
    let mut sorted: Vec<&ParsedModule> = modules.iter().collect();
    sorted.sort_by(|a, b| a.module_name.cmp(&b.module_name));

    let total_decls: usize = sorted.iter().map(|m| m.decl_metas.len()).sum();
    let mut domain_counts: BTreeMap<&str, usize> = BTreeMap::new();
    let mut cat_entries: BTreeMap<DeclCategory, Vec<(&ParsedModule, &DeclMeta)>> = BTreeMap::new();

    for parsed in &sorted {
        *domain_counts.entry(parsed.file.domain.as_str()).or_insert(0) += 1;
        for meta in &parsed.decl_metas {
            cat_entries
                .entry(meta.category)
                .or_default()
                .push((parsed, meta));
        }
    }

    let domain_summary = domain_counts
        .iter()
        .map(|(dom, cnt)| format!("{} {}", inline_code(dom), cnt))
        .collect::<Vec<_>>()
        .join(" · ");

    let mut out = String::from("# Faux 文档索引\n\n");
    out.push_str(&format!(
        "共收录 **{}** 个模块、**{}** 项声明",
        sorted.len(),
        total_decls
    ));
    if !domain_summary.is_empty() {
        out.push_str(&format!("（执行域分布：{domain_summary}）"));
    }
    out.push_str("。\n");

    out.push_str("\n## 模块列表\n\n");
    out.push_str("| 模块 | 执行域 | 声明数 | 分类构成 | 摘要 |\n");
    out.push_str("| --- | --- | ---: | --- | --- |\n");
    for parsed in &sorted {
        let mut per_mod_cats: BTreeMap<DeclCategory, usize> = BTreeMap::new();
        for meta in &parsed.decl_metas {
            *per_mod_cats.entry(meta.category).or_insert(0) += 1;
        }
        let breakdown = if per_mod_cats.is_empty() {
            "—".to_string()
        } else {
            DeclCategory::ALL
                .iter()
                .filter_map(|c| per_mod_cats.get(c).map(|n| format!("{} {n}", c.label())))
                .collect::<Vec<_>>()
                .join(" · ")
        };
        let summary = first_paragraph(&parsed.module_docs);
        let summary_cell = if summary.is_empty() {
            "—".to_string()
        } else {
            escape_table_cell(&summary)
        };
        out.push_str(&format!(
            "| [{}]({}.md) | {} | {} | {} | {} |\n",
            inline_code(&parsed.module_name),
            parsed.module_name,
            inline_code(&parsed.file.domain),
            parsed.decl_metas.len(),
            escape_table_cell(&breakdown),
            summary_cell
        ));
    }

    out.push_str("\n## 声明分类速查\n\n");
    if cat_entries.is_empty() {
        out.push_str("当前没有收录任何声明。\n");
        return out;
    }

    out.push_str("| 类别 | 数量 |\n| --- | ---: |\n");
    for &cat in DeclCategory::ALL {
        if let Some(items) = cat_entries.get(&cat) {
            out.push_str(&format!(
                "| [{}](#index-{}) | {} |\n",
                cat.label(),
                cat.anchor_prefix(),
                items.len()
            ));
        }
    }

    for &cat in DeclCategory::ALL {
        let Some(items) = cat_entries.get(&cat) else {
            continue;
        };
        out.push_str(&format!(
            "\n<a id=\"index-{}\"></a>\n### {}（{}）\n\n",
            cat.anchor_prefix(),
            cat.label(),
            items.len()
        ));
        for (parsed, meta) in items {
            let mod_name = &parsed.module_name;
            out.push_str(&format!(
                "- [{}]({}.md#{}){} — [{}]({}.md)\n",
                inline_code(&meta.display_name),
                mod_name,
                meta.anchor,
                if meta.external && !meta.private { String::new() } else { item_note(parsed, meta, index) },
                inline_code(mod_name),
                mod_name
            ));
        }
    }

    out
}

#[test]
fn structured_clause_sites_use_the_public_one_based_ordinal() {
    let index = SymbolIndex::build(&[]);
    let ctx = LinkContext::new(&index, "host", &[]);
    assert_eq!(render_site(&Site::Clause(1), &ctx), "第 2 个子句入口");
}

#[test]
fn generated_and_numbered_addresses_keep_their_source_spelling() {
    let index = SymbolIndex::build(&[]);
    let ctx = LinkContext::new(&index, "host", &[]);
    let id = faux::ast::NodeId(42);
    for (whole, text) in [(false, "node 42"), (true, "expr node 42")] {
        assert_eq!(render_site(&Site::Node { id, whole }, &ctx), inline_code(text));
    }
    assert_eq!(
        ctx.link_edit_target(&["quote".into(), "$Stock.item".into()]),
        inline_code(r#"quote.#generated."$Stock.item""#)
    );
}
