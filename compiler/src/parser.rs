//! 语法分析：记号序列到语法树。
//!
//! 语句以换行结束。一行以二元运算符或逗号结尾，或者下一行以 `else`、`.`、
//! 二元运算符开头时，语句延续。圆括号和方括号内部的换行在词法阶段已经去掉。

use crate::ast::*;
use crate::lexer::{Pos, Tok, Token};
use crate::SourceRanges;
use std::ops::Range;

#[derive(Debug)]
pub struct Error {
    pub pos: Pos,
    pub message: String,
}

type Parse<T> = Result<T, Error>;

pub fn parse(tokens: Vec<Token>) -> Parse<File> {
    Parser::new(tokens).file()
}

pub(crate) fn parse_with_ranges(tokens: Vec<Token>, spans: Vec<Range<usize>>) -> Parse<(File, SourceRanges)> {
    let mut parser = Parser::new(tokens);
    parser.tracking = Some(Box::new(Tracking { spans, ranges: SourceRanges::default() }));
    let file = parser.file()?;
    Ok((file, parser.tracking.unwrap().ranges))
}

pub(crate) fn imports(tokens: Vec<Token>) -> Parse<(Path, Vec<Use>)> {
    let (module, _, uses) = Parser::new(tokens).header()?;
    Ok((module, uses))
}

/// 在原文件剩余的节点号空间中解析一个新块。调用者负责插回原声明并复查整个程序。
pub fn parse_body(tokens: Vec<Token>, file: &mut File) -> Parse<Block> {
    let mut parser = Parser { nodes: file.nodes, ..Parser::new(tokens) };
    parser.skip_newlines();
    let body = parser.block()?;
    parser.skip_newlines();
    if *parser.tok() != Tok::Eof { return parser.fail("块后面还有输入"); }
    if parser.nodes == u32::MAX { return parser.fail("节点号耗尽"); }
    file.nodes = parser.nodes;
    file.state_args.extend(parser.state_args);
    Ok(body)
}

struct Tracking {
    spans: Vec<Range<usize>>,
    ranges: SourceRanges,
}

struct Parser {
    tokens: Vec<Token>,
    at: usize,
    /// 当前记号是已读掉第一个尖括号的 `>>`。试读类型后可以原样回退。
    pending_angle: bool,
    tracking: Option<Box<Tracking>>,
    nodes: u32,
    state_args: std::collections::HashMap<NodeId, Type>,
    /// 名字后面跟 `{` 是否读作结构字面量。在 `if x {` 这类位置上不是。
    record_ok: bool,
}

/// 二元运算符，按优先级从低到高分层。
const LEVELS: &[&[(&str, BinOp)]] = &[
    &[("or", BinOp::Or)],
    &[("and", BinOp::And)],
    &[("==", BinOp::Eq), ("!=", BinOp::Ne), ("<=", BinOp::Le), (">=", BinOp::Ge), ("<", BinOp::Lt), (">", BinOp::Gt)],
    &[("??", BinOp::Else)],
    &[("..", BinOp::Range)],
    &[("+", BinOp::Add), ("-", BinOp::Sub)],
    &[("*", BinOp::Mul), ("/", BinOp::Div), ("%", BinOp::Rem)],
    &[("<<", BinOp::Shl), (">>", BinOp::Shr)],
];

/// 不能当名字用的词。其余的词（`on`、`at`、`after`、`around` 等）只在各自的位置上有特殊含义。
const RESERVED: &[&str] = &[
    "let", "var", "if", "else", "guard", "match", "for", "in", "while", "loop", "break", "continue", "return",
    "defer", "start", "yield", "with", "and", "or", "not", "move", "fn", "define", "alias",
];

const ASSIGN: &[(&str, Option<BinOp>)] = &[
    ("=", None),
    ("+=", Some(BinOp::Add)),
    ("-=", Some(BinOp::Sub)),
    ("*=", Some(BinOp::Mul)),
    ("/=", Some(BinOp::Div)),
    ("%=", Some(BinOp::Rem)),
];

impl Parser {
    // ---- 记号 ----

    fn new(tokens: Vec<Token>) -> Self {
        Self { tokens, at: 0, pending_angle: false, tracking: None, nodes: 0, record_ok: true, state_args: Default::default() }
    }

    /// 止于刚刚读完的记号。省略的语法项在该处留下空区间。
    fn mark(&mut self, start: usize, record: impl FnOnce(&mut SourceRanges, Range<usize>)) {
        if let Some(tracking) = &mut self.tracking {
            let end = if self.pending_angle { tracking.spans[self.at].start + 1 } else { tracking.spans[self.at - 1].end };
            let begin = if start == self.at { end } else { tracking.spans[start].start };
            record(&mut tracking.ranges, begin..end);
        }
    }

    fn marked_id(&mut self, start: usize) -> NodeId {
        let id = self.id();
        self.mark(start, |r, span| { r.nodes.insert(id, span); });
        id
    }

    fn mark_member(&mut self, start: usize) {
        self.mark(start, |r, span| r.members.entry(r.decls.len()).or_default().push(span));
    }

    fn tok(&self) -> &Tok {
        if self.pending_angle { &Tok::Sym(">") } else { &self.tokens[self.at].tok }
    }

    fn pos(&self) -> Pos {
        self.tokens[self.at].pos
    }

    /// 当前记号之后的那个。到了文件结尾就一直是结尾。
    fn next_tok(&self) -> &Tok {
        &self.tokens[(self.at + 1).min(self.tokens.len() - 1)].tok
    }

    fn bump(&mut self) -> Tok {
        let tok = self.tok().clone();
        self.pending_angle = false;
        if self.at + 1 < self.tokens.len() {
            self.at += 1;
        }
        tok
    }

    fn fail<T>(&self, message: impl Into<String>) -> Parse<T> {
        Err(Error { pos: self.pos(), message: message.into() })
    }

    fn is(&self, text: &str) -> bool {
        match self.tok() {
            Tok::Sym(s) => *s == text,
            Tok::Ident(s) => s == text,
            _ => false,
        }
    }

    fn eat(&mut self, text: &str) -> bool {
        let hit = self.is(text);
        if hit {
            self.bump();
        }
        hit
    }

    fn expect(&mut self, text: &str) -> Parse<()> {
        if self.eat(text) { Ok(()) } else { self.fail(format!("这里应当是 `{text}`，实际是 {}", self.tok())) }
    }

    fn name(&mut self) -> Parse<Name> {
        match self.tok().clone() {
            Tok::Ident(name) => {
                self.bump();
                Ok(name)
            }
            other => self.fail(format!("这里应当是一个名字，实际是 {other}")),
        }
    }

    fn binder(&mut self) -> Parse<Binder> {
        let start = self.at;
        Ok(Binder { name: self.name()?, id: self.marked_id(start) })
    }

    fn skip_newlines(&mut self) {
        while *self.tok() == Tok::Newline {
            self.bump();
        }
    }

    /// 当前在行尾，且下一行以 `text` 开头。
    fn next_line_starts_with(&self, text: &str) -> bool {
        let mut i = self.at;
        while self.tokens[i].tok == Tok::Newline {
            i += 1;
        }
        i > self.at
            && match &self.tokens[i].tok {
                Tok::Sym(s) => *s == text,
                Tok::Ident(s) => s == text,
                _ => false,
            }
    }

    /// 下一个记号（可以隔着换行）是 `text` 时，越过换行停在它上面。
    fn continues_with(&mut self, text: &str) -> bool {
        let hit = self.is(text) || self.next_line_starts_with(text);
        if hit {
            self.skip_newlines();
        }
        hit
    }

    fn id(&mut self) -> NodeId {
        self.nodes = self.nodes.saturating_add(1);
        NodeId(self.nodes)
    }

    fn end_of_statement(&mut self) -> Parse<()> {
        if matches!(self.tok(), Tok::Newline | Tok::Eof) || self.is("}") || self.eat(";") {
            self.skip_newlines();
            Ok(())
        } else {
            self.fail(format!("语句在这里应当结束，实际是 {}", self.tok()))
        }
    }

    /// `open item, item, … close`。各项之间用逗号或换行隔开，末项之后可以多一个逗号。
    fn list<T>(&mut self, open: &str, close: &str, mut item: impl FnMut(&mut Self) -> Parse<T>) -> Parse<Vec<T>> {
        self.expect(open)?;
        self.skip_newlines();
        let mut items = vec![];
        while !self.eat(close) {
            items.push(item(self)?);
            let line_break = self.tokens[self.at - 1].pos.line < self.pos().line;
            let separated = self.eat(",") || *self.tok() == Tok::Newline || line_break;
            self.skip_newlines();
            if !separated && !self.is(close) {
                return self.fail(format!("这里应当是逗号或 `{close}`，实际是 {}", self.tok()));
            }
        }
        Ok(items)
    }

    fn with_records<T>(&mut self, allowed: bool, f: impl FnOnce(&mut Self) -> Parse<T>) -> Parse<T> {
        let saved = std::mem::replace(&mut self.record_ok, allowed);
        let result = f(self);
        self.record_ok = saved;
        result
    }

    fn path(&mut self) -> Parse<Path> {
        let mut path = vec![self.name()?];
        while self.is(".") && matches!(self.next_tok(), Tok::Ident(_)) {
            self.bump();
            path.push(self.name()?);
        }
        Ok(path)
    }

    // ---- 文件与声明 ----

    fn header(&mut self) -> Parse<(Path, Name, Vec<Use>)> {
        self.skip_newlines();
        self.expect("module")?;
        let module = self.path()?;
        self.expect(":")?;
        let domain = self.name()?;
        if !["sim", "view", "gpu", "any"].contains(&domain.as_str()) {
            return self.fail(format!("不认识的域 `{domain}`；可以写 sim、view、gpu 或 any"));
        }
        self.end_of_statement()?;

        let mut uses = vec![];
        while self.eat("use") {
            let start = self.at - 1;
            uses.push(self.use_()?);
            self.mark(start, |r, span| r.uses.push(span));
            self.end_of_statement()?;
        }
        Ok((module, domain, uses))
    }

    fn file(&mut self) -> Parse<File> {
        let (module, domain, uses) = self.header()?;
        let mut decls = vec![];
        let mut forms = vec![];
        let mut applications = vec![];
        while *self.tok() != Tok::Eof {
            let start = self.at;
            if self.is("form") {
                let pos = self.pos();
                self.bump();
                let name = self.name()?;
                self.expect("for")?;
                let registry = self.path()?;
                let fields = self.list("{", "}", |p| {
                    let clause = p.name()?;
                    p.expect(":")?;
                    Ok((clause, p.name()?))
                })?;
                forms.push(Form { pos, name, registry, fields });
                self.mark(start, |r, span| r.forms.push(span));
            } else if self.is("impl") {
                let index = decls.len();
                self.implementation(&mut decls)?;
                self.mark(start, |r, span| r.decls.insert(index, span));
            } else if matches!(self.tok(), Tok::Ident(w) if !matches!(w.as_str(),
                "private" | "was" | "extern" | "struct" | "unique" | "fn" | "enum" | "interface" | "registry" |
                "stage" | "define" | "generate" | "transient" | "var" | "const" | "task" | "action" | "extend" | "patch")) {
                applications.push((decls.len(), self.application()?));
                self.mark(start, |r, span| r.applications.push(span));
            } else {
                decls.push(self.decl()?);
                self.mark(start, |r, span| r.decls.push(span));
            }
            self.end_of_statement()?;
        }
        let state_args = std::mem::take(&mut self.state_args);
        Ok(File { implicit: false, module, domain, uses, decls, forms, applications, nodes: self.nodes, state_args })
    }

    fn application(&mut self) -> Parse<Application> {
        let pos = self.pos();
        let form = self.name()?;
        let name_pos = self.pos();
        let name = vec![self.name()?];
        let params = if self.is("(") { self.list("(", ")", Self::param)? } else { vec![] };
        let result = if self.eat("->") { Some(self.type_()?) } else { None };
        let mut clauses = vec![];
        while matches!(self.tok(), Tok::Ident(word) if !matches!(word.as_str(), "pure" | "nosuspend" | "touches")) {
            let keyword = self.name()?;
            let mut values = vec![];
            loop {
                let optional = self.eat("optional");
                values.push((optional, self.with_records(false, Self::expr)?));
                if !self.eat(",") { break; }
            }
            clauses.push((keyword, values));
        }
        let claims = self.claims()?;
        let body = if self.is("{") { Some(self.block()?) } else { None };
        let routine = Routine { implementation: None, name_pos, flavor: RoutineKind::Fn, name,
            generics: vec![], const_generics: vec![], bounds: vec![], params, result, phase: None, order: vec![], claims, body };
        Ok(Application { pos, form, routine, clauses })
    }

    fn use_(&mut self) -> Parse<Use> {
        let pos = self.pos();
        let path = self.path()?;
        let names = if !self.eat(".") {
            Imported::Itself
        } else if self.eat("*") {
            Imported::All
        } else {
            Imported::Some(self.list("{", "}", Self::name)?)
        };
        Ok(Use { pos, path, names })
    }

    fn implementation(&mut self, decls: &mut Vec<Decl>) -> Parse<()> {
        let pos = self.pos();
        self.expect("impl")?;
        let generics = self.generic_params()?;
        let iface = self.path()?;
        let index = if self.eat("<") {
            let arg = self.type_()?;
            self.close_angle()?;
            Some(arg)
        } else { None };
        self.expect("for")?;
        let owner = self.type_()?;
        // 用 (Self, T) 作为实现匹配键，沿用普通接口的约束与唯一性检查。
        let indexed = index.is_some();
        let for_type = if let Some(arg) = index { Type::Tuple(vec![owner, arg]) } else { owner };
        let mut store = None;
        let name = if self.eat("as") { self.name()? } else { format!("$impl.{}", decls.len()) };
        self.expect("{")?;
        self.skip_newlines();
        let mut assoc = vec![];
        let mut methods = vec![];
        let mut routines = vec![];
        while !self.eat("}") {
            if self.eat("type") {
                let item = self.name()?;
                self.expect("=")?;
                assoc.push((item, self.type_()?));
            } else if self.eat("alias") {
                if !indexed || store.is_some() { return self.fail("这里不能声明关联位置"); }
                self.expect("store")?;
                self.expect("=")?;
                let path = self.expr()?;
                if as_path(&path).is_none() { return self.fail("关联位置只能是状态根和静态字段投影"); }
                store = Some(path);
            } else {
                let start = self.at;
                self.expect("fn")?;
                let mut routine = self.routine(RoutineKind::Fn, true)?;
                self.mark(start, |r, span| r.decls.push(span));
                if routine.name.len() != 1 || !routine.generics.is_empty() || !routine.order.is_empty()
                    || routine.params.iter().any(|param| param.default.is_some())
                {
                    return Err(Error { pos: routine.name_pos, message: "实现方法不能声明自己的泛型、顺序或默认参数".into() });
                }
                let method = routine.name.pop().unwrap();
                routine.generics = generics.iter().map(|(name, _, _)| name.clone()).collect();
                routine.const_generics = generics.iter().filter_map(|(name, ty, _)| Some((name.clone(), ty.clone()?))).collect();
                routine.bounds = generics.iter().flat_map(|(name, _, bounds)| bounds.iter().map(move |bound| (name.clone(), bound.clone()))).collect();
                let symbol = format!("{name}.{method}");
                routine.name.push(symbol.clone());
                routine.implementation = Some(name.clone());
                methods.push((method, symbol));
                routines.push(Decl { pos: routine.name_pos, was: None, private: false, external: false, kind: DeclKind::Routine(routine) });
            }
            self.end_of_statement()?;
        }
        if indexed && store.is_none() { return self.fail("实现缺少关联位置 store"); }
        decls.push(Decl { pos, was: None, private: false, external: false, kind: DeclKind::Impl { name, generics, iface, for_type, assoc, store, methods } });
        decls.extend(routines);
        Ok(())
    }

    fn decl(&mut self) -> Parse<Decl> {
        let pos = self.pos();
        let private = self.eat("private");
        let was = if self.eat("was") { Some(self.path()?) } else { None };
        let transient = self.eat("transient");
        if transient && !self.is("var") { return self.fail("`transient` 只能修饰模块级 `var`"); }
        let external = self.eat("extern");
        let word = self.name()?;
        let kind = match word.as_str() {
            "struct" if external => DeclKind::Record { flavor: Record::Struct, name: self.name()?, fields: vec![] },
            "unique" if external => {
                self.expect("struct")?;
                DeclKind::Record { flavor: Record::Unique, name: self.name()?, fields: vec![] }
            }
            "fn" if external => DeclKind::Routine(self.routine(RoutineKind::Fn, false)?),
            _ if external => return Err(Error { pos, message: "`extern` 后面应当是 `fn`、`struct` 或 `unique struct`".into() }),
            "struct" => self.record(Record::Struct)?,
            "unique" => {
                self.expect("struct")?;
                self.record(Record::Unique)?
            }
            "enum" => DeclKind::Enum { name: self.name()?, variants: self.list("{", "}", Self::variant)? },
            "interface" => {
                let name = self.name()?;
                let indexed = self.eat("<");
                if indexed {
                    self.name()?;
                    self.close_angle()?;
                }
                let mut alias = false;
                let mut assoc = vec![];
                let mut methods = vec![];
                self.expect("{")?;
                self.skip_newlines();
                while !self.eat("}") {
                    if self.eat("type") {
                        assoc.push(self.name()?);
                        if indexed {
                            self.expect(":")?;
                            self.expect("Index")?;
                            self.expect("<")?;
                            self.expect("Self")?;
                            self.close_angle()?;
                        }
                    } else if indexed && self.eat("alias") {
                        if alias { return self.fail("关联位置重复"); }
                        self.expect("store")?;
                        self.expect(":")?;
                        self.expect("Store")?;
                        alias = true;
                    } else {
                        let start = self.at;
                        self.expect("fn")?;
                        let method = self.routine(RoutineKind::Fn, false)?;
                        self.mark_member(start);
                        if method.name.len() != 1 || !method.generics.is_empty() || !method.claims.is_empty()
                            || !method.order.is_empty() || method.params.iter().any(|param| param.default.is_some())
                        {
                            return Err(Error { pos: method.name_pos, message: "接口方法只声明名字和签名".into() });
                        }
                        methods.push(method);
                    }
                    self.end_of_statement()?;
                }
                if indexed && (!alias || assoc != ["Store"] || name != "TypeIndex") {
                    return self.fail("类型下标接口需要 Store 和关联位置 store");
                }
                DeclKind::Interface { name, assoc, methods }
            }
            "registry" => {
                let name = self.name()?;
                self.expect(":")?;
                DeclKind::Registry { name, entry: self.type_()? }
            }
            "stage" => DeclKind::Stage { name: self.name()?, order: self.orders()? },
            "define" => DeclKind::Define(self.define()?),
            "generate" => {
                let name = self.name()?;
                self.expect("in")?;
                DeclKind::Generate { name, stage: self.path()?, order: self.orders()?, body: self.block()? }
            }
            "var" => {
                let name = self.name()?;
                let mut params = self.generic_params()?;
                let param = match params.pop() {
                    Some((n, None, bounds)) if params.is_empty() => Some((n, bounds)),
                    Some(_) => return self.fail("泛型状态根接受一个类型参数"),
                    None => None,
                };
                self.expect(":")?;
                let ty = self.type_()?;
                self.expect("=")?;
                let start = self.at;
                let value = if self.eat("default") { None } else { Some(self.expr()?) };
                self.mark(start, |r, span| { r.initializers.insert(r.decls.len(), span); });
                DeclKind::State { name, transient, param, ty, value }
            }
            "const" => {
                let name = self.name()?;
                self.expect(":")?;
                let ty = self.type_()?;
                self.expect("=")?;
                let start = self.at;
                let value = self.expr()?;
                self.mark(start, |r, span| { r.initializers.insert(r.decls.len(), span); });
                DeclKind::Const { name, ty, value }
            }
            "fn" => DeclKind::Routine(self.routine(RoutineKind::Fn, true)?),
            "task" => DeclKind::Routine(self.routine(RoutineKind::Task, true)?),
            "action" => DeclKind::Routine(self.routine(RoutineKind::Action, true)?),
            "extend" => self.extend()?,
            "patch" => DeclKind::Patch(self.patch()?),
            other => return Err(Error { pos, message: format!("不认识的声明 `{other}`") }),
        };
        if was.is_some() && matches!(kind, DeclKind::Define(_) | DeclKind::Extend { .. } | DeclKind::Patch(_)) {
            return Err(Error { pos, message: "这一项没有可迁移的声明身份".into() });
        }
        Ok(Decl { pos, was, private, external, kind })
    }

    fn record(&mut self, flavor: Record) -> Parse<DeclKind> {
        Ok(DeclKind::Record { flavor, name: self.name()?, fields: self.list("{", "}", Self::field)? })
    }

    fn field(&mut self) -> Parse<Field> {
        let start = self.at;
        let name = self.name()?;
        let was = if self.eat("was") { Some(self.path()?) } else { None };
        self.expect(":")?;
        let ty = self.type_()?;
        let default = if self.eat("=") { Some(self.expr()?) } else { None };
        self.mark_member(start);
        Ok(Field { name, was, ty, default })
    }

    fn variant(&mut self) -> Parse<Variant> {
        let start = self.at;
        let name = self.name()?;
        let payload = if self.is("(") {
            self.list("(", ")", |p| {
                let named = matches!(p.tok(), Tok::Ident(_)) && matches!(p.next_tok(), Tok::Sym(":"));
                let name = if named {
                    let name = p.binder()?;
                    p.bump();
                    Some(name)
                } else {
                    None
                };
                Ok((name, p.type_()?))
            })?
        } else {
            vec![]
        };
        let fallback = if self.continues_with("else") {
            self.bump();
            Some(self.expr()?)
        } else {
            None
        };
        self.mark_member(start);
        Ok(Variant { name, payload, fallback })
    }

    fn orders(&mut self) -> Parse<Vec<Order>> {
        let mut orders = vec![];
        while self.is("before") || self.is("after") {
            let start = self.at;
            let after = self.bump() == Tok::Ident("after".into());
            let optional = self.eat("optional");
            orders.push(Order { after, optional, target: self.path()? });
            self.mark(start, |r, span| r.orders.entry(r.decls.len()).or_default().push(span));
        }
        Ok(orders)
    }

    fn define(&mut self) -> Parse<Define> {
        let target = self.with_records(false, Self::postfix)?;
        self.expect("=")?;
        Ok(Define { target, value: self.expr()? })
    }

    fn generic_params(&mut self) -> Parse<GenericParams> {
        if self.is("<") {
            self.list("<", ">", |parser| {
                let constant = parser.eat("const");
                let name = parser.name()?;
                let ty = if constant { parser.expect(":")?; Some(std::sync::Arc::new(parser.type_()?)) } else { None };
                let mut bounds = vec![];
                if !constant && parser.eat(":") {
                    bounds.push(parser.path()?);
                    while parser.eat("+") { bounds.push(parser.path()?); }
                }
                Ok((name, ty, bounds))
            })
        } else { Ok(vec![]) }
    }

    fn routine(&mut self, flavor: RoutineKind, has_body: bool) -> Parse<Routine> {
        let name_pos = self.pos();
        let name = self.path()?;
        let params = self.generic_params()?;
        let generics = params.iter().map(|(name, _, _)| name.clone()).collect();
        let bounds = params.iter().flat_map(|(name, _, bounds)| bounds.iter().map(move |bound| (name.clone(), bound.clone()))).collect();
        let const_generics = params.into_iter().filter_map(|(name, ty, _)| ty.map(|ty| (name, ty))).collect();
        let params = self.list("(", ")", Self::param)?;
        let result = if self.eat("->") { Some(self.type_()?) } else { None };
        let phase = None;
        let order = self.orders()?;
        let claims = self.claims()?;
        let body = if has_body { Some(self.block()?) } else { None };
        Ok(Routine { implementation: None, flavor, name, name_pos, generics, const_generics, bounds, params, result, phase, order, claims, body })
    }

    fn param(&mut self) -> Parse<Param> {
        let start = self.at;
        let binder = self.binder()?;
        if binder.name == "self" && !self.is(":") {
            let ty = Type::Named { id: self.marked_id(self.at), pos: self.pos(), path: vec!["Self".into()], args: vec![] };
            self.mark(start, |r, span| { r.params.insert(binder.id, span); });
            return Ok(Param { binder, mode: Mode::Value, ty, default: None });
        }
        self.expect(":")?;
        let mode = self.parameter_mode();
        let ty = self.type_()?;
        let default = if self.eat("=") { Some(self.expr()?) } else { None };
        self.mark(start, |r, span| { r.params.insert(binder.id, span); });
        Ok(Param { binder, mode, ty, default })
    }

    fn parameter_mode(&mut self) -> Mode {
        if self.eat("inout") {
            Mode::Inout
        } else if self.eat("ref") {
            Mode::Ref
        } else if self.eat("own") {
            Mode::Own
        } else {
            Mode::Value
        }
    }

    fn claims(&mut self) -> Parse<Vec<Claim>> {
        let mut claims = vec![];
        loop {
            if self.eat("pure") {
                claims.push(Claim::Pure);
            } else if self.eat("nosuspend") {
                claims.push(Claim::NoSuspend);
            } else if self.eat("touches") {
                let mut paths = vec![self.path()?];
                while self.eat(",") {
                    paths.push(self.path()?);
                }
                claims.push(Claim::Touches(paths));
            } else {
                return Ok(claims);
            }
        }
    }

    /// 结构加字段或枚举加变体。两者的区别在于项里有没有冒号。
    fn extend(&mut self) -> Parse<DeclKind> {
        let target = self.path()?;
        let (mut fields, mut variants) = (vec![], vec![]);
        self.list("{", "}", |p| {
            if matches!(p.next_tok(), Tok::Sym(":")) {
                fields.push(p.field()?);
            } else {
                variants.push(p.variant()?);
            }
            Ok(())
        })?;
        Ok(DeclKind::Extend { target, fields, variants })
    }

    fn patch(&mut self) -> Parse<Patch> {
        let name = self.name()?;
        let start = self.at;
        let when = if self.eat("when") { Some(self.with_records(false, Self::expr)?) } else { None };
        self.mark(start, |r, span| { r.patch_conditions.insert(r.decls.len(), span); });
        self.expect("on")?;
        let start = self.at;
        let mut target = self.path()?;
        // 只有 on 接受显式的编辑地址。与结构化补丁共用同一条目标路径。
        if self.eat(".") {
            self.expect("#")?;
            if self.eat("member") {
                if target.len() < 2 {
                    return self.fail("字段或变体的地址需要包含模块和类型名");
                }
                self.expect(".")?;
                target.extend(["#member".into(), self.name()?]);
            } else if self.eat("method") {
                self.expect(".")?;
                let method = self.path()?;
                if method.len() < 2 {
                    return self.fail("方法地址需要包含类型和方法名");
                }
                target.extend(["#method".into(), method.join(".")]);
            } else if self.eat("generated") {
                self.expect(".")?;
                let Tok::Str(symbol) = self.bump() else { return self.fail("生成的符号名须写成字符串") };
                // 生成声明名中的点属于同一段。例如 "$Stock.item" 和 "$impl.0.apply"。
                if !symbol.strip_prefix('$').is_some_and(|name| name.contains('.')
                    && name.split('.').all(|part| !part.is_empty() && part.chars().all(|c| c == '_' || c.is_alphanumeric())))
                {
                    return self.fail("生成的符号名须以 `$` 开头并包含以点分隔的名字");
                }
                target.push(symbol);
            } else {
                return self.fail("补丁目标只支持 #member、#method 或 #generated");
            }
        }
        self.mark(start, |r, span| { r.patch_targets.insert(r.decls.len(), span); });
        let start = self.at;
        let site = if self.eat("at") { self.site()? } else { Site::Boundary };
        self.mark(start, |r, span| { r.patch_sites.insert(r.decls.len(), span); });

        let (mut order, mut advice) = (vec![], vec![]);
        self.list("{", "}", |p| {
            if p.eat("order") {
                order.extend(p.orders()?);
            } else {
                let start = p.at;
                advice.push(p.advice()?);
                p.mark(start, |r, span| r.advice.entry(r.decls.len()).or_default().push(span));
            }
            Ok(())
        })?;
        Ok(Patch { name, when, target, site, order, advice })
    }

    fn site(&mut self) -> Parse<Site> {
        let whole = self.eat("expr");
        if self.eat("#") {
            return Ok(Site::Anchor { name: self.name()?, whole });
        }
        if self.eat("node") {
            // 指向目标文件的节点。不能在补丁所在文件分配新号。
            return Ok(Site::Node { id: NodeId(self.selector_number()?), whole });
        }
        if whole {
            return self.fail("`at expr` 后面应当是 `#名` 或 `node 编号`");
        }
        if self.eat("clause") {
            return Ok(Site::Clause((self.selector_number()? - 1) as usize));
        }
        if self.eat("@") {
            let line = self.selector_number()?;
            self.expect(":")?;
            return Ok(Site::Position(Pos { line, col: self.selector_number()? }));
        }
        let first = self.selector_step()?;
        if let Some(callee) = first.name.strip_prefix("call ")
            && first.nth.is_none() && !self.is(">")
        {
            let nth = if self.eat("[") {
                let Tok::Int(n) = self.bump() else { return self.fail("这里应当是第几次调用") };
                self.expect("]")?;
                Some(n.parse().map_err(|_| Error { pos: self.pos(), message: "序号太大".into() })?)
            } else {
                None
            };
            return Ok(Site::Call { callee: callee.split('.').map(str::to_owned).collect(), nth });
        }
        if first.nth.is_none() && !self.is(">") {
            if let Some(name) = first.name.strip_prefix("match ") {
                return Ok(Site::Match { scrutinee: name.split('.').map(str::to_owned).collect() });
            }
            if let Some(local) = first.name.strip_prefix("init ") {
                return Ok(Site::Init { local: local.into() });
            }
        }
        let mut steps = vec![first];
        while self.eat(">") {
            steps.push(self.selector_step()?);
        }
        if steps.last().unwrap().name == ".." {
            return self.fail("选择器不能以 `..` 结尾");
        }
        Ok(Site::Structure(steps))
    }

    fn selector_number(&mut self) -> Parse<u32> {
        let Tok::Int(number) = self.bump() else { return self.fail("选择器这里应当是正整数") };
        match number.parse() {
            Ok(value) if value > 0 => Ok(value),
            _ => self.fail("选择器这里应当是正整数"),
        }
    }

    fn selector_step(&mut self) -> Parse<SelectorStep> {
        if self.eat("..") {
            return Ok(SelectorStep { name: "..".into(), nth: None });
        }
        let kind = self.name()?;
        let detail = match kind.as_str() {
            "call" | "match" => self.path()?.join("."),
            "let" | "field" | "init" | "name" => self.name()?,
            "arg" => self.selector_number()?.to_string(),
            "binary" => {
                let Some((text, _)) = LEVELS.iter().flat_map(|ops| ops.iter()).find(|(text, _)| self.is(text))
                else { return self.fail("这里应当是二元运算符") };
                self.bump();
                (*text).into()
            }
            "lit" => {
                let sign = if self.eat("-") { "-" } else { "" };
                match self.bump() {
                    Tok::Int(value) | Tok::Decimal(value) => format!("{sign}{value}"),
                    Tok::Str(value) if sign.is_empty() => format!("{value:?}"),
                    Tok::Ident(value) if sign.is_empty() && matches!(value.as_str(), "true" | "false" | "none") => value,
                    _ => return self.fail("这里应当是字面值"),
                }
            }
            "if" | "then" | "else" | "cond" | "loop" | "body" | "return" | "fn" | "block"
            | "array" | "tuple" | "record" | "update" | "index" | "unary" | "try" | "force"
            | "assign" | "alias" | "guard" | "with" | "break" | "continue" | "yield" | "defer"
            | "emit" | "start" | "define" | "default" | "when" => String::new(),
            _ => return self.fail(format!("不认识的选择器步骤 `{kind}`")),
        };
        let name = if detail.is_empty() { kind } else { format!("{kind} {detail}") };
        let nth = if self.eat("#") { Some(self.selector_number()?) } else { None };
        Ok(SelectorStep { name, nth })
    }

    fn advice(&mut self) -> Parse<Advice> {
        let pos = self.pos();
        let word = self.name()?;
        let names = |p: &mut Self| if p.is("(") { p.list("(", ")", Self::binder) } else { Ok(vec![]) };
        Ok(match word.as_str() {
            "around" | "linear" => {
                let linear = (word == "linear").then_some(pos);
                if linear.is_some() { self.expect("around")?; }
                let params = names(self)?;
                let result = if self.eat("->") { Some(self.type_()?) } else { None };
                Advice::Around { params, result, body: self.block()?, linear }
            }
            "before" => Advice::Before(self.block()?),
            "after" => {
                let result = if self.eat("(") {
                    let name = self.binder()?;
                    self.expect(")")?;
                    Some(name)
                } else {
                    None
                };
                Advice::After { result, body: self.block()? }
            }
            "map" => {
                self.expect("(")?;
                let result = self.binder()?;
                self.expect(")")?;
                Advice::Map { result, body: self.block()? }
            }
            "replace" => Advice::Replace { params: names(self)?, body: self.block()? },
            "case" => Advice::Case { pattern: self.pattern()?, body: self.block()? },
            "add" => Advice::Adjust { op: Adjust::Add, amount: self.expr()? },
            "scale" => Advice::Adjust { op: Adjust::Scale, amount: self.expr()? },
            "at_least" => Advice::Adjust { op: Adjust::AtLeast, amount: self.expr()? },
            "at_most" => Advice::Adjust { op: Adjust::AtMost, amount: self.expr()? },
            other => return Err(Error { pos, message: format!("不认识的补丁形式 `{other}`") }),
        })
    }

    // ---- 类型 ----

    fn type_(&mut self) -> Parse<Type> {
        let mut ty = if self.is("fn")
            || self.is("escaping") && matches!(self.next_tok(), Tok::Ident(word) if word == "fn" || word == "sim")
            || self.is("sim") && matches!(self.next_tok(), Tok::Ident(word) if word == "fn")
        {
            let escaping = self.eat("escaping");
            let sim = self.eat("sim");
            self.expect("fn")?;
            let params = self.list("(", ")", |parser| Ok((parser.parameter_mode(), parser.type_()?)))?;
            let result = Box::new(if self.eat("->") { self.type_()? } else { Type::Tuple(vec![]) });
            Type::Function { params, result, sim, escaping }
        } else if self.eat("[") {
            let element = Box::new(self.type_()?);
            let ty = if self.eat(";") { Type::FixedArray(element, Box::new(self.expr()?)) } else { Type::Array(element) };
            self.expect("]")?;
            ty
        } else if self.is("(") {
            Type::Tuple(self.list("(", ")", Self::type_)?)
        } else {
            let start = self.at;
            let pos = self.pos();
            let path = self.path()?;
            let mut args = vec![];
            if self.eat("<") {
                loop {
                    self.skip_newlines();
                    args.push(self.type_()?);
                    if !self.eat(",") {
                        break;
                    }
                }
                self.skip_newlines();
                self.close_angle()?;
            }
            Type::Named { id: self.marked_id(start), pos, path, args }
        };
        while self.eat("?") {
            ty = Type::Optional(Box::new(ty));
        }
        Ok(ty)
    }

    /// 类型实参的右尖括号。`Map<K, Id<V>>` 末尾的 `>>` 是两个。
    fn close_angle(&mut self) -> Parse<()> {
        if self.is(">>") {
            self.pending_angle = true;
            Ok(())
        } else {
            self.expect(">")
        }
    }

    // ---- 语句 ----

    fn block(&mut self) -> Parse<Block> {
        let start = self.at;
        let pos = self.pos();
        self.expect("{")?;
        self.with_records(true, |p| {
            let mut stmts = vec![];
            p.skip_newlines();
            while !p.eat("}") {
                stmts.push(p.stmt()?);
                p.end_of_statement()?;
            }
            Ok(Block { id: p.marked_id(start), pos, stmts })
        })
    }

    fn stmt(&mut self) -> Parse<Stmt> {
        let start = self.at;
        let pos = self.pos();
        let id = self.id();
        let label = if self.is("#") && matches!(self.next_tok(), Tok::Ident(_))
            && matches!(self.tokens.get(self.at + 2).map(|token| &token.tok), Some(Tok::Sym(":")))
        {
            self.bump();
            let label = self.name()?;
            self.bump();
            self.skip_newlines();
            Some(label)
        } else { None };
        let keyword = match self.tok() {
            Tok::Ident(s) => s.clone(),
            _ => String::new(),
        };
        let kind = match keyword.as_str() {
            "let" | "var" => {
                self.bump();
                let pattern = self.pattern()?;
                let ty = if self.eat(":") { Some(self.type_()?) } else { None };
                let value = if self.eat("=") { Some(self.expr()?) } else { None };
                StmtKind::Let { mutable: keyword == "var", pattern, ty, value }
            }
            "alias" => {
                self.bump();
                let binder = self.binder()?;
                self.expect("=")?;
                StmtKind::Alias { binder, place: self.expr()? }
            }
            "guard" => {
                self.bump();
                // guard 的条件以 `else` 结束，后面不紧跟块，所以这里可以写结构字面量。
                let conds = self.conds(true)?;
                if !self.continues_with("else") {
                    return self.fail("`guard` 的条件之后应当是 `else`");
                }
                self.bump();
                StmtKind::Guard { conds, otherwise: self.block()? }
            }
            "while" => {
                self.bump();
                StmtKind::While { conds: self.conds(false)?, body: self.block()? }
            }
            "loop" => {
                self.bump();
                StmtKind::Loop(self.block()?)
            }
            "for" => {
                self.bump();
                let pattern = self.pattern()?;
                self.expect("in")?;
                let iter = self.with_records(false, Self::expr)?;
                StmtKind::For { pattern, iter, body: self.block()? }
            }
            "with" => {
                self.bump();
                let binder = self.binder()?;
                self.expect("=")?;
                let source = self.with_records(false, Self::expr)?;
                StmtKind::With { binder, source, body: self.block()? }
            }
            "return" => {
                self.bump();
                let ends = matches!(self.tok(), Tok::Newline | Tok::Eof) || self.is("}") || self.is(";");
                StmtKind::Return(if ends { None } else { Some(self.expr()?) })
            }
            "break" => {
                self.bump();
                StmtKind::Break
            }
            "continue" => {
                self.bump();
                StmtKind::Continue
            }
            "defer" => {
                self.bump();
                StmtKind::Defer(self.block()?)
            }
            "start" => {
                self.bump();
                StmtKind::Start(self.expr()?)
            }
            "yield" => {
                self.bump();
                let label = if self.eat("#") { Some(self.name()?) } else { None };
                StmtKind::Yield { label }
            }
            _ => {
                let expr = self.expr()?;
                match ASSIGN.iter().find(|(sym, _)| self.is(sym)) {
                    Some(&(_, op)) => {
                        self.bump();
                        self.skip_newlines();
                        StmtKind::Assign { place: expr, op, value: self.expr()? }
                    }
                    None => StmtKind::Expr(expr),
                }
            }
        };
        if label.is_some() && !matches!(kind, StmtKind::Assign { .. } | StmtKind::Let { .. } | StmtKind::Expr(_)
            | StmtKind::For { .. } | StmtKind::While { .. } | StmtKind::Loop(_) | StmtKind::Return(_))
        {
            return Err(Error { pos, message: "这里不能标记整条语句".into() });
        }
        self.mark(start, |r, span| { r.nodes.insert(id, span); });
        Ok(Stmt { id, pos, label, kind })
    }

    /// 条件列表：逗号分隔，依次求值；`let 模式 = 值` 在值缺失或不匹配时为假。
    fn conds(&mut self, records: bool) -> Parse<Vec<Cond>> {
        self.with_records(records, |p| {
            let mut conds = vec![];
            loop {
                conds.push(if p.eat("let") {
                    let pattern = p.pattern()?;
                    p.expect("=")?;
                    Cond::Let { pattern, value: p.expr()? }
                } else if p.eat("alias") {
                    let binder = p.binder()?;
                    p.expect("=")?;
                    Cond::Alias { binder, place: p.expr()? }
                } else {
                    Cond::Test(p.expr()?)
                });
                if !p.eat(",") {
                    return Ok(conds);
                }
                p.skip_newlines();
            }
        })
    }

    fn pattern(&mut self) -> Parse<Pattern> {
        if self.eat("_") {
            return Ok(Pattern::Wildcard);
        }
        if self.is("(") {
            return Ok(Pattern::Tuple(self.list("(", ")", Self::pattern)?));
        }
        if !matches!(self.tok(), Tok::Ident(_)) || self.is("true") || self.is("false") || self.is("none") {
            return Ok(Pattern::Literal(self.unary()?));
        }
        if !matches!(self.next_tok(), Tok::Sym("." | "(")) {
            return Ok(Pattern::Bind(self.binder()?));
        }
        let start = self.at;
        let name = self.path()?;
        let args = if self.is("(") { self.list("(", ")", Self::pattern)? } else { vec![] };
        Ok(Pattern::Variant { id: self.marked_id(start), name, args })
    }

    // ---- 表达式 ----

    fn expr(&mut self) -> Parse<Expr> {
        self.binary(0)
    }

    fn node(&mut self, start: usize, pos: Pos, kind: ExprKind) -> Expr {
        Expr { id: self.marked_id(start), pos, kind }
    }

    fn binary(&mut self, level: usize) -> Parse<Expr> {
        let Some(ops) = LEVELS.get(level) else { return self.unary() };
        let start = self.at;
        let mut left = self.binary(level + 1)?;
        loop {
            // 下一行以这一层的运算符开头时延续。`-` 也可以是下一条语句的开头，不算。
            if ops.iter().any(|(text, _)| *text != "-" && self.next_line_starts_with(text)) {
                self.skip_newlines();
            }
            let Some(&(_, op)) = ops.iter().find(|(text, _)| self.is(text)) else { return Ok(left) };
            let pos = self.pos();
            self.bump();
            self.skip_newlines();
            let right = self.binary(level + 1)?;
            left = self.node(start, pos, ExprKind::Binary { op, left: Box::new(left), right: Box::new(right) });
            if level == 2 {
                // 比较不结合：`a < b < c` 不合法。
                return Ok(left);
            }
        }
    }

    fn unary(&mut self) -> Parse<Expr> {
        let start = self.at;
        let pos = self.pos();
        let op = if self.eat("-") {
            UnOp::Neg
        } else if self.eat("not") {
            UnOp::Not
        } else if self.eat("&") {
            UnOp::Place
        } else if self.eat("move") {
            UnOp::Move
        } else {
            return self.postfix();
        };
        let operand = Box::new(self.unary()?);
        Ok(self.node(start, pos, ExprKind::Unary { op, operand }))
    }

    fn postfix(&mut self) -> Parse<Expr> {
        let start = self.at;
        let mut expr = self.primary()?;
        loop {
            let pos = self.pos();
            if self.next_line_starts_with(".") {
                self.skip_newlines();
            }
            // 只有紧贴名字且有配对右尖括号的类型才是状态实参；其余交还比较表达式。
            if self.is("<") && let Tok::Ident(name) = &self.tokens[self.at-1].tok
                && self.tokens[self.at-1].pos.col + name.chars().count() as u32 == pos.col
                && !self.state_args.contains_key(&expr.id)
            {
                let saved = (self.at, self.nodes, self.state_args.len());
                self.bump();
                if let Ok(ty) = self.type_() && self.eat(">") {
                    self.state_args.insert(expr.id, ty);
                    self.mark(start, |r, span| { r.nodes.insert(expr.id, span); });
                    continue;
                }
                // 定长数组的长度表达式也可能引入状态实参和匿名函数参数。
                self.at = saved.0;
                self.pending_angle = false;
                if self.nodes != saved.1 {
                    self.nodes = saved.1;
                    if self.state_args.len() != saved.2 {
                        self.state_args.retain(|id, _| id.0 <= self.nodes);
                    }
                    if let Some(tracking) = &mut self.tracking {
                        let next = NodeId(self.nodes + 1);
                        tracking.ranges.nodes.split_off(&next);
                        tracking.ranges.params.split_off(&next);
                        tracking.ranges.argument_labels.split_off(&next);
                    }
                }
            }
            let kind = if self.eat(".") {
                ExprKind::Field { base: Box::new(expr), name: self.name()? }
            } else if self.is("(") || self.is("::") {
                let const_args = if self.eat("::") {
                    Some(self.list("<", ">", |p| Ok(Arg { label: None, value: p.unary()? }))?)
                } else { None };
                let args = self.with_records(true, |p| p.list("(", ")", Self::arg))?;
                ExprKind::Call { callee: Box::new(expr), const_args, args }
            } else if self.eat("[") {
                let index = self.with_records(true, Self::expr)?;
                self.expect("]")?;
                ExprKind::Index { base: Box::new(expr), index: Box::new(index) }
            } else if self.eat("?") {
                ExprKind::Try(Box::new(expr))
            } else if self.eat("!") {
                ExprKind::Force(Box::new(expr))
            } else if let Some(ty) = as_path(&expr).filter(|_| self.is("{") && self.record_ok) {
                ExprKind::Record { ty, fields: self.record_fields()? }
            } else if self.is("with") && matches!(self.next_tok(), Tok::Sym("{")) {
                self.bump();
                ExprKind::Update { base: Box::new(expr), fields: self.record_fields()? }
            } else {
                return Ok(expr);
            };
            expr = self.node(start, pos, kind);
        }
    }

    fn record_fields(&mut self) -> Parse<Vec<(Name, Expr)>> {
        self.with_records(true, |p| {
            p.list("{", "}", |p| {
                let name = p.name()?;
                p.expect(":")?;
                Ok((name, p.expr()?))
            })
        })
    }

    fn arg(&mut self) -> Parse<Arg> {
        let start = self.at;
        let labeled = matches!(self.tok(), Tok::Ident(_)) && matches!(self.next_tok(), Tok::Sym(":"));
        let label = if labeled {
            let name = self.name()?;
            self.bump();
            Some(name)
        } else {
            None
        };
        let value = self.expr()?;
        if labeled && let Some(tracking) = &mut self.tracking {
            tracking.ranges.argument_labels.insert(value.id, tracking.spans[start].clone());
        }
        Ok(Arg { label, value })
    }

    fn primary(&mut self) -> Parse<Expr> {
        let start = self.at;
        let pos = self.pos();
        let kind = match self.tok().clone() {
            Tok::Int(text) => {
                self.bump();
                ExprKind::Int(text)
            }
            Tok::Decimal(text) => {
                self.bump();
                ExprKind::Decimal(text)
            }
            Tok::Str(text) => {
                self.bump();
                ExprKind::Str(text)
            }
            Tok::Sym("(") => {
                let mut items = self.with_records(true, |p| p.list("(", ")", Self::expr))?;
                if items.len() == 1 {
                    return Ok(items.pop().unwrap());
                }
                ExprKind::Tuple(items)
            }
            Tok::Sym("[") => ExprKind::Array(self.with_records(true, |p| p.list("[", "]", Self::expr))?),
            Tok::Sym("{") => ExprKind::Block(self.block()?),
            Tok::Sym("#") => {
                self.bump();
                let label = self.name()?;
                ExprKind::Labeled { label, inner: Box::new(self.unary()?) }
            }
            Tok::Ident(word) => match word.as_str() {
                "true" | "false" => {
                    self.bump();
                    ExprKind::Bool(word == "true")
                }
                "none" => {
                    self.bump();
                    ExprKind::None
                }
                "if" => return self.if_(),
                "match" => {
                    self.bump();
                    let scrutinee = Box::new(self.with_records(false, Self::expr)?);
                    let arms = self.with_records(true, |p| p.list("{", "}", Self::arm))?;
                    ExprKind::Match { scrutinee, arms }
                }
                "fn" => {
                    self.bump();
                    let params = self.list("(", ")", |parser| {
                        let start = parser.at;
                        let binder = parser.binder()?;
                        parser.expect(":")?;
                        let mode = parser.parameter_mode();
                        let ty = parser.type_()?;
                        parser.mark(start, |r, span| { r.params.insert(binder.id, span); });
                        Ok(Param { binder, mode, ty, default: None })
                    })?;
                    let result = if self.eat("->") { Some(self.type_()?) } else { None };
                    ExprKind::Lambda { params, result, body: self.block()? }
                }
                "define" => {
                    self.bump();
                    ExprKind::Define(Box::new(self.define()?))
                }
                "trust_me" => return self.fail("不信。这门语言没有绕过检查的后门"),
                _ if RESERVED.contains(&word.as_str()) => {
                    return self.fail(format!("这里应当是一个表达式，实际是关键字 `{word}`"));
                }
                _ => {
                    self.bump();
                    ExprKind::Name(word)
                }
            },
            other => return self.fail(format!("这里应当是一个表达式，实际是 {other}")),
        };
        Ok(self.node(start, pos, kind))
    }

    fn if_(&mut self) -> Parse<Expr> {
        let start = self.at;
        let pos = self.pos();
        self.expect("if")?;
        let conds = self.conds(false)?;
        let then = self.block()?;
        let otherwise = if self.continues_with("else") {
            self.bump();
            Some(Box::new(if self.is("if") {
                self.if_()?
            } else {
                let start = self.at;
                let pos = self.pos();
                let block = self.block()?;
                self.node(start, pos, ExprKind::Block(block))
            }))
        } else {
            None
        };
        Ok(self.node(start, pos, ExprKind::If { conds, then, otherwise }))
    }

    fn arm(&mut self) -> Parse<Arm> {
        let pattern = self.pattern()?;
        self.expect("=>")?;
        Ok(Arm { pattern, body: self.expr()? })
    }
}

/// `a.b.c` 这样只由名字组成的表达式。
fn as_path(expr: &Expr) -> Option<Path> {
    match &expr.kind {
        ExprKind::Name(name) => Some(vec![name.clone()]),
        ExprKind::Field { base, name } => {
            let mut path = as_path(base)?;
            path.push(name.clone());
            Some(path)
        }
        _ => None,
    }
}
