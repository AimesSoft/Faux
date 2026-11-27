use faux::{
    ast::DeclKind,
    lexer::{self, Pos, Tok, Token},
    parser,
};
use std::{
    collections::BTreeMap,
    env, fs,
    path::{Path, PathBuf},
    process::ExitCode,
};

struct Source<'a> {
    text: &'a str,
    lines: Vec<usize>,
}

impl<'a> Source<'a> {
    fn new(text: &'a str) -> Self {
        Self {
            text,
            lines: std::iter::once(0)
                .chain(text.match_indices('\n').map(|(at, _)| at + 1))
                .collect(),
        }
    }

    fn offset(&self, pos: Pos) -> usize {
        let row = pos.line as usize - 1;
        let start = self.lines[row];
        let end = self.lines.get(row + 1).copied().unwrap_or(self.text.len());
        start
            + self.text[start..end]
                .char_indices()
                .nth(pos.col as usize - 1)
                .map_or(end - start, |(at, _)| at)
    }

    fn docs(&self, pos: Pos) -> String {
        let start = self.lines[pos.line as usize - 1];
        if !self.text[start..self.offset(pos)].trim().is_empty() {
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

    fn snippet(&self, tokens: &[Token]) -> &'a str {
        let last = tokens.last().unwrap();
        let start = self.offset(last.pos);
        let rest = &self.text[start..];
        let first = rest.chars().next().unwrap();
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
                    match chars.next().unwrap() {
                        (at, '"') => break at + 1,
                        (_, '\\') => {
                            chars.next();
                        }
                        _ => {}
                    }
                }
            }
            _ => first.len_utf8(),
        };
        &self.text[self.offset(tokens[0].pos)..start + length]
    }
}

fn code(out: &mut String, text: &str) {
    let fence = "`".repeat(3.max(1 + text.split(|ch| ch != '`').map(str::len).max().unwrap_or(0)));
    out.push_str(&format!("\n{fence}fx\n{text}\n{fence}\n"));
}

fn description(out: &mut String, text: String) {
    if !text.is_empty() {
        out.push_str(&format!("\n{text}\n"));
    }
}

fn render(text: &str) -> Result<(String, String), String> {
    let error = |pos: Pos, msg: String| format!("{}:{}: {msg}", pos.line, pos.col);
    let tokens = lexer::lex(text).map_err(|err| error(err.pos, err.message))?;
    let file = parser::parse(tokens.clone()).map_err(|err| error(err.pos, err.message))?;
    let source = Source::new(text);
    let module = file.module.join(".");
    let mut out = format!("# `{module}`\n\n域：`{}`\n", file.domain);
    description(
        &mut out,
        source.docs(
            tokens
                .iter()
                .find(|token| token.tok != Tok::Newline)
                .unwrap()
                .pos,
        ),
    );
    let mut starts: Vec<_> = file
        .decls
        .iter()
        .map(|decl| {
            tokens.partition_point(|token| {
                (token.pos.line, token.pos.col) < (decl.pos.line, decl.pos.col)
            })
        })
        .collect();
    starts.push(tokens.len() - 1);
    for (decl, bounds) in file.decls.iter().zip(starts.windows(2)) {
        let mut part = &tokens[bounds[0]..bounds[1]];
        while matches!(part.last().unwrap().tok, Tok::Newline | Tok::Sym(";")) {
            part = &part[..part.len() - 1];
        }
        let (label, name, body) = match &decl.kind {
            DeclKind::Record { name, .. } => ("类型", name.clone(), !decl.external),
            DeclKind::Enum { name, .. } => ("枚举", name.clone(), false),
            DeclKind::Const { name, .. } => ("常量", name.clone(), false),
            DeclKind::Registry { name, .. } => ("注册表", name.clone(), false),
            DeclKind::Stage { name, .. } => ("数据阶段", name.clone(), false),
            DeclKind::Phase { name, .. } => ("系统阶段", name.clone(), false),
            DeclKind::Routine(routine) => (
                if routine.phase.is_some() {
                    "系统"
                } else {
                    "函数"
                },
                routine.name.join("."),
                routine.body.is_some(),
            ),
            DeclKind::Generate { name, .. } => ("生成器", name.clone(), true),
            DeclKind::Define(_) => ("条目定义", String::new(), false),
            DeclKind::Extend { target, .. } => ("类型扩展", target.join("."), false),
            DeclKind::Patch(patch) => ("补丁", patch.name.clone(), true),
        };
        out.push_str(&format!("\n## {label}"));
        if !name.is_empty() {
            out.push_str(&format!(" `{name}`"));
        }
        out.push('\n');
        description(&mut out, source.docs(decl.pos));
        if !body {
            code(&mut out, source.snippet(part));
            continue;
        }
        let mut depth = 0;
        let open = part
            .iter()
            .rposition(|token| {
                match token.tok {
                    Tok::Sym("}") => depth += 1,
                    Tok::Sym("{") => depth -= 1,
                    _ => {}
                }
                depth == 0
            })
            .unwrap();
        code(&mut out, source.snippet(&part[..open]));
        if let DeclKind::Record { fields, .. } = &decl.kind {
            let mut starts = vec![];
            for at in open + 1..part.len() - 1 {
                let token = &part[at];
                if depth == 0
                    && let Some(field) = fields.get(starts.len())
                    && matches!(&token.tok, Tok::Ident(name) if *name == field.name)
                    && part[at + 1].tok == Tok::Sym(":")
                {
                    starts.push(at);
                }
                match token.tok {
                    Tok::Sym("(" | "[" | "{") => depth += 1,
                    Tok::Sym(")" | "]" | "}") => depth -= 1,
                    _ => {}
                }
            }
            starts.push(part.len() - 1);
            for (field, span) in fields.iter().zip(starts.windows(2)) {
                let mut end = span[1];
                while matches!(part[end - 1].tok, Tok::Newline | Tok::Sym(",")) {
                    end -= 1;
                }
                out.push_str(&format!("\n### 字段 `{}`\n", field.name));
                description(&mut out, source.docs(part[span[0]].pos));
                code(&mut out, source.snippet(&part[span[0]..end]));
            }
        }
    }
    if file.decls.is_empty() {
        out.push_str("\n本模块没有声明。\n");
    }
    Ok((module, out))
}

fn collect(path: &Path, files: &mut Vec<PathBuf>) -> std::io::Result<()> {
    if path.is_dir() {
        for item in fs::read_dir(path)? {
            let item = item?;
            if !item.file_type()?.is_symlink() {
                collect(&item.path(), files)?;
            }
        }
    } else if path.extension().is_some_and(|ext| ext == "fx") {
        files.push(path.into());
    }
    Ok(())
}

fn run() -> Result<(), String> {
    let args: Vec<_> = env::args_os().skip(1).map(PathBuf::from).collect();
    let [input, output] = args.as_slice() else {
        return Err("用法：fauxdoc <源目录或 .fx 文件> <输出目录>".into());
    };
    let mut files = vec![];
    collect(input, &mut files).map_err(|err| format!("读取 {}：{err}", input.display()))?;
    if files.is_empty() {
        return Err(format!("{} 中没有 .fx 源文件", input.display()));
    }
    files.sort();
    let mut pages = BTreeMap::new();
    for file in files {
        let text =
            fs::read_to_string(&file).map_err(|err| format!("读取 {}：{err}", file.display()))?;
        let (name, page) = render(&text).map_err(|err| format!("{}:{err}", file.display()))?;
        if pages.insert(name.clone(), page).is_some() {
            return Err(format!("模块名重复：{name}"));
        }
    }
    fs::create_dir_all(output).map_err(|err| format!("创建输出目录：{err}"))?;
    for (name, text) in pages {
        let path = output.join(format!("{name}.md"));
        fs::write(&path, text).map_err(|err| format!("写入 {}：{err}", path.display()))?;
    }
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_positions() {
        let (_, page) = render("module 中文 : sim\r\n/// 不属于记录\r\n\r\nstruct R {\r\n /// 说明\r\n 名称: Text = \"///🩹\", other: Map<Text, Id<R>>\r\n}\r\n/// 第一行\n/// 第二行\nfn run(参数: Text = \"{\") → Text { 参数 }\n").unwrap();
        assert!(page.contains("第一行\n第二行"));
        assert!(page.contains("### 字段 `名称`\n\n说明\n\n```fx\n名称: Text = \"///🩹\"\n"));
        assert!(page.contains("other: Map<Text, Id<R>>\n"));
        assert!(page.contains("fn run(参数: Text = \"{\") → Text\n"));
        assert!(!page.contains("不属于记录"));
    }
}
