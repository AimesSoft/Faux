// 流场热图：在场景上叠一层流速热图，并加一个面板。
// 整个模组在表现域。这里的 world 是已提交的模拟快照，只读；它出错只丢掉自己的输出。
module flowmap : view
use tidegarden.model.*
use tidegarden.render.*

fn heat_color(speed: f32) -> Color {
    let deep_blue = Color.rgb(0.05, 0.12, 0.35)
    let amber = Color.rgb(1.0, 0.75, 0.2)
    Color.mix(deep_blue, amber, ratio: clamp(speed * 3.0, 0.0, 1.0))
}

system heat_layer in overlay {
    for i in 0..cell_count {
        let flow = world.flow_field.flows[i]
        let speed = f32(abs(flow.dx) + abs(flow.dy))
        fill_cell("流速", i, heat_color(speed))
    }
}

system flow_panel in overlay {
    panel_text("潮流", "相位 " + format(world.tide.phase, digits: 2))
    panel_text("潮流", "风暴 " + format(world.storm.level))
}
