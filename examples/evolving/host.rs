//! 两个示例的发布物和长连接由参考执行器及两种原生配置共用。
use faux::SourceFile;
use faux_pipeline::release::Release;
use serde_json::{Value, json};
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

pub trait Panel {
    fn generation(&self) -> u64;
    fn state(&self) -> Value;
    fn invoke(&mut self, entry: &str, args: &[Value]) -> Result<Value>;
    fn install(&mut self, edit: SourceFile) -> Result<()>;
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Stamp {
    generation: u64,
    request: u64,
}

struct Frame {
    stamp: Stamp,
    view: Value,
}

#[derive(Clone, Copy)]
struct Click {
    stamp: Stamp,
    target: i64,
}

impl Frame {
    // 直接用画面中的行作为命中表。点击产生时就确定目标，不在投递时重查行号。
    fn hit(&self, row: usize) -> Option<Click> {
        Some(Click {
            stamp: self.stamp,
            target: self.view["children"].get(row)?.get("id")?.as_i64()?,
        })
    }
}

#[derive(Default)]
struct Display {
    requested: u64,
    visible: Option<Frame>,
}

impl Display {
    fn rebuild(&mut self, ui: &mut impl Panel) -> Result<Frame> {
        self.requested = self.requested.checked_add(1).ok_or("重建序号耗尽")?;
        let generation = ui.generation();
        ui.invoke("panel::rebuild", &[json!(generation)])?;
        let view = ui.state();
        assert_eq!(view["generation"], generation);
        Ok(Frame {
            stamp: Stamp {
                generation,
                request: self.requested,
            },
            view,
        })
    }

    fn current(&self, ui: &impl Panel, stamp: Stamp) -> bool {
        stamp.generation == ui.generation() && stamp.request == self.requested
    }

    fn present(&mut self, ui: &impl Panel, frame: Frame) -> bool {
        if !self.current(ui, frame.stamp) {
            return false;
        }
        self.visible = Some(frame);
        true
    }

    fn shown(&self) -> &Frame {
        self.visible.as_ref().expect("尚未呈现首个画面")
    }

    fn deliver(&self, ui: &mut impl Panel, click: Click) -> Result<bool> {
        if !self.current(ui, click.stamp)
            || self.visible.as_ref().map(|frame| frame.stamp) != Some(click.stamp)
        {
            return Ok(false);
        }
        let accepted = ui.invoke(
            "panel::click",
            &[json!(click.stamp.generation), json!(click.target)],
        )?;
        Ok(accepted.as_bool().expect("panel::click 应返回 bool"))
    }
}

/// 用真实实例生成画面，手动安排绘制完成的顺序，无需线程和计时器。
pub fn delayed_panel(
    ui: &mut impl Panel,
    inspector: SourceFile,
    compact: SourceFile,
) -> Result<()> {
    let mut display = Display::default();
    let initial = display.rebuild(ui)?;
    assert!(display.present(ui, initial));
    assert!(display.deliver(ui, display.shown().hit(0).unwrap())?);
    ui.invoke("panel::edit", &[json!("typed")])?;
    ui.invoke("panel::drag", &[json!(20)])?;
    let edited = display.rebuild(ui)?;
    assert!(display.present(ui, edited));
    let old = display.shown().hit(1).unwrap();
    assert_eq!(old.target, 20);

    // 程序已换版，旧画面仍在显示，此时 panel 自己还没有收到新代次。
    ui.install(inspector)?;
    assert_eq!((ui.generation(), display.shown().stamp.generation), (1, 0));
    assert!(!display.deliver(ui, old)?);
    let slow = display.rebuild(ui)?;
    assert_eq!(slow.view["children"][2]["id"], 30);
    ui.install(compact)?;
    let fast = display.rebuild(ui)?;
    assert!(!display.deliver(ui, fast.hit(1).unwrap())?);
    assert!(display.present(ui, fast));
    assert!(!display.present(ui, slow));
    assert_eq!(display.shown().stamp.generation, 2);
    assert_eq!(display.shown().view["children"][1]["title"], "Inspector");
    assert_eq!(display.shown().view["input"], "typed");
    assert_eq!(display.shown().view["dragging"], 0);
    assert!(!display.deliver(ui, old)?);

    // 同一代次重建两次。旧点击即使指向仍然存在的组件也要拒绝。
    let earlier = display.shown().hit(1).unwrap();
    assert_eq!(earlier.target, 30);
    let slow = display.rebuild(ui)?;
    ui.invoke("panel::edit", &[json!("typed!")])?;
    let fast = display.rebuild(ui)?;
    assert!(!display.deliver(ui, earlier)?);
    assert!(display.present(ui, fast));
    assert!(!display.present(ui, slow));
    assert!(!display.deliver(ui, earlier)?);
    assert_eq!(display.shown().view["input"], "typed!");
    assert_eq!(ui.state()["selected"], 10);
    assert!(display.deliver(ui, display.shown().hit(1).unwrap())?);
    assert_eq!(ui.state()["selected"], 30);
    assert_eq!(ui.state()["input"], "typed!");
    println!("第 2 版已呈现，输入 typed!，点击命中 Inspector");
    Ok(())
}
