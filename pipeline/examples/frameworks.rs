//! 两个宿主使用同一发布协议。工作入口、事件检查和布局重建由各自的库决定。
use faux::SourceFile;
use faux_pipeline::{
    evolution::{Error, Hold, Instance, Revision},
    release::Release,
};
use serde_json::json;
use std::io::{BufRead, BufReader, Write};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

macro_rules! source {
    ($name:literal) => {
        (
            $name,
            include_str!(concat!("../../examples/evolving/", $name, ".fx")),
        )
    };
}

// 每个作者只拿到上一次发布的包和自己的新模块。
fn build(files: [(&str, &str); 3]) -> Result<[Revision; 3]> {
    let [base, first, second] = files.map(|(name, text)| SourceFile {
        path: format!("{name}.fx"),
        text: text.into(),
        is_mod: name != files[0].0,
    });
    let original = Release::compile(&faux::library::complete(vec![base]))?;
    let a = Release::decode(&original.encode()?)?.append(&[first])?;
    let b = Release::decode(&a.encode()?)?.append(&[second])?;
    let revision = |p: Release| {
        assert!(!p.modules().iter().any(|m| m.pkg == "std.game"));
        let revision = Revision::from_modules(p.modules().to_vec(), p.hosts())?;
        assert!(revision.loaded().systems().is_empty() && revision.loaded().views().is_empty());
        Ok::<_, Error>(revision)
    };
    Ok([revision(original)?, revision(a)?, revision(b)?])
}

#[cfg(unix)]
fn connection() -> std::io::Result<(impl Write, impl std::io::Read)> {
    std::os::unix::net::UnixStream::pair()
}

#[cfg(not(unix))]
fn connection() -> std::io::Result<(impl Write, impl std::io::Read)> {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0))?;
    let writer = std::net::TcpStream::connect(listener.local_addr()?)?;
    Ok((writer, listener.accept()?.0))
}

pub fn service() -> Result<()> {
    let [base, a, b] = build([source!("service"), source!("rule"), source!("correction")])?;
    let mut worker = Instance::new(&base)?;
    let (mut sender, receiver) = connection()?;
    let mut lines = BufReader::new(receiver).lines();
    // 三条消息在换版前就已到达套接字。只有被接纳的工作绑定当前版本。
    sender.write_all(b"one\ntwo\ntwo\n")?;
    let mut read = || lines.next().expect("连接意外结束");
    let pending = worker.hold(Hold::Callback, "connection → receive");
    let message = read()?;
    let plan = worker.prepare(&a)?;
    assert!(matches!(worker.adopt(&plan), Err(Error::Blocked(_))));
    let initial = worker.invoke("service::receive", &[json!(message)])?;
    drop(pending);
    worker.adopt(&plan)?;
    let first = worker.invoke("service::receive", &[json!(read()?)])?;
    worker.adopt(&worker.prepare(&b)?)?;
    let second = worker.invoke("service::receive", &[json!(read()?)])?;
    assert_eq!(json!([initial, first, second]), json!([1, 3, 8]));
    assert_eq!(worker.invoke("rule::weight", &[json!(1)])?, 2);
    assert_eq!(
        worker.value("service::connection"),
        Some(json!({"accepted":3,"total":8}))
    );
    println!("同一连接的累计值 {initial} → {first} → {second}");
    Ok(())
}

pub fn panel() -> Result<()> {
    let [base, a, b] = build([source!("panel"), source!("inspector"), source!("compact")])?;
    let mut ui = Instance::new(&base)?;
    let rebuild = |ui: &mut Instance<'_>| ui.invoke("panel::rebuild", &[json!(ui.generation())]);
    rebuild(&mut ui)?;
    assert_eq!(ui.invoke("panel::click", &[json!(0), json!(10)])?, true);
    ui.invoke("panel::edit", &[json!("still here")])?;
    ui.adopt(&ui.prepare(&a)?)?;
    let state = ui.value("panel::panel").unwrap();
    assert_eq!(state["width"], 240);
    assert_eq!(state["children"].as_array().unwrap().len(), 2);
    rebuild(&mut ui)?;
    let before = ui.value("panel::panel").unwrap();
    assert_eq!(before["children"][2]["id"], 30);
    let old_target = &before["children"][1]["id"];
    ui.invoke("panel::drag", std::slice::from_ref(old_target))?;
    ui.adopt(&ui.prepare(&b)?)?;
    rebuild(&mut ui)?;
    let after = ui.value("panel::panel").unwrap();
    // 同一位置已经变成另一个组件。旧点击即使携带有效坐标，也不能激活新目标。
    assert_eq!(after["children"][1]["id"], 30);
    assert_eq!(after["dragging"], 0);
    assert_eq!(after["input"], "still here");
    for (generation, target) in [(1, old_target), (1, &json!(30)), (2, old_target)] {
        assert_eq!(
            ui.invoke("panel::click", &[json!(generation), target.clone()])?,
            false
        );
    }
    assert_eq!(ui.value("panel::panel").unwrap()["selected"], 10);
    assert_eq!(ui.invoke("panel::click", &[json!(2), json!(30)])?, true);
    println!(
        "按标识重建后的组件 {}，输入 {}，旧拖拽已取消",
        after["children"], after["input"]
    );
    Ok(())
}

fn main() -> Result<()> {
    service()?;
    panel()
}
