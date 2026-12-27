use faux_exec::abi::{Fields, Layout};
use faux_pipeline::LoadOptions;

/// 编译本体与装载补丁必须使用相同的颜色记录布局。
pub fn wgpu_load_options() -> LoadOptions {
    let color = Layout::Record(Fields::from_iter(
        ["0", "1", "2", "3"].map(|lane| (lane.into(), "f64".into())),
    ));
    LoadOptions {
        extern_layouts: [
            ("wgpu.gfx::Color".into(), color),
            ("std.channel::ChannelTicket".into(), Layout::Text),
        ].into(),
    }
}
