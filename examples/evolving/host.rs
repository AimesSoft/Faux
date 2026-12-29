//! 两个示例的发布物和长连接由参考执行器及两种原生配置共用。
use faux::SourceFile;
use faux_pipeline::release::Release;
use std::io::Write;

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

macro_rules! source {
    ($name:literal) => {
        ($name, include_str!(concat!($name, ".fx")))
    };
}

// 每个作者只拿到上一次发布的包和自己的新模块。
fn build(files: [(&str, &str); 3]) -> Result<(Release, SourceFile, SourceFile)> {
    let [base, first, second] = files.map(|(name, text)| SourceFile {
        path: format!("{name}.fx"),
        text: text.into(),
        is_mod: name != files[0].0,
    });
    let original = Release::compile(&faux::library::complete(vec![base]))?;
    Ok((original, first, second))
}

pub fn extend(previous: &Release, edit: SourceFile) -> Result<Release> {
    Ok(Release::decode(&previous.encode()?)?.append(&[edit])?)
}

#[cfg(unix)]
pub fn connection() -> std::io::Result<(impl Write, impl std::io::Read)> {
    std::os::unix::net::UnixStream::pair()
}

#[cfg(not(unix))]
pub fn connection() -> std::io::Result<(impl Write, impl std::io::Read)> {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0))?;
    let writer = std::net::TcpStream::connect(listener.local_addr()?)?;
    Ok((writer, listener.accept()?.0))
}

pub fn service() -> Result<(Release, SourceFile, SourceFile)> {
    build([source!("service"), source!("rule"), source!("correction")])
}

pub fn panel() -> Result<(Release, SourceFile, SourceFile)> {
    build([source!("panel"), source!("inspector"), source!("compact")])
}
