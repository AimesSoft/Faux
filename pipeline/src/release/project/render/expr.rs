//! 只重建本次编辑涉及的语法。调用方负责拼回原文和复查绑定。
use faux::ast::*;

type Text = Result<String, String>;

pub(super) fn indent(text: &str) -> String {
    format!("    {}", text.replace('\n', "\n    "))
}

fn join<T>(items: &[T], separator: &str, render: impl Fn(&T) -> Text) -> Text {
    Ok(items
        .iter()
        .map(render)
        .collect::<Result<Vec<_>, _>>()?
        .join(separator))
}

fn mode(mode: Mode) -> &'static str {
    match mode {
        Mode::Value => "",
        Mode::Ref => "ref ",
        Mode::Inout => "inout ",
        Mode::Own => "own ",
    }
}

pub(in super::super) fn param(file: &File, param: &Param) -> Text {
    let mut arg = format!(
        "{}: {}{}",
        param.binder.name,
        mode(param.mode),
        ty(file, &param.ty)?
    );
    if let Some(value) = &param.default {
        arg.push_str(&format!(" = {}", expr(file, value)?));
    }
    Ok(arg)
}

pub(super) fn params(file: &File, items: &[Param]) -> Text {
    let args = join(items, ", ", |p| param(file, p))?;
    Ok(format!("({args})"))
}

// 问号连写会被词法分析识别为缺省运算符或占位符。
fn optional(mut value: String) -> String {
    if value.ends_with('?') {
        value.push(' ');
    }
    value.push('?');
    value
}

fn unit(t: &Type) -> bool {
    matches!(t, Type::Tuple(items) if items.is_empty())
}

pub(super) fn ty(file: &File, t: &Type) -> Text {
    Ok(match t {
        Type::Named { path, args, .. } => {
            let name = path.join(".");
            if args.is_empty() {
                name
            } else {
                format!("{name}<{}>", join(args, ", ", |arg| ty(file, arg))?)
            }
        }
        Type::Array(element) => format!("[{}]", ty(file, element)?),
        Type::FixedArray(element, count) => {
            format!("[{}; {}]", ty(file, element)?, expr(file, count)?)
        }
        Type::Tuple(items) => format!("({})", join(items, ", ", |item| ty(file, item))?),
        Type::Optional(inner) => {
            // fn() -> T? 的问号属于 T，而 (fn() -> T)? 是可选的单元素元组。
            if let Type::Function { result, .. } = &**inner
                && !unit(result)
            {
                return Err("返回类型不是空元组的可选函数没有对应的源码写法".into());
            }
            optional(ty(file, inner)?)
        }
        Type::Function {
            params,
            result,
            sim,
            escaping,
        } => {
            let args = join(params, ", ", |(m, t)| {
                Ok(format!("{}{}", mode(*m), ty(file, t)?))
            })?;
            let escaping = if *escaping { "escaping " } else { "" };
            let sim = if *sim { "sim " } else { "" };
            let mut text = format!("{escaping}{sim}fn({args})");
            if !unit(result) {
                text.push_str(&format!(" -> {}", ty(file, result)?));
            }
            text
        }
        Type::EntryOf { registry, .. } => {
            return Err(format!(
                "注册表 {} 的条目类型只能由登记展开生成",
                registry.join(".")
            ));
        }
    })
}

pub(super) fn pattern(file: &File, p: &Pattern) -> Text {
    Ok(match p {
        Pattern::Wildcard => "_".into(),
        Pattern::Bind(binder) => binder.name.clone(),
        Pattern::Literal(value) => subexpr(file, value, UNARY)?,
        Pattern::Tuple(items) => format!("({})", join(items, ", ", |p| pattern(file, p))?),
        Pattern::Variant { name, args, .. } => {
            // 不带限定名的零参数变体也得写括号，否则会解析成绑定。
            format!(
                "{}({})",
                name.join("."),
                join(args, ", ", |p| pattern(file, p))?
            )
        }
    })
}

fn conditions(file: &File, conds: &[Cond], guard: bool) -> Text {
    let value = |e: &Expr| -> Text {
        let text = expr(file, e)?;
        // 末尾可能是没有 else 的 if。避免它接走 guard 的 else。
        Ok(if guard && text.ends_with('}') {
            format!("({text})")
        } else {
            text
        })
    };
    join(conds, ", ", |cond| match cond {
        Cond::Test(e) => value(e),
        Cond::Let {
            pattern: p,
            value: e,
        } => Ok(format!("let {} = {}", pattern(file, p)?, value(e)?)),
        Cond::Alias { binder, place } => Ok(format!("alias {} = {}", binder.name, value(place)?)),
    })
}

pub(in super::super) fn block(file: &File, b: &Block) -> Text {
    let body = join(&b.stmts, "\n", |s| stmt(file, s))?;
    Ok(if body.is_empty() {
        "{}".into()
    } else if body.contains('\n') {
        format!("{{\n{}\n}}", indent(&body))
    } else {
        format!("{{ {body} }}")
    })
}

pub(in super::super) fn stmt(file: &File, s: &Stmt) -> Text {
    let text = match &s.kind {
        StmtKind::Let {
            mutable,
            pattern: p,
            ty: t,
            value,
        } => {
            let keyword = if *mutable { "var" } else { "let" };
            let mut text = format!("{keyword} {}", pattern(file, p)?);
            if let Some(t) = t {
                text.push_str(&format!(": {}", ty(file, t)?));
            }
            if let Some(value) = value {
                text.push_str(&format!(" = {}", expr(file, value)?));
            }
            text
        }
        StmtKind::Alias { binder, place } => {
            format!("alias {} = {}", binder.name, expr(file, place)?)
        }
        StmtKind::Assign { place, op, value } => {
            let op = match op {
                None => "",
                Some(op @ (BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Rem)) => {
                    binary(*op).0
                }
                Some(op) => {
                    return Err(format!(
                        "{}:{}: 不支持赋值运算 {}=",
                        s.pos.line,
                        s.pos.col,
                        binary(*op).0
                    ));
                }
            };
            format!("{} {op}= {}", expr(file, place)?, expr(file, value)?)
        }
        StmtKind::Guard { conds, otherwise } => format!(
            "guard {} else {}",
            conditions(file, conds, true)?,
            block(file, otherwise)?
        ),
        StmtKind::While { conds, body } => {
            format!(
                "while {} {}",
                conditions(file, conds, false)?,
                block(file, body)?
            )
        }
        StmtKind::Loop(body) => format!("loop {}", block(file, body)?),
        StmtKind::For {
            pattern: p,
            iter,
            body,
        } => format!(
            "for {} in {} {}",
            pattern(file, p)?,
            expr(file, iter)?,
            block(file, body)?
        ),
        StmtKind::With {
            binder,
            source,
            body,
        } => format!(
            "with {} = {} {}",
            binder.name,
            expr(file, source)?,
            block(file, body)?
        ),
        StmtKind::Return(Some(e)) => format!("return {}", expr(file, e)?),
        StmtKind::Return(None) => "return".into(),
        StmtKind::Break => "break".into(),
        StmtKind::Continue => "continue".into(),
        StmtKind::Defer(body) => format!("defer {}", block(file, body)?),
        StmtKind::Start(e) => format!("start {}", expr(file, e)?),
        StmtKind::Yield { label: Some(label) } => format!("yield #{label}"),
        StmtKind::Yield { label: None } => "yield".into(),
        StmtKind::Expr(e) => expr(file, e)?,
    };
    Ok(match &s.label {
        Some(label) => format!("#{label}: {text}"),
        None => text,
    })
}

// 与 parser::LEVELS 的顺序一致。比较不结合，其余二元运算左结合。
const COMPARISON: u8 = 3;
const UNARY: u8 = 9;
const POSTFIX: u8 = 10;

fn binary(op: BinOp) -> (&'static str, u8) {
    match op {
        BinOp::Or => ("or", 1),
        BinOp::And => ("and", 2),
        BinOp::Eq => ("==", COMPARISON),
        BinOp::Ne => ("!=", COMPARISON),
        BinOp::Lt => ("<", COMPARISON),
        BinOp::Le => ("<=", COMPARISON),
        BinOp::Gt => (">", COMPARISON),
        BinOp::Ge => (">=", COMPARISON),
        BinOp::Else => ("??", 4),
        BinOp::Range => ("..", 5),
        BinOp::Add => ("+", 6),
        BinOp::Sub => ("-", 6),
        BinOp::Mul => ("*", 7),
        BinOp::Div => ("/", 7),
        BinOp::Rem => ("%", 7),
        BinOp::Shl => ("<<", 8),
        BinOp::Shr => (">>", 8),
    }
}

fn record_fields(file: &File, fields: &[(Name, Expr)]) -> Text {
    if fields.is_empty() {
        return Ok("{}".into());
    }
    let fields = join(fields, ", ", |(name, e)| {
        Ok(format!("{name}: {}", expr(file, e)?))
    })?;
    Ok(format!("{{ {fields} }}"))
}

pub(super) fn string(value: &str) -> String {
    // Faux 只支持这四种转义。其余字符（包括回车）原样写入。
    let mut out = String::from("\"");
    for ch in value.chars() {
        match ch {
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            ch => out.push(ch),
        }
    }
    out.push('"');
    out
}

pub(in super::super) fn expr(file: &File, e: &Expr) -> Text {
    subexpr(file, e, 0)
}

fn subexpr(file: &File, e: &Expr, minimum: u8) -> Text {
    use ExprKind as E;
    let invalid = |message: &str| format!("{}:{}: {message}", e.pos.line, e.pos.col);
    let mut level = POSTFIX;
    let mut text = match &e.kind {
        E::Int(value) | E::Decimal(value) | E::Name(value) => value.clone(),
        E::Str(value) => string(value),
        E::Bool(value) => value.to_string(),
        E::None => "none".into(),
        E::Tuple(items) if items.len() == 1 => {
            return Err(invalid("单元素元组表达式没有对应的源码写法"));
        }
        E::Tuple(items) => format!("({})", join(items, ", ", |e| expr(file, e))?),
        E::Array(items) => format!("[{}]", join(items, ", ", |e| expr(file, e))?),
        // if、match、for 等紧跟块的位置，必须用括号让解析器识别记录字面量。
        E::Record { ty, fields } => format!("({} {})", ty.join("."), record_fields(file, fields)?),
        E::Update { base, fields } => format!(
            "{} with {}",
            subexpr(file, base, POSTFIX)?,
            record_fields(file, fields)?
        ),
        E::Field { base, name } => format!("{}.{name}", subexpr(file, base, POSTFIX)?),
        E::Index { base, index } => {
            format!("{}[{}]", subexpr(file, base, POSTFIX)?, expr(file, index)?)
        }
        E::Call {
            callee,
            const_args,
            args,
        } => {
            let mut call = subexpr(file, callee, POSTFIX)?;
            if let Some(constants) = const_args {
                let constants = join(constants, ", ", |arg| {
                    if arg.label.is_some() {
                        return Err(invalid("常量实参不能带标签"));
                    }
                    subexpr(file, &arg.value, UNARY)
                })?;
                // 状态实参的右尖括号与调用的右尖括号不可合并成移位运算符。
                let space = if constants.ends_with('>') { " " } else { "" };
                call.push_str(&format!("::<{constants}{space}>"));
            }
            let args = join(args, ", ", |arg| {
                let value = expr(file, &arg.value)?;
                Ok(match &arg.label {
                    Some(label) => format!("{label}: {value}"),
                    None => value,
                })
            })?;
            format!("{call}({args})")
        }
        E::Unary { op, operand } => {
            level = UNARY;
            let op = match op {
                UnOp::Neg => "-",
                UnOp::Not => "not ",
                UnOp::Place => "&",
                UnOp::Move => "move ",
            };
            format!("{op}{}", subexpr(file, operand, UNARY)?)
        }
        E::Binary { op, left, right } => {
            let (op, precedence) = binary(*op);
            level = precedence;
            let left = subexpr(file, left, level + u8::from(level == COMPARISON))?;
            let right = subexpr(file, right, level + 1)?;
            format!("{left} {op} {right}")
        }
        E::Try(base) => optional(subexpr(file, base, POSTFIX)?),
        E::Force(base) => format!("{}!", subexpr(file, base, POSTFIX)?),
        E::Labeled { label, inner } => {
            level = UNARY;
            format!("#{label} {}", subexpr(file, inner, UNARY)?)
        }
        E::If {
            conds,
            then,
            otherwise,
        } => {
            let mut text = format!(
                "if {} {}",
                conditions(file, conds, false)?,
                block(file, then)?
            );
            if let Some(otherwise) = otherwise {
                if !matches!(otherwise.kind, E::Block(_) | E::If { .. }) {
                    return Err(invalid("else 后只能接块或另一个 if"));
                }
                text.push_str(&format!(" else {}", expr(file, otherwise)?));
            }
            text
        }
        E::Match { scrutinee, arms } => {
            let arms = join(arms, ", ", |arm| {
                Ok(format!(
                    "{} => {}",
                    pattern(file, &arm.pattern)?,
                    expr(file, &arm.body)?
                ))
            })?;
            format!("match {} {{ {arms} }}", expr(file, scrutinee)?)
        }
        E::Block(body) => block(file, body)?,
        E::Lambda {
            params: args,
            result,
            body,
        } => {
            if args.iter().any(|p| p.default.is_some()) {
                return Err(invalid("匿名函数参数不能有默认值"));
            }
            let mut text = format!("fn{}", params(file, args)?);
            if let Some(t) = result {
                text.push_str(&format!(" -> {}", ty(file, t)?));
            }
            format!("{text} {}", block(file, body)?)
        }
        E::Define(d) => {
            // define 右边读取完整表达式，所以嵌套在运算符中时必须包住整个登记。
            level = 0;
            format!(
                "define {} = {}",
                subexpr(file, &d.target, POSTFIX)?,
                expr(file, &d.value)?
            )
        }
    };
    if let Some(arg) = file.state_args.get(&e.id) {
        if !matches!(e.kind, E::Name(_) | E::Field { .. }) {
            return Err(invalid("状态实参只能紧跟名字或限定名"));
        }
        text.push_str(&format!("<{}>", ty(file, arg)?));
    }
    Ok(if level < minimum {
        format!("({text})")
    } else {
        text
    })
}

#[cfg(test)]
mod tests {
    use super::super::tests::{parse, round_trip};
    use super::*;

    #[test]
    fn binary_operators_keep_both_nesting_orders() {
        let ops = [
            "or", "and", "==", "!=", "<", "<=", ">", ">=", "??", "..", "+", "-", "*", "/", "%",
            "<<", ">>",
        ];
        for a in ops {
            for b in ops {
                round_trip(&format!("fn f() {{ (x {a} y) {b} z; x {a} (y {b} z) }}"));
            }
        }
    }

    #[test]
    fn operators_and_state_arguments_preserve_the_tree() {
        assert_eq!(
            round_trip("fn f(value:i32)->i32{value*6}"),
            "fn f(value: i32) -> i32 { value * 6 }"
        );
        round_trip(
            r#"fn f() {
            a - (b - c)
            (a < b) == (c >= d)
            (a * b) << (c >> d)
            (-x)! = y? ? ?? (a ?? b)
            (#p f)(a)
            (#p x).n
            f::<(n + 1), rate<T> >(x: &a, y: move b)
            things.rate<Map<i32, Id<T>>>[0]
            (define Data.row = value) + 1
            not (a and (b or c))
        }"#,
        );
    }

    #[test]
    fn types_patterns_and_blocks_preserve_the_tree() {
        round_trip(
            r#"fn f(x: inout [Map<T, [i32; n + 1]>], y: fn()? ? = none) -> escaping sim fn(ref i32, own T) -> (T) {
            #count: var total: i32 = 1_000i32
            let (first, _) = (x, 0.12f32)
            alias entry = x[0]
            guard let Some(v) = y, alias item = x[0] else { return }
            guard (ok or (if v { true })) else { return }
            while (Point { x: 1 }).x > 0 { break }
            for i in 0..n { continue }
            with handle = open() { defer { close() } }
            loop { yield #s; yield; break }
            start work(fn(x: ref T) -> i32 { x.n })
            let other = first with { x: [1, 2, 3] }
            #exit: return if (Point { x: 1 }).x == 1 {
                match entry { Empty() => 0, Tag.More(v) => v, -1 => 3, _ => 4 }
            } else if true { 7 } else { 8 }
        }"#,
        );
    }

    #[test]
    fn strings_use_only_faux_escapes() {
        round_trip("fn f() { \"中文\\n\\t\\\"\\\\\r\" }");
    }

    #[test]
    fn synthetic_types_without_a_source_spelling_are_rejected() {
        let file = parse("fn f() {}");
        let entry = Type::EntryOf {
            id: NodeId(1),
            registry: vec!["Items".into()],
        };
        assert!(ty(&file, &entry).unwrap_err().contains("Items"));
        let callback = Type::Function {
            params: vec![],
            result: Box::new(Type::Array(Box::new(Type::Tuple(vec![])))),
            sim: false,
            escaping: false,
        };
        assert!(ty(&file, &Type::Optional(Box::new(callback))).is_err());
    }
}
