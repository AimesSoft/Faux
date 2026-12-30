//! 两个示例的发布物和长连接由参考执行器及两种原生配置共用。
use faux::SourceFile;
use faux_pipeline::release::Release;
use serde_json::{Value, json};
use std::io::Write;
use std::sync::Arc;

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

macro_rules! source {
    ($name:literal) => {
        ($name, include_str!(concat!($name, ".fox")))
    };
}

// 每个作者只拿到上一次发布的包和自己的新模块。
fn build(files: [(&str, &str); 3]) -> Result<(Release, SourceFile, SourceFile)> {
    let [base, first, second] = files.map(|(name, text)| SourceFile {
        path: format!("{name}.fox"),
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

struct Stamp {
    generation: u64,
    request: u64,
}

struct Frame {
    stamp: Arc<Stamp>,
    view: Value,
}

struct Click {
    stamp: Arc<Stamp>,
    target: i64,
}

impl Frame {
    // 直接用画面中的行作为命中表。点击产生时就确定目标，不在投递时重查行号。
    fn hit(&self, row: usize) -> Option<Click> {
        Some(Click {
            stamp: self.stamp.clone(),
            target: self.view["children"].get(row)?.get("id")?.as_i64()?,
        })
    }
}

// 一个显示绑定一个实例。重新挂载时即使代次和序号相同，旧画面也不属于新的绘制请求。
struct Display<'a, P> {
    ui: &'a mut P,
    requested: Option<Arc<Stamp>>,
    visible: Option<Frame>,
}

impl<'a, P: Panel> Display<'a, P> {
    fn new(ui: &'a mut P) -> Self {
        Self {
            ui,
            requested: None,
            visible: None,
        }
    }

    fn rebuild(&mut self) -> Result<Frame> {
        let generation = self.ui.generation();
        let previous = self.requested.as_ref().map_or(0, |stamp| stamp.request);
        let stamp = Arc::new(Stamp {
            generation,
            request: previous.checked_add(1).ok_or("重建序号耗尽")?,
        });
        // 即使重建或绘制失败，当前显示的旧画面也暂停接收输入。
        self.requested = Some(stamp.clone());
        self.ui.invoke("panel::rebuild", &[json!(generation)])?;
        let view = self.ui.state();
        assert_eq!(view["generation"], generation);
        Ok(Frame { stamp, view })
    }

    fn current(&self, stamp: &Arc<Stamp>) -> bool {
        stamp.generation == self.ui.generation()
            && self
                .requested
                .as_ref()
                .is_some_and(|latest| Arc::ptr_eq(latest, stamp))
    }

    fn present(&mut self, frame: Frame) -> bool {
        if !self.current(&frame.stamp) {
            return false;
        }
        self.visible = Some(frame);
        true
    }

    fn shown(&self) -> &Frame {
        self.visible.as_ref().expect("尚未呈现首个画面")
    }

    fn deliver(&mut self, click: &Click) -> Result<bool> {
        if !self.current(&click.stamp)
            || self
                .visible
                .as_ref()
                .is_none_or(|frame| !Arc::ptr_eq(&frame.stamp, &click.stamp))
        {
            return Ok(false);
        }
        let accepted = self.ui.invoke(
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
    // 卸下旧显示后，其点击和随后交付的画面都不能进入新显示。
    let (detached_click, detached_frame) = {
        let mut detached = Display::new(ui);
        let first = detached.rebuild()?;
        assert!(detached.present(first));
        (detached.shown().hit(1).unwrap(), detached.rebuild()?)
    };
    let mut display = Display::new(ui);
    let initial = display.rebuild()?;
    assert_eq!(initial.stamp.request, detached_click.stamp.request);
    assert!(display.present(initial));
    assert!(!display.deliver(&detached_click)?);
    assert_eq!(display.ui.state()["selected"], 0);
    assert!(display.deliver(&display.shown().hit(0).unwrap())?);
    display.ui.invoke("panel::edit", &[json!("typed")])?;
    display.ui.invoke("panel::drag", &[json!(20)])?;
    let edited = display.rebuild()?;
    assert_eq!(edited.stamp.request, detached_frame.stamp.request);
    assert!(display.present(edited));
    assert!(!display.present(detached_frame));
    assert_eq!(display.shown().view["input"], "typed");
    let old = display.shown().hit(1).unwrap();
    assert_eq!(old.target, 20);

    // 程序已换版，旧画面仍在显示，此时 panel 自己还没有收到新代次。
    display.ui.install(inspector)?;
    assert_eq!(
        (display.ui.generation(), display.shown().stamp.generation),
        (1, 0)
    );
    assert!(!display.deliver(&old)?);
    let slow = display.rebuild()?;
    assert_eq!(slow.view["children"][2]["id"], 30);
    display.ui.install(compact)?;
    let fast = display.rebuild()?;
    assert!(!display.deliver(&fast.hit(1).unwrap())?);
    assert!(display.present(fast));
    assert!(!display.present(slow));
    assert_eq!(display.shown().stamp.generation, 2);
    assert_eq!(display.shown().view["children"][1]["title"], "Inspector");
    assert_eq!(display.shown().view["input"], "typed");
    assert_eq!(display.shown().view["dragging"], 0);
    assert!(!display.deliver(&old)?);

    // 模拟绘制失败，没有画面交付。原画面仍可见，旧输入暂停，随后可重试。
    let earlier = display.shown().hit(1).unwrap();
    assert_eq!(earlier.target, 30);
    drop(display.rebuild()?);
    assert!(Arc::ptr_eq(&display.shown().stamp, &earlier.stamp));
    assert!(!display.deliver(&earlier)?);

    // 同一代次重建两次。旧点击即使指向仍然存在的组件也要拒绝。
    let slow = display.rebuild()?;
    display.ui.invoke("panel::edit", &[json!("typed!")])?;
    let fast = display.rebuild()?;
    assert!(!display.deliver(&earlier)?);
    assert!(display.present(fast));
    assert!(!display.present(slow));
    assert!(!display.deliver(&earlier)?);
    assert_eq!(display.shown().view["input"], "typed!");
    assert_eq!(display.ui.state()["selected"], 10);
    assert!(display.deliver(&display.shown().hit(1).unwrap())?);
    assert_eq!(display.ui.state()["selected"], 30);
    assert_eq!(display.ui.state()["input"], "typed!");
    println!("第 2 版已呈现，输入 typed!，点击命中 Inspector");
    Ok(())
}
