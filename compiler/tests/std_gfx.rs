use faux::{SourceFile, build, run::Session};
use std::path::Path;

fn load_std(name: &str) -> SourceFile {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../std").join(name);
    let text = std::fs::read_to_string(&path).expect("read std file");
    SourceFile { path: format!("std/{name}"), text, is_mod: false }
}

#[test]
fn std_gfx_and_input_with_view_mod_patch() {
    let host_sim = SourceFile {
        path: "game/world.fx".into(),
        text: r#"
module demo.world : sim
use std.input.*

resource state { x: fix, jumps: i32, vw: i32, vh: i32 }
phase input

system handle in input {
    for ev in inputs(InputEvent) {
        match ev {
            InputEvent.Key(k, down) => {
                if k == "Space" and down { world.state.jumps += 1 }
            }
            InputEvent.Tick(dt) => { world.state.x += dt }
            InputEvent.Resize(w, h) => {
                world.state.vw = w
                world.state.vh = h
            }
            _ => {}
        }
    }
}
"#
        .into(),
        is_mod: false,
    };

    let host_view = SourceFile {
        path: "game/view.fx".into(),
        text: r#"
module demo.view : view
use demo.world.*
use std.gfx.*

fn sky_color() -> Color {
    Color.rgb(0.4, 0.7, 1.0)
}

system draw_scene in render {
    clear(sky_color())
    camera(0.0, 2.0, 5.0, 0.0, 0.0)
    light(0.5, 1.0, 0.3)
    draw_box(f32(world.state.x), 0.5, 0.0, 1.0, 1.0, 1.0, Color.rgb(0.3, 0.8, 0.3))
}

system draw_hud in hud {
    draw_rect_2d(10.0, 10.0, 100.0, 12.0, Color.rgba(1.0, 1.0, 1.0, 0.8))
    draw_rect_2d(20.0, 30.0, 64.0, 16.0, Color.rgb(1.0, 1.0, 1.0), 3, 0.25, 0.5, 0.75, 1.0)
}
"#
        .into(),
        is_mod: false,
    };

    let view_mod = SourceFile {
        path: "mods/sunset.fx".into(),
        text: r#"
module mod_sunset : view
use std.gfx.*
use demo.view.sky_color

patch warm_sky on sky_color {
    around() -> Color {
        Color.mix(next(), Color.rgb(1.0, 0.45, 0.2), ratio: 0.5)
    }
}

system post_fx in hud {
    set_post_shader("warm", "// wgsl stub")
}
"#
        .into(),
        is_mod: true,
    };

    let sources = vec![
        load_std("core.fx"),
        load_std("shell.fx"),
        load_std("input.fx"),
        load_std("gfx.fx"),
        host_sim,
        host_view,
        view_mod,
    ];
    let built = build(&sources).expect("std.gfx + std.input + view mod should compile");
    let mut session = Session::new(built.code).expect("session init");

    let key_input = session
        .input("InputEvent", r#"{"Key":["Space",true]}"#)
        .expect("decode Key");
    let resize_input = session
        .input("InputEvent", r#"{"Resize":[1280,720]}"#)
        .expect("decode Resize");
    let tick_input = session
        .input("InputEvent", r#"{"Tick":[0.5]}"#)
        .expect("decode Tick");
    assert!(session.step(vec![key_input, resize_input, tick_input]));
    assert!(session.view_errors.is_empty(), "view errors: {:?}", session.view_errors);

    let state_json = session.value_json(session.resource("state").expect("state resource"));
    assert!(state_json.contains("\"vw\":1280"), "expected vw=1280 in {state_json}");
    assert!(state_json.contains("\"vh\":720"), "expected vh=720 in {state_json}");

    let calls: Vec<&str> = session.overlay.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(
        calls,
        vec![
            "std.gfx.clear",
            "std.gfx.camera",
            "std.gfx.light",
            "std.gfx.draw_box",
            "std.gfx.draw_rect_2d",
            "std.gfx.draw_rect_2d",
            "std.gfx.set_post_shader",
        ]
    );
    let default_rect = &session.overlay[4];
    assert_eq!(default_rect.args.len(), 10);
    let uv_rect = &session.overlay[5];
    assert_eq!(uv_rect.args.len(), 10);
    assert_eq!(session.value_json(&uv_rect.args[5]), "3");
    assert_eq!(session.value_json(&uv_rect.args[6]), "0.25");
    assert_eq!(session.value_json(&uv_rect.args[7]), "0.5");
    assert_eq!(session.value_json(&uv_rect.args[8]), "0.75");
    assert_eq!(session.value_json(&uv_rect.args[9]), "1");
}
