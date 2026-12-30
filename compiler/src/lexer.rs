//! 词法。换行是有意义的记号：语句以换行结束。圆括号和方括号内部的换行被忽略，
//! 花括号内部恢复为有意义，所以写在实参里的块仍然按行分语句。

use std::fmt;
use std::ops::Range;

#[derive(Clone, Debug, PartialEq)]
pub enum Tok {
    Ident(String),
    Int(String),
    Decimal(String),
    Str(String),
    /// 运算符与标点，按原样保存。
    Sym(&'static str),
    Newline,
    Eof,
}

impl fmt::Display for Tok {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Tok::Ident(s) | Tok::Int(s) | Tok::Decimal(s) => write!(f, "`{s}`"),
            Tok::Str(s) => write!(f, "\"{s}\""),
            Tok::Sym(s) => write!(f, "`{s}`"),
            Tok::Newline => write!(f, "换行"),
            Tok::Eof => write!(f, "文件结尾"),
        }
    }
}

pub use crate::ast::Pos;

#[derive(Clone, Debug)]
pub struct Token {
    pub tok: Tok,
    pub pos: Pos,
}

#[derive(Debug)]
pub struct Error {
    pub pos: Pos,
    pub message: String,
}

/// 较长的在前，保证最长匹配。
const SYMBOLS: &[&str] = &[
    "???", "..", "->", "=>", "==", "!=", "<=", ">=", "<<", ">>", "+=", "-=", "*=", "/=", "%=", "??", "::",
    "(", ")", "[", "]", "{", "}", ",", ":", ";", ".", "=", "<", ">", "+", "-", "*", "/",
    "%", "&", "?", "!", "#", "@",
];

/// 同一个记号的另一种写法。它们在这里就被换成正式的写法，之后的阶段看不到区别。
const SYMBOL_ALIASES: &[(char, Tok)] = &[
    ('→', Tok::Sym("->")),
    ('⇒', Tok::Sym("=>")),
    ('≠', Tok::Sym("!=")),
    ('≤', Tok::Sym("<=")),
    ('≥', Tok::Sym(">=")),
];
/// 这门语言叫 Faux，法语里的"假"。所以 `faux` 是 `false`，`vrai` 是 `true`。
/// 任务挂起到下一帧可以写成打个盹；补丁可以贴一张创可贴。
const WORD_ALIASES: &[(&str, &str)] =
    &[("faux", "false"), ("vrai", "true"), ("zzz", "yield"), ("∅", "none"), ("🩹", "patch"), ("…", "todo")];

pub fn lex(source: &str) -> Result<Vec<Token>, Error> {
    Lexer::new(source).run(None)
}

pub(crate) fn lex_with_ranges(source: &str) -> Result<(Vec<Token>, Vec<Range<usize>>), Error> {
    let mut ranges = vec![];
    let tokens = Lexer::new(source).run(Some(&mut ranges))?;
    Ok((tokens, ranges))
}

struct Lexer {
    chars: Vec<char>,
    at: usize,
    byte: usize,
    pos: Pos,
    /// 当前所在的括号层。最内层是圆括号或方括号时，换行不产生记号。
    nest: Vec<char>,
}

impl Lexer {
    fn new(source: &str) -> Self {
        Self { chars: source.chars().collect(), at: 0, byte: 0, pos: Pos { line: 1, col: 1 }, nest: vec![] }
    }

    fn run(mut self, mut ranges: Option<&mut Vec<Range<usize>>>) -> Result<Vec<Token>, Error> {
        let mut out: Vec<Token> = vec![];
        loop {
            self.skip_blank();
            // 别名和字符串转义会改变记号的长度，区间取自原文。
            let start = self.byte;
            let pos = self.pos;
            let Some(c) = self.peek() else {
                if let Some(ranges) = ranges { ranges.push(start..start); }
                out.push(Token { tok: Tok::Eof, pos });
                return Ok(out);
            };
            let tok = if c == '\n' {
                self.bump();
                if self.newlines_matter() && !matches!(out.last(), None | Some(Token { tok: Tok::Newline, .. })) {
                    Tok::Newline
                } else {
                    continue;
                }
            } else if c.is_ascii_digit() {
                self.number()
            } else if c == '"' {
                self.string(pos)?
            } else if is_ident_start(c) {
                let word = self.take_while(is_ident_continue);
                Tok::Ident(alias(&word).unwrap_or(&word).into())
            } else if let Some(word) = alias(&c.to_string()) {
                self.bump();
                Tok::Ident(word.into())
            } else if let Some((_, tok)) = SYMBOL_ALIASES.iter().find(|(alias, _)| *alias == c) {
                self.bump();
                tok.clone()
            } else {
                self.symbol(pos)?
            };
            if let Some(ranges) = &mut ranges { ranges.push(start..self.byte); }
            out.push(Token { tok, pos });
        }
    }

    fn newlines_matter(&self) -> bool {
        !matches!(self.nest.last(), Some('(' | '['))
    }

    fn peek(&self) -> Option<char> {
        self.chars.get(self.at).copied()
    }

    fn peek_at(&self, offset: usize) -> Option<char> {
        self.chars.get(self.at + offset).copied()
    }

    fn bump(&mut self) -> char {
        let c = self.chars[self.at];
        self.at += 1;
        self.byte += c.len_utf8();
        if c == '\n' {
            self.pos = Pos { line: self.pos.line + 1, col: 1 };
        } else {
            self.pos.col += 1;
        }
        c
    }

    fn take_while(&mut self, keep: fn(char) -> bool) -> String {
        let mut s = String::new();
        while let Some(c) = self.peek().filter(|&c| keep(c)) {
            s.push(c);
            self.bump();
        }
        s
    }

    /// 跳过空白与注释，但不越过换行。
    fn skip_blank(&mut self) {
        loop {
            match self.peek() {
                Some(c) if c != '\n' && c.is_whitespace() => {
                    self.bump();
                }
                Some('/') if self.peek_at(1) == Some('/') => {
                    while self.peek().is_some_and(|c| c != '\n') {
                        self.bump();
                    }
                }
                _ => return,
            }
        }
    }

    fn number(&mut self) -> Tok {
        let mut text = self.take_while(|c| c.is_ascii_digit() || c == '_');
        // `0..n` 是区间，不是小数。
        let fraction = self.peek() == Some('.') && self.peek_at(1).is_some_and(|c| c.is_ascii_digit());
        if fraction {
            text.push(self.bump());
            text.push_str(&self.take_while(|c| c.is_ascii_digit() || c == '_'));
        }
        text.push_str(&self.take_while(is_ident_continue));
        if fraction { Tok::Decimal(text) } else { Tok::Int(text) }
    }

    fn string(&mut self, start: Pos) -> Result<Tok, Error> {
        self.bump();
        let mut s = String::new();
        loop {
            match self.peek() {
                None | Some('\n') => return Err(Error { pos: start, message: "字符串没有结束".into() }),
                Some('"') => {
                    self.bump();
                    return Ok(Tok::Str(s));
                }
                Some('\\') => {
                    self.bump();
                    let pos = self.pos;
                    s.push(match self.peek() {
                        Some('n') => '\n',
                        Some('t') => '\t',
                        Some(c @ ('\\' | '"')) => c,
                        _ => return Err(Error { pos, message: "不认识的转义".into() }),
                    });
                    self.bump();
                }
                Some(_) => s.push(self.bump()),
            }
        }
    }

    fn symbol(&mut self, pos: Pos) -> Result<Tok, Error> {
        let rest: String = self.chars[self.at..].iter().take(3).collect();
        let Some(sym) = SYMBOLS.iter().find(|s| rest.starts_with(**s)) else {
            return Err(Error { pos, message: format!("不认识的字符 `{}`", self.chars[self.at]) });
        };
        for _ in 0..sym.chars().count() {
            self.bump();
        }
        match *sym {
            "(" | "[" | "{" => self.nest.push(sym.chars().next().unwrap()),
            ")" | "]" | "}" => {
                self.nest.pop();
            }
            _ => {}
        }
        // `???`：这里还没写。
        Ok(if *sym == "???" { Tok::Ident("todo".into()) } else { Tok::Sym(sym) })
    }
}

fn alias(word: &str) -> Option<&'static str> {
    WORD_ALIASES.iter().find(|(alias, _)| *alias == word).map(|(_, formal)| *formal)
}

fn is_ident_start(c: char) -> bool {
    c == '_' || c.is_alphabetic()
}

fn is_ident_continue(c: char) -> bool {
    c == '_' || c.is_alphanumeric()
}
