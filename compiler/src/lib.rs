//! Faux 的编译器和解释器。

pub mod ast;
pub mod core;
pub mod emit;
pub mod check;
pub mod code;
pub mod lexer;
pub mod library;
pub mod lineage;
pub mod instances;
pub mod lower;
pub mod parser;
pub mod resolve;
pub mod run;
pub mod save;
pub mod types;
pub mod vm;
pub mod walk;
mod selector;
mod number;
#[path = "../../exec/src/exact.rs"]
mod exact;
mod effects;
mod forms;
mod framework;
mod linear;
mod downstream;
mod monomorph;
pub use monomorph::{closure_instances, instances as program_instances, validate_instances};

/// 一个源文件：路径，内容，是不是模组的。
#[derive(Clone, Debug, PartialEq, Eq)]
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
    let needs_instances = signatures.implementations.values().any(|item| {
        framework::column_role(&resolution.symbols[item.iface.0]).is_none() && item.store.is_none()
    });
    if checked.state_args.is_empty() && (needs_instances || checked.calls.values().any(|call| {
        let symbol = &resolution.symbols[call.target.0];
        call.method.is_some() || !call.types.is_empty() && (!program.files[symbol.file].1.decls[symbol.decl].external
            || signatures.routines.get(&call.target).is_some_and(|signature| !signature.bounds.is_empty()))
    })) {
        let artifacts = emit::artifacts(&program, &resolution, &signatures, &checked, true).map_err(|error| vec![error])?;
        validate_instances(&artifacts).map_err(|error| vec![error])?;
    }
    let mods: Vec<usize> = sources.iter().enumerate().filter(|(_, source)| source.is_mod).map(|(index, _)| index).collect();
    match lower::lower(&program, &resolution, &signatures, &checked, &mods) {
        Ok(code) => Ok(Built { program, resolution, signatures, checked, code }),
        Err(diagnostics) => Err(report(&program, &diagnostics)),
    }
}

/// 从源码在内存中编译并生成格式 1 核心形制品（不写入磁盘）。
/// 制品顺序与输入 `sources` 一致。
pub fn emit_artifacts(sources: &[SourceFile]) -> Result<Vec<core::Artifact>, Vec<String>> {
    emit_syntax(parse_sources(sources)?)
}

/// 编译已构造的语法图。解析源码与读取发布物从此处共用同一检查路径。
pub fn emit_syntax(files: Vec<(String, ast::File)>) -> Result<Vec<core::Artifact>, Vec<String>> {
    let (program, resolution, signatures, checked) = check_syntax(files)?;
    lower::validate(&program, &resolution, &signatures, &checked)
        .map_err(|diagnostics| report(&program, &diagnostics))?;
    emit::artifacts(&program, &resolution, &signatures, &checked, false)
        .map_err(|error| vec![error])
}

fn report(program: &resolve::Program, diagnostics: &[resolve::Diagnostic]) -> Vec<String> {
    diagnostics.iter().map(|d| format!("{}:{}:{}: {}", program.files[d.file].0, d.pos.line, d.pos.col, d.message)).collect()
}

fn frontend(sources: &[SourceFile]) -> Result<(resolve::Program, resolve::Resolution, types::Signatures, check::Checked), Vec<String>> {
    check_syntax(parse_sources(sources)?)
}

pub fn parse_sources(sources: &[SourceFile]) -> Result<Vec<(String, ast::File)>, Vec<String>> {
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
    Ok(files)
}

fn check_syntax(mut files: Vec<(String, ast::File)>) -> Result<(resolve::Program, resolve::Resolution, types::Signatures, check::Checked), Vec<String>> {
    framework::imports(&mut files)?;
    forms::expand(&mut files)?;
    framework::registrations(&mut files)?;
    forms::entries(&mut files);
    let mut program = resolve::Program { files };
    let mut resolution = resolve::resolve(&program);
    if !resolution.diagnostics.is_empty() {
        return Err(report(&program, &resolution.diagnostics));
    }
    framework::columns(&mut program, &resolution)?;
    let (signatures, diagnostics) = types::signatures(&program, &resolution);
    if !diagnostics.is_empty() {
        return Err(report(&program, &diagnostics));
    }
    let mut checked = check::check(&program, &resolution, &signatures);
    if !checked.diagnostics.is_empty() {
        return Err(report(&program, &checked.diagnostics));
    }
    resolution.refs.extend(checked.store_roots.drain());
    if !checked.state_args.is_empty() {
        let artifacts = emit::artifacts(&program, &resolution, &signatures, &checked, true).map_err(|e| vec![e])?;
        for (id, arg) in program_instances(&artifacts).map_err(|e| vec![e])?.roots {
            let index = resolution.symbols.iter().position(|sym| sym.module == id.pkg && sym.name == id.name).unwrap();
            checked.instances.push((resolve::SymId(index), arg));
        }
    }
    Ok((program, resolution, signatures, checked))
}
