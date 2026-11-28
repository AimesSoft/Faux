//! Faux 的编译器和解释器。

pub mod ast;
pub mod core;
pub mod emit;
pub mod check;
pub mod code;
pub mod lexer;
pub mod lower;
pub mod parser;
pub mod resolve;
pub mod run;
pub mod types;
pub mod vm;
pub mod walk;
mod number;
#[path = "../../exec/src/exact.rs"]
mod exact;
mod effects;
mod linear;

/// 一个源文件：路径，内容，是不是模组的。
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
    let (program, resolution, signatures, checked) = frontend(sources)?;
    let mut implementations = vec![];
    for (index, symbol) in resolution.symbols.iter().enumerate() {
        let Some(implementation) = signatures.implementations.get(&resolve::SymId(index)) else { continue; };
        if let Some((_, previous)) = implementations.iter().find(|(known, _): &&(&types::Implementation, &resolve::Symbol)| {
            known.iface == implementation.iface && known.for_type == implementation.for_type
        }) {
            let interface = &resolution.symbols[implementation.iface.0];
            let (path, file) = &program.files[symbol.file];
            let pos = file.decls[symbol.decl].pos;
            return Err(vec![format!("{path}:{}:{}: 装载失败：接口 `{}.{}` 对 `{}` 的实现冲突：`{}` 和 `{}`",
                pos.line, pos.col, interface.module, interface.name, implementation.for_type, previous.module, symbol.module)]);
        }
        implementations.push((implementation, symbol));
    }
    let mods: Vec<usize> = sources.iter().enumerate().filter(|(_, source)| source.is_mod).map(|(index, _)| index).collect();
    match lower::lower(&program, &resolution, &signatures, &checked, &mods) {
        Ok(code) => Ok(Built { program, resolution, signatures, checked, code }),
        Err(diagnostics) => Err(report(&program, &diagnostics)),
    }
}

fn report(program: &resolve::Program, diagnostics: &[resolve::Diagnostic]) -> Vec<String> {
    diagnostics.iter().map(|d| format!("{}:{}:{}: {}", program.files[d.file].0, d.pos.line, d.pos.col, d.message)).collect()
}

fn frontend(sources: &[SourceFile]) -> Result<(resolve::Program, resolve::Resolution, types::Signatures, check::Checked), Vec<String>> {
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
    let program = resolve::Program { files };
    let resolution = resolve::resolve(&program);
    if !resolution.diagnostics.is_empty() {
        return Err(report(&program, &resolution.diagnostics));
    }
    let (signatures, diagnostics) = types::signatures(&program, &resolution);
    if !diagnostics.is_empty() {
        return Err(report(&program, &diagnostics));
    }
    let checked = check::check(&program, &resolution, &signatures);
    if !checked.diagnostics.is_empty() {
        return Err(report(&program, &checked.diagnostics));
    }
    Ok((program, resolution, signatures, checked))
}
