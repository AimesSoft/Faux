//! 旧版工坊原稿的局部语法迁移。仅转换顶层 resource 以及该资源的 world 访问。
//! 使用编译器的记号和行列，保留字面量、注释、源文件和诊断行号。
use faux::lexer::{Tok, Token};
use std::{borrow::Cow, collections::BTreeSet};

pub(super) fn upgrade<'a>(text: &'a str, tokens: &[Token]) -> Cow<'a, str> {
    if !tokens
        .iter()
        .any(|t| matches!(&t.tok, Tok::Ident(s) if s == "resource"))
    {
        return Cow::Borrowed(text);
    }
    let mut row = 1;
    let mut col = 1;
    let mut chars = text.char_indices().peekable();
    let offsets: Vec<_> = tokens
        .iter()
        .map(|t| {
            while (row, col) < (t.pos.line, t.pos.col) {
                match chars.next() {
                    Some((_, '\n')) => {
                        row += 1;
                        col = 1;
                    }
                    Some(_) => col += 1,
                    None => break,
                }
            }
            chars.peek().map_or(text.len(), |(i, _)| *i)
        })
        .collect();
    let mut names = BTreeSet::new();
    let mut edits = Vec::new();
    let mut level = 0;
    let mut pending = None;
    for (i, t) in tokens.iter().enumerate() {
        match &t.tok {
            Tok::Ident(word) if word == "resource" && level == 0 => {
                if let (
                    Some(Token {
                        tok: Tok::Ident(name),
                        ..
                    }),
                    Some(Token {
                        tok: Tok::Sym("{"), ..
                    }),
                ) = (tokens.get(i + 1), tokens.get(i + 2))
                {
                    let ty = faux_wgpu::host::legacy_record_type(name);
                    edits.push((offsets[i], offsets[i] + 8, "struct".to_string()));
                    edits.push((offsets[i + 1], offsets[i + 1] + name.len(), ty.clone()));
                    pending = Some(format!("; var {name}: {ty} = default"));
                    names.insert(name.as_str());
                }
            }
            Tok::Sym("{") => level += 1,
            Tok::Sym("}") => {
                level -= 1;
                if level == 0
                    && let Some(suffix) = pending.take()
                {
                    edits.push((offsets[i] + 1, offsets[i] + 1, suffix));
                }
            }
            _ => {}
        }
    }
    if names.is_empty() {
        return Cow::Borrowed(text);
    }
    for (i, window) in tokens.windows(3).enumerate() {
        if matches!(&window[0].tok, Tok::Ident(w) if w=="world")
            && window[1].tok == Tok::Sym(".")
            && matches!(&window[2].tok, Tok::Ident(n) if names.contains(n.as_str()))
        {
            edits.push((offsets[i], offsets[i] + 5, "     ".into()));
            edits.push((offsets[i + 1], offsets[i + 1] + 1, " ".into()));
        }
    }
    edits.sort_by_key(|e| e.0);
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for (at, end, replacement) in edits {
        if at < last || !text.is_char_boundary(at) || !text.is_char_boundary(end) {
            return Cow::Borrowed(text);
        }
        out.push_str(&text[last..at]);
        out.push_str(&replacement);
        last = end;
    }
    out.push_str(&text[last..]);
    Cow::Owned(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn upgrades_only_tokens_and_keeps_original_lines() {
        let s = "// resource ghost {}\nresource pen { word:Text }\nfn build(){pen.word=\"中文🌊 world.pen\";world.pen.word=\"{}\"}\n";
        let changed = upgrade(s, &faux::lexer::lex(s).unwrap());
        assert_eq!(s.lines().count(), changed.lines().count());
        assert!(changed.starts_with("// resource ghost {}\nstruct PenState"));
        assert!(changed.contains("\"中文🌊 world.pen\";      pen.word="));
        assert!(changed.contains("var pen: PenState = default"));
    }
}
