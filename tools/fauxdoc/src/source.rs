use faux::{
    ast::{BinOp, Expr, ExprKind, Field, Mode, Param, Pattern, Type, UnOp, Variant},
    lexer::{Pos, Tok, Token},
};

pub struct Source<'a> {
    text: &'a str,
    lines: Vec<usize>,
}

impl<'a> Source<'a> {
    pub fn new(text: &'a str) -> Self {
        Self {
            text,
            lines: std::iter::once(0)
                .chain(text.match_indices('\n').map(|(at, _)| at + 1))
                .collect(),
        }
    }

    pub fn offset(&self, pos: Pos) -> usize {
        if pos.line == 0 || self.lines.is_empty() {
            return 0;
        }
        let row = (pos.line as usize).saturating_sub(1).min(self.lines.len() - 1);
        let start = self.lines[row];
        let end = self.lines.get(row + 1).copied().unwrap_or(self.text.len());
        let col = (pos.col as usize).saturating_sub(1);
        start
            + self.text[start..end]
                .char_indices()
                .nth(col)
                .map_or(end - start, |(at, _)| at)
    }

    pub fn docs(&self, pos: Pos) -> String {
        if pos.line == 0 || self.lines.is_empty() {
            return String::new();
        }
        let row = (pos.line as usize).saturating_sub(1).min(self.lines.len() - 1);
        let start = self.lines[row];
        let off = self.offset(pos);
        if off < start || !self.text[start..off].trim().is_empty() {
            return String::new();
        }
        let mut lines: Vec<_> = self.text[..start]
            .lines()
            .rev()
            .map_while(|line| line.trim_start().strip_prefix("///"))
            .map(|line| line.strip_prefix(' ').unwrap_or(line))
            .collect();
        lines.reverse();
        lines.join("\n")
    }

    pub fn snippet(&self, tokens: &[Token]) -> &'a str {
        let tokens = trim_edges(tokens);
        let Some(first_tok) = tokens.first() else {
            return "";
        };
        let last = tokens.last().unwrap();
        let start = self.offset(last.pos);
        let rest = &self.text[start..];
        let Some(first) = rest.chars().next() else {
            return "";
        };
        let length = match &last.tok {
            Tok::Ident(_) if first.is_alphabetic() || first == '_' => rest
                .chars()
                .take_while(|ch| ch.is_alphanumeric() || *ch == '_')
                .map(char::len_utf8)
                .sum(),
            Tok::Ident(_) if rest.starts_with("???") => 3,
            Tok::Int(raw) | Tok::Decimal(raw) => raw.len(),
            Tok::Sym(symbol) if rest.starts_with(symbol) => symbol.len(),
            Tok::Str(_) => {
                let mut chars = rest.char_indices().skip(1);
                loop {
                    match chars.next() {
                        Some((at, '"')) => break at + 1,
                        Some((_, '\\')) => {
                            chars.next();
                        }
                        Some(_) => {}
                        None => break rest.len(),
                    }
                }
            }
            _ => first.len_utf8(),
        };
        let begin = self.offset(first_tok.pos);
        let end = (start + length).min(self.text.len());
        if begin <= end {
            &self.text[begin..end]
        } else {
            ""
        }
    }
}

pub fn trim_edges(mut tokens: &[Token]) -> &[Token] {
    while matches!(tokens.first().map(|t| &t.tok), Some(Tok::Newline | Tok::Sym(";"))) {
        tokens = &tokens[1..];
    }
    while matches!(tokens.last().map(|t| &t.tok), Some(Tok::Newline | Tok::Sym(";"))) {
        tokens = &tokens[..tokens.len() - 1];
    }
    tokens
}

pub fn trim_trailing_seps(mut tokens: &[Token]) -> &[Token] {
    while matches!(
        tokens.last().map(|t| &t.tok),
        Some(Tok::Newline | Tok::Sym(",") | Tok::Sym(";"))
    ) {
        tokens = &tokens[..tokens.len() - 1];
    }
    tokens
}

/// 从末尾 `}` 逆向匹配对应的 `{`。
pub fn find_matching_open_brace(tokens: &[Token]) -> Option<usize> {
    if !matches!(tokens.last().map(|t| &t.tok), Some(Tok::Sym("}"))) {
        return None;
    }
    let mut depth = 0usize;
    for (idx, token) in tokens.iter().enumerate().rev() {
        match token.tok {
            Tok::Sym("}") => depth += 1,
            Tok::Sym("{") => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(idx);
                }
            }
            _ => {}
        }
    }
    None
}

pub struct FieldSlice<'a> {
    pub pos: Pos,
    pub snippet: &'a str,
    pub default_snippet: Option<&'a str>,
}

/// 检查 `tokens[at..]` 是否匹配 `<field.name> [was <field.was>] :`，若匹配则返回 `:` 的下标。
fn match_field_header(tokens: &[Token], at: usize, field: &Field) -> Option<usize> {
    let Tok::Ident(name) = &tokens.get(at)?.tok else {
        return None;
    };
    if name != &field.name {
        return None;
    }
    let mut i = at + 1;
    if let Some(was_path) = &field.was {
        if !matches!(&tokens.get(i)?.tok, Tok::Ident(w) if w == "was") {
            return None;
        }
        i += 1;
        for (seg_idx, seg) in was_path.iter().enumerate() {
            if seg_idx > 0 {
                if tokens.get(i)?.tok != Tok::Sym(".") {
                    return None;
                }
                i += 1;
            }
            if !matches!(&tokens.get(i)?.tok, Tok::Ident(s) if s == seg) {
                return None;
            }
            i += 1;
        }
    }
    if tokens.get(i)?.tok == Tok::Sym(":") {
        Some(i)
    } else {
        None
    }
}

pub fn extract_record_fields<'a>(
    source: &Source<'a>,
    tokens: &[Token],
    open: usize,
    fields: &[Field],
) -> Vec<FieldSlice<'a>> {
    if fields.is_empty() || open + 1 >= tokens.len() {
        return vec![];
    }
    let close = tokens.len() - 1;
    let mut starts: Vec<(usize, usize)> = Vec::with_capacity(fields.len());
    let mut depth = 0usize;
    for at in open + 1..close {
        if depth == 0
            && let Some(field) = fields.get(starts.len())
            && let Some(colon) = match_field_header(tokens, at, field)
        {
            starts.push((at, colon));
        }
        match tokens[at].tok {
            Tok::Sym("(" | "[" | "{") => depth += 1,
            Tok::Sym(")" | "]" | "}") => depth = depth.saturating_sub(1),
            _ => {}
        }
    }

    let mut result = Vec::with_capacity(fields.len());
    for (idx, field) in fields.iter().enumerate() {
        let Some(&(start, colon)) = starts.get(idx) else {
            result.push(FieldSlice {
                pos: Pos { line: 0, col: 0 },
                snippet: "",
                default_snippet: None,
            });
            continue;
        };
        let raw_end = starts.get(idx + 1).map_or(close, |&(next_start, _)| next_start);
        let slice = trim_trailing_seps(&tokens[start..raw_end]);
        let snippet = source.snippet(slice);
        let default_snippet = if field.default.is_some() {
            let rel_colon = colon - start;
            let mut d = 0usize;
            let mut eq_idx = None;
            for (k, tok) in slice.iter().enumerate().skip(rel_colon + 1) {
                match tok.tok {
                    Tok::Sym("(" | "[" | "{") => d += 1,
                    Tok::Sym(")" | "]" | "}") => d = d.saturating_sub(1),
                    Tok::Sym("=") if d == 0 => {
                        eq_idx = Some(k);
                        break;
                    }
                    _ => {}
                }
            }
            eq_idx.map(|k| source.snippet(&slice[k + 1..]))
        } else {
            None
        };
        result.push(FieldSlice {
            pos: tokens[start].pos,
            snippet,
            default_snippet,
        });
    }
    result
}

pub struct VariantSlice<'a> {
    pub pos: Pos,
    pub snippet: &'a str,
    pub fallback_snippet: Option<&'a str>,
}

fn skip_balanced(
    tokens: &[Token],
    mut i: usize,
    close_limit: usize,
    open_sym: &'static str,
    close_sym: &'static str,
) -> usize {
    if i >= close_limit || tokens[i].tok != Tok::Sym(open_sym) {
        return i;
    }
    let mut depth = 0usize;
    while i < close_limit {
        if tokens[i].tok == Tok::Sym(open_sym) {
            depth += 1;
        } else if tokens[i].tok == Tok::Sym(close_sym) {
            depth = depth.saturating_sub(1);
            if depth == 0 {
                return i + 1;
            }
        }
        i += 1;
    }
    i
}

fn looks_like_variant_start(tokens: &[Token], at: usize, close: usize, variant: &Variant) -> bool {
    let Some(tok) = tokens.get(at) else {
        return false;
    };
    if !matches!(&tok.tok, Tok::Ident(n) if n == &variant.name) {
        return false;
    }
    let next = at + 1;
    if !variant.payload.is_empty() {
        return tokens.get(next).is_some_and(|t| t.tok == Tok::Sym("("));
    }
    let mut probe = next;
    while probe < close && tokens[probe].tok == Tok::Newline {
        probe += 1;
    }
    if variant.fallback.is_some()
        && matches!(tokens.get(probe).map(|t| &t.tok), Some(Tok::Ident(w)) if w == "else")
    {
        return true;
    }
    matches!(
        tokens.get(next).map(|t| &t.tok),
        Some(Tok::Sym(",") | Tok::Newline | Tok::Sym("}")) | None
    )
}

pub fn extract_enum_variants<'a>(
    source: &Source<'a>,
    tokens: &[Token],
    open: usize,
    variants: &[Variant],
) -> Vec<VariantSlice<'a>> {
    if variants.is_empty() || open + 1 >= tokens.len() {
        return vec![];
    }
    let close = tokens.len() - 1;
    let mut i = open + 1;
    let mut result = Vec::with_capacity(variants.len());

    for (vi, variant) in variants.iter().enumerate() {
        while i < close && matches!(tokens[i].tok, Tok::Newline | Tok::Sym(",")) {
            i += 1;
        }
        let mut depth = 0usize;
        while i < close {
            if depth == 0 && looks_like_variant_start(tokens, i, close, variant) {
                break;
            }
            match tokens[i].tok {
                Tok::Sym("(" | "[" | "{") => depth += 1,
                Tok::Sym(")" | "]" | "}") => depth = depth.saturating_sub(1),
                _ => {}
            }
            i += 1;
        }
        if i >= close {
            result.push(VariantSlice {
                pos: Pos { line: 0, col: 0 },
                snippet: "",
                fallback_snippet: None,
            });
            continue;
        }
        let start = i;
        i += 1;
        if tokens.get(i).is_some_and(|t| t.tok == Tok::Sym("(")) {
            i = skip_balanced(tokens, i, close, "(", ")");
        }
        let mut fallback_snippet = None;
        if variant.fallback.is_some() {
            let mut probe = i;
            while probe < close && tokens[probe].tok == Tok::Newline {
                probe += 1;
            }
            if matches!(tokens.get(probe).map(|t| &t.tok), Some(Tok::Ident(w)) if w == "else") {
                let else_expr_start = probe + 1;
                i = else_expr_start;
                if let Some(next_variant) = variants.get(vi + 1) {
                    let mut d = 0usize;
                    let mut after_sep = false;
                    while i < close {
                        if d == 0 && after_sep && looks_like_variant_start(tokens, i, close, next_variant) {
                            break;
                        }
                        match tokens[i].tok {
                            Tok::Sym("(" | "[" | "{") => {
                                d += 1;
                                after_sep = false;
                            }
                            Tok::Sym(")" | "]" | "}") => {
                                d = d.saturating_sub(1);
                                after_sep = false;
                            }
                            Tok::Sym(",") | Tok::Newline if d == 0 => {
                                after_sep = true;
                            }
                            _ => {
                                if d == 0 {
                                    after_sep = false;
                                }
                            }
                        }
                        i += 1;
                    }
                } else {
                    i = close;
                }
                let fb_tokens = trim_trailing_seps(&tokens[else_expr_start..i]);
                fallback_snippet = Some(source.snippet(fb_tokens));
            }
        }
        let slice = trim_trailing_seps(&tokens[start..i]);
        result.push(VariantSlice {
            pos: tokens[start].pos,
            snippet: source.snippet(slice),
            fallback_snippet,
        });
    }
    result
}

pub struct MemberSlice<'a> {
    pub pos: Pos,
    pub snippet: &'a str,
}

pub struct BlockMembers<'a> {
    pub assoc: Vec<MemberSlice<'a>>,
    /// `alias store` 关联位置。
    pub places: Vec<MemberSlice<'a>>,
    pub methods: Vec<MemberSlice<'a>>,
}

/// 提取 `interface { ... }` 内的关联类型、关联位置与方法签名。
pub fn extract_interface_items<'a>(
    source: &Source<'a>,
    tokens: &[Token],
    open: usize,
) -> BlockMembers<'a> {
    let mut assoc = vec![];
    let mut places = vec![];
    let mut methods = vec![];
    if open + 1 >= tokens.len() {
        return BlockMembers { assoc, places, methods };
    }
    let close = tokens.len() - 1;
    let mut i = open + 1;
    while i < close {
        while i < close && matches!(tokens[i].tok, Tok::Newline | Tok::Sym(";")) {
            i += 1;
        }
        if i >= close {
            break;
        }
        let start = i;
        let is_type = matches!(&tokens[i].tok, Tok::Ident(w) if w == "type");
        let is_place = matches!(&tokens[i].tok, Tok::Ident(w) if w == "alias");
        let is_fn = matches!(&tokens[i].tok, Tok::Ident(w) if w == "fn");
        let mut depth = 0usize;
        while i < close {
            if depth == 0 && matches!(tokens[i].tok, Tok::Newline | Tok::Sym(";")) {
                break;
            }
            match tokens[i].tok {
                Tok::Sym("(" | "[" | "{") => depth += 1,
                Tok::Sym(")" | "]" | "}") => depth = depth.saturating_sub(1),
                _ => {}
            }
            i += 1;
        }
        let slice = trim_edges(&tokens[start..i]);
        let item = MemberSlice {
            pos: tokens[start].pos,
            snippet: source.snippet(slice),
        };
        if is_type {
            assoc.push(item);
        } else if is_place {
            places.push(item);
        } else if is_fn {
            methods.push(item);
        }
    }
    BlockMembers { assoc, places, methods }
}

/// 提取 `impl { ... }` 内的关联类型绑定、关联位置与实现方法（仅取方法签名，不含方法体）。
pub fn extract_impl_items<'a>(
    source: &Source<'a>,
    tokens: &[Token],
    open: usize,
) -> BlockMembers<'a> {
    let mut assoc = vec![];
    let mut places = vec![];
    let mut methods = vec![];
    if open + 1 >= tokens.len() {
        return BlockMembers { assoc, places, methods };
    }
    let close = tokens.len() - 1;
    let mut i = open + 1;
    while i < close {
        while i < close && matches!(tokens[i].tok, Tok::Newline | Tok::Sym(";")) {
            i += 1;
        }
        if i >= close {
            break;
        }
        let start = i;
        let is_type = matches!(&tokens[i].tok, Tok::Ident(w) if w == "type");
        if is_type || matches!(&tokens[i].tok, Tok::Ident(w) if w == "alias") {
            let mut depth = 0usize;
            while i < close {
                if depth == 0 && matches!(tokens[i].tok, Tok::Newline | Tok::Sym(";")) {
                    break;
                }
                match tokens[i].tok {
                    Tok::Sym("(" | "[" | "{") => depth += 1,
                    Tok::Sym(")" | "]" | "}") => depth = depth.saturating_sub(1),
                    _ => {}
                }
                i += 1;
            }
            let slice = trim_edges(&tokens[start..i]);
            let item = MemberSlice {
                pos: tokens[start].pos,
                snippet: source.snippet(slice),
            };
            if is_type {
                assoc.push(item);
            } else {
                places.push(item);
            }
        } else if matches!(&tokens[i].tok, Tok::Ident(w) if w == "fn") {
            let mut paren = 0usize;
            let mut bracket = 0usize;
            let mut body_open = None;
            while i < close {
                match tokens[i].tok {
                    Tok::Sym("(") => paren += 1,
                    Tok::Sym(")") => paren = paren.saturating_sub(1),
                    Tok::Sym("[") => bracket += 1,
                    Tok::Sym("]") => bracket = bracket.saturating_sub(1),
                    Tok::Sym("{") if paren == 0 && bracket == 0 => {
                        body_open = Some(i);
                        break;
                    }
                    _ => {}
                }
                i += 1;
            }
            let sig_end = body_open.unwrap_or(i);
            let slice = trim_edges(&tokens[start..sig_end]);
            methods.push(MemberSlice {
                pos: tokens[start].pos,
                snippet: source.snippet(slice),
            });
            if let Some(open_b) = body_open {
                i = skip_balanced(tokens, open_b, close, "{", "}");
            }
        } else {
            i += 1;
        }
    }
    BlockMembers { assoc, places, methods }
}

/// 从函数/方法头部的参数列表 `(...)` 中提取每个参数的默认值源码片段。
pub fn extract_param_defaults<'a>(
    source: &Source<'a>,
    header_tokens: &[Token],
    params: &[Param],
) -> Vec<Option<&'a str>> {
    if params.is_empty() {
        return vec![];
    }
    // 找到参数列表的外层 `(`：跳过 `fn`、名字、以及可选 `<...>` 泛型列表。
    let mut i = 0usize;
    let mut angle = 0usize;
    let mut open_paren = None;
    while i < header_tokens.len() {
        match header_tokens[i].tok {
            Tok::Sym("<") => angle += 1,
            Tok::Sym(">") => angle = angle.saturating_sub(1),
            Tok::Sym(">>") => angle = angle.saturating_sub(2),
            Tok::Sym("(") if angle == 0 => {
                open_paren = Some(i);
                break;
            }
            _ => {}
        }
        i += 1;
    }
    let Some(open) = open_paren else {
        return vec![None; params.len()];
    };
    let close = skip_balanced(header_tokens, open, header_tokens.len(), "(", ")")
        .saturating_sub(1);
    if close <= open {
        return vec![None; params.len()];
    }
    let inner = &header_tokens[open + 1..close];
    let mut segments: Vec<&[Token]> = vec![];
    let mut seg_start = 0usize;
    let mut paren = 0usize;
    let mut bracket = 0usize;
    let mut brace = 0usize;
    let mut ang = 0usize;
    for (idx, tok) in inner.iter().enumerate() {
        match tok.tok {
            Tok::Sym("(") => paren += 1,
            Tok::Sym(")") => paren = paren.saturating_sub(1),
            Tok::Sym("[") => bracket += 1,
            Tok::Sym("]") => bracket = bracket.saturating_sub(1),
            Tok::Sym("{") => brace += 1,
            Tok::Sym("}") => brace = brace.saturating_sub(1),
            Tok::Sym("<") => ang += 1,
            Tok::Sym(">") => ang = ang.saturating_sub(1),
            Tok::Sym(">>") => ang = ang.saturating_sub(2),
            Tok::Sym(",") if paren == 0 && bracket == 0 && brace == 0 && ang == 0 => {
                let s = trim_edges(&inner[seg_start..idx]);
                if !s.is_empty() {
                    segments.push(s);
                }
                seg_start = idx + 1;
            }
            _ => {}
        }
    }
    let tail = trim_edges(&inner[seg_start..]);
    if !tail.is_empty() {
        segments.push(tail);
    }

    params
        .iter()
        .enumerate()
        .map(|(idx, param)| {
            if param.default.is_none() {
                return None;
            }
            let seg = segments.get(idx)?;
            let mut d = 0usize;
            for (k, tok) in seg.iter().enumerate() {
                match tok.tok {
                    Tok::Sym("(" | "[" | "{") => d += 1,
                    Tok::Sym(")" | "]" | "}") => d = d.saturating_sub(1),
                    Tok::Sym("=") if d == 0 => {
                        return Some(source.snippet(&seg[k + 1..]));
                    }
                    _ => {}
                }
            }
            None
        })
        .collect()
}

/// 取声明里第一个 `=` 之后的源码，例如 `var x: T = 初值` 的初值。
pub fn extract_initializer<'a>(source: &Source<'a>, tokens: &[Token]) -> &'a str {
    tokens
        .iter()
        .position(|token| token.tok == Tok::Sym("="))
        .map_or("", |at| source.snippet(&tokens[at + 1..]))
}

/// 从 `patch name when <expr> on <target> ...` 头部提取 `when` 条件源码。
pub fn extract_patch_when<'a>(source: &Source<'a>, header_tokens: &[Token]) -> Option<&'a str> {
    let mut depth = 0usize;
    let mut when_pos = None;
    let mut on_pos = None;
    for (idx, tok) in header_tokens.iter().enumerate() {
        match &tok.tok {
            Tok::Sym("(" | "[" | "{") => depth += 1,
            Tok::Sym(")" | "]" | "}") => depth = depth.saturating_sub(1),
            Tok::Ident(w) if depth == 0 && w == "when" && when_pos.is_none() => {
                when_pos = Some(idx);
            }
            Tok::Ident(w) if depth == 0 && w == "on" && when_pos.is_some() => {
                on_pos = Some(idx);
                break;
            }
            _ => {}
        }
    }
    let (w, o) = (when_pos?, on_pos?);
    let slice = trim_edges(&header_tokens[w + 1..o]);
    if slice.is_empty() {
        None
    } else {
        Some(source.snippet(slice))
    }
}

pub fn first_paragraph(docs: &str) -> String {
    let mut lines = vec![];
    for line in docs.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            if !lines.is_empty() {
                break;
            }
        } else {
            lines.push(trimmed);
        }
    }
    lines.join(" ")
}

pub fn format_mode(mode: Mode) -> &'static str {
    match mode {
        Mode::Value => "",
        Mode::Ref => "ref",
        Mode::Inout => "inout",
        Mode::Own => "own",
    }
}

/// 没有返回值的函数类型可以不写箭头。
pub fn is_unit(ty: &Type) -> bool {
    matches!(ty, Type::Tuple(items) if items.is_empty())
}

pub fn format_type_plain(ty: &Type) -> String {
    match ty {
        Type::Named { path, args, .. } => {
            let mut out = path.join(".");
            if !args.is_empty() {
                out.push('<');
                for (i, arg) in args.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    out.push_str(&format_type_plain(arg));
                }
                out.push('>');
            }
            out
        }
        Type::Array(elem) => format!("[{}]", format_type_plain(elem)),
        Type::FixedArray(elem, len) => format!("[{}; {}]", format_type_plain(elem), format_expr(len)),
        Type::Tuple(items) => {
            let inner: Vec<_> = items.iter().map(format_type_plain).collect();
            format!("({})", inner.join(", "))
        }
        Type::Optional(inner) => format!("{}?", format_type_plain(inner)),
        // 只由登记展开生成，源码里不会出现。
        Type::EntryOf { registry, .. } => registry.join("."),
        Type::Function {
            params,
            result,
            sim,
            escaping,
        } => {
            let mut out = String::new();
            if *escaping {
                out.push_str("escaping ");
            }
            if *sim {
                out.push_str("sim ");
            }
            out.push_str("fn(");
            for (i, (mode, pty)) in params.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                let m = format_mode(*mode);
                if !m.is_empty() {
                    out.push_str(m);
                    out.push(' ');
                }
                out.push_str(&format_type_plain(pty));
            }
            out.push(')');
            if !is_unit(result) {
                out.push_str(" -> ");
                out.push_str(&format_type_plain(result));
            }
            out
        }
    }
}

pub fn format_expr(expr: &Expr) -> String {
    match &expr.kind {
        ExprKind::Int(raw) | ExprKind::Decimal(raw) => raw.clone(),
        ExprKind::Str(s) => format!("{s:?}"),
        ExprKind::Bool(b) => if *b { "true" } else { "false" }.into(),
        ExprKind::None => "none".into(),
        ExprKind::Name(n) => n.clone(),
        ExprKind::Tuple(items) => {
            let parts: Vec<_> = items.iter().map(format_expr).collect();
            format!("({})", parts.join(", "))
        }
        ExprKind::Array(items) => {
            let parts: Vec<_> = items.iter().map(format_expr).collect();
            format!("[{}]", parts.join(", "))
        }
        ExprKind::Record { ty, fields } => {
            let parts: Vec<_> = fields
                .iter()
                .map(|(k, v)| format!("{k}: {}", format_expr(v)))
                .collect();
            format!("{} {{ {} }}", ty.join("."), parts.join(", "))
        }
        ExprKind::Update { base, fields } => {
            let parts: Vec<_> = fields
                .iter()
                .map(|(k, v)| format!("{k}: {}", format_expr(v)))
                .collect();
            format!("{} with {{ {} }}", format_expr(base), parts.join(", "))
        }
        ExprKind::Field { base, name } => format!("{}.{name}", format_expr(base)),
        ExprKind::Index { base, index } => format!("{}[{}]", format_expr(base), format_expr(index)),
        ExprKind::Call {
            callee,
            const_args,
            args,
        } => {
            let mut out = format_expr(callee);
            if let Some(cargs) = const_args {
                let cp: Vec<_> = cargs.iter().map(|a| format_expr(&a.value)).collect();
                out.push_str(&format!("::<{}>", cp.join(", ")));
            }
            let ap: Vec<_> = args
                .iter()
                .map(|a| match &a.label {
                    Some(lbl) => format!("{lbl}: {}", format_expr(&a.value)),
                    None => format_expr(&a.value),
                })
                .collect();
            out.push_str(&format!("({})", ap.join(", ")));
            out
        }
        ExprKind::Unary { op, operand } => {
            let prefix = match op {
                UnOp::Neg => "-",
                UnOp::Not => "not ",
                UnOp::Place => "&",
                UnOp::Move => "move ",
            };
            format!("{prefix}{}", format_expr(operand))
        }
        ExprKind::Binary { op, left, right } => {
            let sym = match op {
                BinOp::Or => "or",
                BinOp::And => "and",
                BinOp::Eq => "==",
                BinOp::Ne => "!=",
                BinOp::Lt => "<",
                BinOp::Le => "<=",
                BinOp::Gt => ">",
                BinOp::Ge => ">=",
                BinOp::Else => "??",
                BinOp::Range => "..",
                BinOp::Add => "+",
                BinOp::Sub => "-",
                BinOp::Mul => "*",
                BinOp::Div => "/",
                BinOp::Rem => "%",
                BinOp::Shl => "<<",
                BinOp::Shr => ">>",
            };
            if matches!(op, BinOp::Range) {
                format!("{}..{}", format_expr(left), format_expr(right))
            } else {
                format!("{} {sym} {}", format_expr(left), format_expr(right))
            }
        }
        ExprKind::Try(inner) => format!("{}?", format_expr(inner)),
        ExprKind::Force(inner) => format!("{}!", format_expr(inner)),
        ExprKind::Labeled { label, inner } => format!("#{label} {}", format_expr(inner)),
        ExprKind::If { .. } => "if ...".into(),
        ExprKind::Match { .. } => "match ...".into(),
        ExprKind::Block(_) => "{ ... }".into(),
        ExprKind::Lambda { .. } => "fn(...) { ... }".into(),
        ExprKind::Define(def) => format!("define {} = {}", format_expr(&def.target), format_expr(&def.value)),
    }
}

pub fn format_pattern(pat: &Pattern) -> String {
    match pat {
        Pattern::Wildcard => "_".into(),
        Pattern::Bind(binder) => binder.name.clone(),
        Pattern::Literal(expr) => format_expr(expr),
        Pattern::Tuple(items) => {
            let parts: Vec<_> = items.iter().map(format_pattern).collect();
            format!("({})", parts.join(", "))
        }
        Pattern::Variant { name, args, .. } => {
            let base = name.join(".");
            if args.is_empty() {
                base
            } else {
                let parts: Vec<_> = args.iter().map(format_pattern).collect();
                format!("{base}({})", parts.join(", "))
            }
        }
    }
}

/// 从 `define` 目标表达式提取最左侧路径（如 `Nutrients.glowweed` -> `["Nutrients"]`，`Stock["seed"]` -> `["Stock"]`）。
pub fn extract_define_registry_path(expr: &Expr) -> Option<Vec<String>> {
    match &expr.kind {
        ExprKind::Field { base, .. } => as_path(base),
        ExprKind::Index { base, .. } => as_path(base),
        _ => None,
    }
}

/// 只由名字和点组成的表达式。
pub fn as_path(expr: &Expr) -> Option<Vec<String>> {
    match &expr.kind {
        ExprKind::Name(n) => Some(vec![n.clone()]),
        ExprKind::Field { base, name } => {
            let mut p = as_path(base)?;
            p.push(name.clone());
            Some(p)
        }
        _ => None,
    }
}
