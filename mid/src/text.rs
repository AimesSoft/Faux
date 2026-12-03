//! 优化形的文本：打印再解析得到同一个模块，不保留注释。
//!
//! 风格同执行形文本。首行是执行形的会话头 JSON；`func 名 JSON` 开始一个函数，JSON 里是
//! 执行形区域头和内联帧表；`b0(v0: i32, v1: bool):` 开始一个块并声明参数；其余每行一条指令：
//!
//! ```text
//! v2: i32, v3: bool = OvArith ["Add","v0","v1"]
//! Check ["Overflow","v3"] @"main:0" f0
//! Ret ["v2"]
//! ```
//!
//! 定义的值连同类型写在 `=` 前；指令名和 JSON 操作数按 `Op`、`Term` 的构造写，值写作
//! `"v3"`，跳转目标写作 `["b1",["v2"]]`；`@` 后是位点（`节点:序号` 的 JSON 字符串）和内联帧号。
//! 每块以一条终结指令结束。
//!
//! 原样指令写作 `RawOp {"raw":{"op":执行形操作,"inputs":{槽:[值]}},"outputs":[槽]}`；原样终结的
//! 正常出口和耗尽出口各写作 `{"outputs":[槽],"target":["b2",[值]]}`，出口写出的值是该后继的前几个参数：
//!
//! ```text
//! RawTerm {"raw":{"op":{"Row":["hp","c","scan.done:0"]},"inputs":{"c":["v2"]}},"normal":{"outputs":["c","hp"],"target":["b2",[]]},"exhausted":{"outputs":["c"],"target":["b3",[]]}} @"scan.next:0" f0
//! ```
//!
//! 类型写作 `i32`、`u8.wrap`、`i64.sat`、`fix`、`f32`、`f64`、`bool`、`entity`、`text`、`snapshot`、
//! `bits`，或关键字加 JSON：`registry "布局"`、`tag "布局"`、`inout "布局"`、`readonly "布局"`、
//! `opaque {执行形槽类型}`。空行及 `#` 开头的行不构成内容。

use crate::ir::*;
use faux_exec::{
    abi::{Id, Names},
    ir::{Header, Site},
    number::{Number, Overflow},
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::{
    fmt::{self, Display, Write},
    str::FromStr,
};

/// 函数行的 JSON。
#[derive(Serialize)]
struct HeadOut<'a> {
    header: &'a Header,
    frames: &'a [InlineFrame],
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HeadIn {
    header: Header,
    frames: Vec<InlineFrame>,
}

fn is_term(name: &str) -> bool {
    matches!(
        name,
        "Br" | "Jump" | "Ret" | "Yield" | "Call" | "Next" | "RawTerm"
    )
}

fn quoted(name: &str) -> String {
    serde_json::to_string(name).unwrap()
}

impl Display for Scalar {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Number(Number::Integer {
                bits,
                signed,
                overflow,
            }) => {
                write!(out, "{}{bits}", if *signed { 'i' } else { 'u' })?;
                out.write_str(match overflow {
                    Overflow::Check => "",
                    Overflow::Wrap => ".wrap",
                    Overflow::Saturate => ".sat",
                })
            }
            Self::Number(Number::Fix) => out.write_str("fix"),
            Self::Number(Number::F32) => out.write_str("f32"),
            Self::Number(Number::F64) => out.write_str("f64"),
            Self::Bool => out.write_str("bool"),
            Self::Entity => out.write_str("entity"),
            Self::Text => out.write_str("text"),
            Self::Snapshot => out.write_str("snapshot"),
            Self::Registry(name) => write!(out, "registry {}", quoted(name)),
            Self::Tag(name) => write!(out, "tag {}", quoted(name)),
        }
    }
}

impl Display for Type {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Word(scalar) => scalar.fmt(out),
            Self::Bits => out.write_str("bits"),
            Self::Place(Access::Inout, layout) => write!(out, "inout {}", quoted(layout)),
            Self::Place(Access::ReadOnly, layout) => write!(out, "readonly {}", quoted(layout)),
            Self::Opaque(ty) => write!(out, "opaque {}", serde_json::to_string(ty).unwrap()),
        }
    }
}

impl FromStr for Type {
    type Err = String;
    fn from_str(text: &str) -> Result<Self, String> {
        let mut cursor = Cursor::new(0, text);
        let ty = cursor.ty()?;
        cursor.finish()?;
        Ok(ty)
    }
}

/// 一行文本上的读取位置。
struct Cursor<'a> {
    line: usize,
    text: &'a str,
    at: usize,
}

impl<'a> Cursor<'a> {
    fn new(line: usize, text: &'a str) -> Self {
        Self { line, text, at: 0 }
    }
    fn err(&self, message: impl Display) -> String {
        format!("第 {} 行：{message}", self.line)
    }
    fn rest(&mut self) -> &'a str {
        let rest = &self.text[self.at..];
        let trimmed = rest.trim_start();
        self.at += rest.len() - trimmed.len();
        trimmed
    }
    fn peek(&mut self) -> Option<char> {
        self.rest().chars().next()
    }
    fn eat(&mut self, token: char) -> bool {
        let hit = self.peek() == Some(token);
        if hit {
            self.at += token.len_utf8();
        }
        hit
    }
    fn expect(&mut self, token: char) -> Result<(), String> {
        if self.eat(token) {
            Ok(())
        } else {
            Err(self.err(format_args!("缺 `{token}`")))
        }
    }
    fn word(&mut self) -> Result<&'a str, String> {
        let rest = self.rest();
        let end = rest
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '.'))
            .unwrap_or(rest.len());
        if end == 0 {
            return Err(self.err("缺名字"));
        }
        self.at += end;
        Ok(&rest[..end])
    }
    fn parse<T: FromStr<Err = String>>(&mut self) -> Result<T, String> {
        let word = self.word()?;
        word.parse().map_err(|err| self.err(err))
    }
    fn json<T: DeserializeOwned>(&mut self, what: &str) -> Result<T, String> {
        let mut stream = serde_json::Deserializer::from_str(self.rest()).into_iter::<T>();
        match stream.next() {
            Some(Ok(value)) => {
                self.at += stream.byte_offset();
                Ok(value)
            }
            Some(Err(err)) => Err(self.err(format_args!("{what}错误：{err}"))),
            None => Err(self.err(format_args!("缺{what}"))),
        }
    }
    fn finish(&mut self) -> Result<(), String> {
        let rest = self.rest();
        if rest.is_empty() {
            Ok(())
        } else {
            Err(self.err(format_args!("多余的内容：{rest}")))
        }
    }
    /// 下一个记号是不是值号。
    fn at_value(&mut self) -> bool {
        let mut chars = self.rest().chars();
        chars.next() == Some('v') && chars.next().is_some_and(|c| c.is_ascii_digit())
    }

    fn ty(&mut self) -> Result<Type, String> {
        let word = self.word()?;
        Ok(match word {
            "bits" => Type::Bits,
            "inout" => Type::Place(Access::Inout, self.json("布局名")?),
            "readonly" => Type::Place(Access::ReadOnly, self.json("布局名")?),
            "opaque" => Type::Opaque(self.json("槽类型")?),
            "registry" => Type::Word(Scalar::Registry(self.json("布局名")?)),
            "tag" => Type::Word(Scalar::Tag(self.json("布局名")?)),
            "fix" => Type::Word(Scalar::Number(Number::Fix)),
            "f32" => Type::Word(Scalar::Number(Number::F32)),
            "f64" => Type::Word(Scalar::Number(Number::F64)),
            "bool" => Type::Word(Scalar::Bool),
            "entity" => Type::Word(Scalar::Entity),
            "text" => Type::Word(Scalar::Text),
            "snapshot" => Type::Word(Scalar::Snapshot),
            _ => Type::Word(Scalar::Number(
                integer(word).ok_or_else(|| self.err(format_args!("未知类型：{word}")))?,
            )),
        })
    }
    /// `v0: i32, v1: bool`，直到不再有逗号。
    fn typed_values(&mut self) -> Result<Vec<(ValueId, Type)>, String> {
        let mut values = vec![];
        loop {
            let value = self.parse()?;
            self.expect(':')?;
            values.push((value, self.ty()?));
            if !self.eat(',') {
                return Ok(values);
            }
        }
    }
}

/// `i32`、`u8.wrap`、`i64.sat` 这类整数类型。
fn integer(word: &str) -> Option<Number> {
    let (base, overflow) = match word.split_once('.') {
        None => (word, Overflow::Check),
        Some((base, "wrap")) => (base, Overflow::Wrap),
        Some((base, "sat")) => (base, Overflow::Saturate),
        Some(_) => return None,
    };
    let signed = match base.chars().next()? {
        'i' => true,
        'u' => false,
        _ => return None,
    };
    let digits = &base[1..];
    let bits: u8 = digits.parse().ok()?;
    let number = Number::integer(bits, signed, overflow);
    (bits.to_string() == digits && number.valid()).then_some(number)
}

fn write_values(out: &mut fmt::Formatter<'_>, values: &[(ValueId, Type)]) -> fmt::Result {
    for (index, (value, ty)) in values.iter().enumerate() {
        if index > 0 {
            out.write_str(", ")?;
        }
        write!(out, "{value}: {ty}")?;
    }
    Ok(())
}

/// 打印一条指令：定义的值、名字与操作数、位点。操作数直接取序列化的文本，结构体字段保持声明顺序。
fn write_line(
    out: &mut fmt::Formatter<'_>,
    results: &[(ValueId, Type)],
    op: impl Serialize,
    at: &Option<At>,
) -> fmt::Result {
    out.write_str("  ")?;
    if !results.is_empty() {
        write_values(out, results)?;
        out.write_str(" = ")?;
    }
    let op = serde_json::to_string(&op).unwrap();
    match op.strip_prefix("{\"") {
        // `{"名字":操作数}`；名字是构造名，不含需要转义的字符。
        Some(rest) => {
            let (name, args) = rest.split_once("\":").unwrap();
            write!(out, "{name} {}", &args[..args.len() - 1])?
        }
        None => out.write_str(op.trim_matches('"'))?,
    }
    if let Some(At { site, frame }) = at {
        write!(out, " @{} {frame}", quoted(&site.to_string()))?;
    }
    out.write_char('\n')
}

impl Display for Module {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(out, "{}", serde_json::to_string(&self.config).unwrap())?;
        for (name, function) in &self.functions {
            let head = HeadOut {
                header: &function.header,
                frames: &function.frames,
            };
            writeln!(out, "func {name} {}", serde_json::to_string(&head).unwrap())?;
            for block in &function.blocks {
                write!(out, "{}(", block.id)?;
                write_values(out, &block.params)?;
                out.write_str("):\n")?;
                for inst in &block.body {
                    write_line(out, &inst.results, &inst.op, &inst.at)?;
                }
                write_line(out, &[], &block.end.term, &block.end.at)?;
            }
        }
        Ok(())
    }
}

/// 解析中、尚未遇到终结指令的块。
struct Open {
    id: BlockId,
    params: Vec<(ValueId, Type)>,
    body: Vec<Inst>,
}

/// 一条指令行：定义的值、名字、名字连同操作数的 JSON、位点。
struct Line {
    results: Vec<(ValueId, Type)>,
    name: Id,
    op: Value,
    at: Option<At>,
}

fn parse_line(cursor: &mut Cursor) -> Result<Line, String> {
    let results = if cursor.at_value() {
        let results = cursor.typed_values()?;
        cursor.expect('=')?;
        results
    } else {
        vec![]
    };
    let name = cursor.word()?.to_owned();
    let op = match cursor.peek() {
        None | Some('@') => Value::String(name.clone()),
        Some(_) => {
            let args: Value = cursor.json("操作数")?;
            Value::Object([(name.clone(), args)].into_iter().collect())
        }
    };
    let at = if cursor.eat('@') {
        let site: String = cursor.json("位点")?;
        let site: Site = site.parse().map_err(|err| cursor.err(err))?;
        Some(At {
            site,
            frame: cursor.parse()?,
        })
    } else {
        None
    };
    cursor.finish()?;
    Ok(Line {
        results,
        name,
        op,
        at,
    })
}

impl FromStr for Module {
    type Err = String;
    fn from_str(text: &str) -> Result<Self, String> {
        let mut lines = text.lines().enumerate().filter_map(|(index, line)| {
            let line = line.trim();
            (!line.is_empty() && !line.starts_with('#')).then_some((index + 1, line))
        });
        let (_, config) = lines.next().ok_or("缺会话头")?;
        let config =
            serde_json::from_str(config).map_err(|err| format!("会话头格式错误：{err}"))?;
        let mut functions: Names<Function> = Names::new();
        let mut current: Option<Id> = None;
        let mut open: Option<Open> = None;
        for (number, line) in lines {
            let mut cursor = Cursor::new(number, line);
            if let Some(rest) = line.strip_prefix("func ") {
                if let Some(block) = &open {
                    return Err(format!("第 {number} 行之前：块 {} 缺终结指令", block.id));
                }
                let (name, data) = rest.split_once(' ').ok_or_else(|| cursor.err("函数缺头"))?;
                let head: HeadIn = serde_json::from_str(data)
                    .map_err(|err| cursor.err(format_args!("函数头错误：{err}")))?;
                let function = Function {
                    header: head.header,
                    frames: head.frames,
                    blocks: vec![],
                };
                if functions.insert(name.to_owned(), function).is_some() {
                    return Err(cursor.err(format_args!("函数重复：{name}")));
                }
                current = Some(name.to_owned());
                continue;
            }
            if line.starts_with('b') && line[1..].starts_with(|c: char| c.is_ascii_digit()) {
                if current.is_none() {
                    return Err(cursor.err("块不在函数内"));
                }
                if let Some(block) = &open {
                    return Err(cursor.err(format_args!("块 {} 缺终结指令", block.id)));
                }
                let id = cursor.parse()?;
                cursor.expect('(')?;
                let params = if cursor.eat(')') {
                    vec![]
                } else {
                    let params = cursor.typed_values()?;
                    cursor.expect(')')?;
                    params
                };
                cursor.expect(':')?;
                cursor.finish()?;
                open = Some(Open {
                    id,
                    params,
                    body: vec![],
                });
                continue;
            }
            let Line {
                results,
                name,
                op,
                at,
            } = parse_line(&mut cursor)?;
            let block = open.as_mut().ok_or_else(|| cursor.err("指令不在块内"))?;
            if !is_term(&name) {
                let op = serde_json::from_value(op)
                    .map_err(|err| cursor.err(format_args!("指令错误：{err}")))?;
                block.body.push(Inst { results, op, at });
                continue;
            }
            if !results.is_empty() {
                return Err(cursor.err("终结指令不定义值"));
            }
            let term = serde_json::from_value(op)
                .map_err(|err| cursor.err(format_args!("终结指令错误：{err}")))?;
            let Open { id, params, body } = open.take().unwrap();
            functions
                .get_mut(current.as_ref().unwrap())
                .unwrap()
                .blocks
                .push(Block {
                    id,
                    params,
                    body,
                    end: Terminator { term, at },
                });
        }
        if let Some(block) = open {
            return Err(format!("块 {} 缺终结指令", block.id));
        }
        Ok(Self { config, functions })
    }
}
