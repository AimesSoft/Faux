#[path = "../../compiler/tests/support/mod.rs"]
mod support;

use faux::SourceFile;
use faux_exec::{
    abi::{Fields, Layout},
    number::Number,
    reference::{FrameMeter, Session},
};
use faux_pipeline::{LoadOptions, Script, load_modules_with_options};
use serde_json::{Value, json};
use std::collections::BTreeMap;

fn wgpu_load_options() -> LoadOptions {
    let color = Layout::Record(Fields::from_iter(
        ["0", "1", "2", "3"].map(|lane| (lane.into(), "f64".into())),
    ));
    LoadOptions {
        extern_layouts: BTreeMap::from([("wgpu.gfx::Color".into(), color)]),
    }
}

fn color_rgb(args: &[Value]) -> Result<Value, String> {
    let [r, g, b] = args else {
        return Err("Color.rgb 需要 3 个参数".into());
    };
    let narrow = Number::F32;
    let wide = Number::F64;
    Ok(json!({
        "0": wide.float(narrow.read_float(r)),
        "1": wide.float(narrow.read_float(g)),
        "2": wide.float(narrow.read_float(b)),
        "3": wide.float(1.0),
    }))
}

fn color_rgba(args: &[Value]) -> Result<Value, String> {
    let [r, g, b, a] = args else {
        return Err("Color.rgba 需要 4 个参数".into());
    };
    let narrow = Number::F32;
    let wide = Number::F64;
    Ok(json!({
        "0": wide.float(narrow.read_float(r)),
        "1": wide.float(narrow.read_float(g)),
        "2": wide.float(narrow.read_float(b)),
        "3": wide.float(narrow.read_float(a)),
    }))
}

fn color_mix(args: &[Value]) -> Result<Value, String> {
    let [first, second, ratio] = args else {
        return Err("Color.mix 需要 3 个参数".into());
    };
    let wide = Number::F64;
    let t = Number::F32.read_float(ratio);
    let lane = |key: &str| {
        let a = wide.read_float(&first[key]);
        let b = wide.read_float(&second[key]);
        wide.float(a + (b - a) * t)
    };
    Ok(json!({
        "0": lane("0"),
        "1": lane("1"),
        "2": lane("2"),
        "3": lane("3"),
    }))
}

fn register_wgpu_color_externs(session: &mut Session<'_>) {
    session.register_externs([
        ("wgpu.gfx::Color.rgb", color_rgb as faux_exec::reference::ExternFn),
        ("wgpu.gfx::Color.rgba", color_rgba),
        ("wgpu.gfx::Color.mix", color_mix),
    ]);
}

fn base_wgpu_sources() -> Vec<SourceFile> {
    vec![
        support::runner(),
        SourceFile {
            path: "std/core.fox".into(),
            text: include_str!("../../std/core.fox").into(),
            is_mod: false,
        },
        SourceFile {
            path: "std/shell.fox".into(),
            text: support::fixture("std/shell.fox"),
            is_mod: false,
        },
        SourceFile {
            path: "shell/wgpu/api/input.fox".into(),
            text: support::fixture("shell/wgpu/api/input.fox"),
            is_mod: false,
        },
        SourceFile {
            path: "shell/wgpu/api/gfx.fox".into(),
            text: support::fixture("shell/wgpu/api/gfx.fox"),
            is_mod: false,
        },
    ]
}

#[test]
fn wgpu_extern_calls_defaults_and_patch_around_end_to_end() {
    let mut sources = base_wgpu_sources();
    sources.push(SourceFile {
        path: "demo/sim.fox".into(),
        is_mod: false,
        text: r#"module demo.sim : sim; use std.game.*
phase update
struct BoxStateState {
    yaw: fix
}; var box_state: BoxStateState = default
system spin in update {
    box_state.yaw += 0.25
}
"#
        .into(),
    });
    sources.push(SourceFile {
        path: "demo/view.fox".into(),
        is_mod: false,
        text: r#"module demo.view : view; use std.game.*
use demo.sim.*
use wgpu.gfx.*

fn base_tint() -> Color {
    Color.rgba(0.2, 0.4, 0.6, 0.8)
}

system draw_scene in render {
    let c = base_tint()
    draw_box_rotated(
        1.0,
        2.0,
        3.0,
        0.5,
        0.5,
        0.5,
        0.0,
        f32(box_state.yaw),
        0.0,
        c,
        face_mask: 21,
    )
}
"#
        .into(),
    });
    sources.push(SourceFile {
        path: "demo/mods/tint.fox".into(),
        is_mod: true,
        text: r#"module mod_tint : view
use wgpu.gfx.*
use demo.view.base_tint

patch warm_tint on base_tint {
    around() -> Color {
        Color.mix(next(), Color.rgb(1.0, 0.5, 0.0), ratio: 0.5)
    }
}

patch lift_rotated on wgpu.gfx.draw_box_rotated {
    around(x, y, z, sx, sy, sz, rx, ry, rz, color, tex_top, tex_side, tex_bottom, face_mask) {
        next(x, y + 10.0, z, sx, sy, sz, rx, ry, rz, color, tex_top, tex_side, tex_bottom, face_mask)
    }
}
"#
        .into(),
    });

    let hosts = sources.iter().filter(|s| !s.is_mod).count();
    let artifacts = faux::emit_artifacts(&sources).unwrap();
    let script: Script = serde_json::from_value(json!({"frames": 1})).unwrap();
    let loaded =
        load_modules_with_options(artifacts, hosts, &script, None, &wgpu_load_options()).unwrap();
    faux_exec::check::check(&loaded.program).unwrap();

    assert_eq!(loaded.systems(), &["demo.sim::spin".to_string()]);
    assert_eq!(loaded.views(), &["demo.view::draw_scene".to_string()]);
    assert_eq!(loaded.mods(), vec!["mod_tint".to_string()]);

    let mut session = Session::new(&loaded.program).unwrap();
    register_wgpu_color_externs(&mut session);
    let meter = || FrameMeter {
        budget: script.budget,
        fuel: script.fuel,
    };
    let segments = session.step(loaded.systems(), vec![], meter()).unwrap().unwrap();
    let mut view = session.clone();
    view.frame -= 1;
    for (idx, id) in loaded.views().iter().enumerate() {
        view.root(id, segments + idx as u64, true, meter())
            .unwrap()
            .unwrap();
    }

    assert_eq!(view.host_requests.len(), 1);
    let req = &view.host_requests[0];
    assert_eq!(req.call, "wgpu.gfx::draw_box_rotated");
    assert_eq!(req.args.len(), 14);
    let f32_val = |v: &Value| Number::F32.read_float(v);
    assert!((f32_val(&req.args[0]) - 1.0).abs() < 1e-6);
    // 被 patch around(draw_box_rotated) 抬高了 10.0
    assert!((f32_val(&req.args[1]) - 12.0).abs() < 1e-6);
    assert!((f32_val(&req.args[2]) - 3.0).abs() < 1e-6);
    assert!((f32_val(&req.args[7]) - 0.25).abs() < 1e-6);
    // Color.mix(rgba(0.2,0.4,0.6,0.8), rgb(1.0,0.5,0.0), 0.5) => (0.6, 0.45, 0.3, 0.9)
    let color = &req.args[9];
    assert!((Number::F64.read_float(&color["0"]) - 0.6).abs() < 1e-5);
    assert!((Number::F64.read_float(&color["1"]) - 0.45).abs() < 1e-5);
    assert!((Number::F64.read_float(&color["2"]) - 0.3).abs() < 1e-5);
    assert!((Number::F64.read_float(&color["3"]) - 0.9).abs() < 1e-5);
    // 默认参数与命名参数展开：tex_top=-1, tex_side=-1, tex_bottom=-1, face_mask=21
    assert_eq!(req.args[10], json!(-1));
    assert_eq!(req.args[11], json!(-1));
    assert_eq!(req.args[12], json!(-1));
    assert_eq!(req.args[13], json!(21));
}

fn broken_patch() -> SourceFile {
    SourceFile {
        path: "fault/bad_mod.fox".into(),
        is_mod: true,
        text: r#"module mod_bad : sim
patch zero_div on fault.world.compute {
    around(d) -> i32 {
        let _ = d
        10 / 0
    }
}
"#
        .into(),
    }
}

fn check_fault_source(
    loaded: &faux_pipeline::Loaded,
    fault: &faux_exec::reference::ExecutionFault,
) {
    let info = loaded.resolve_fault_info(fault);
    assert_eq!(info.kind, "DivideZero");
    assert_eq!(info.frame, 0);
    assert_eq!(info.module, "mod_bad");
    assert_eq!(info.function, "zero_div");
    assert_eq!(info.file.as_deref(), Some("fault/bad_mod.fox"));
    assert_eq!(info.line, Some(5));
    assert!(info.col.is_some());
    assert!(info.is_mod);
}

#[test]
fn ordinary_call_recovers_fault_info_without_wgpu_or_a_schedule() {
    let files = [
        SourceFile {
            path: "fault/world.fox".into(),
            is_mod: false,
            text: "module fault.world : sim
            fn compute(d:i32)->i32 { 10 / d }
            fn read()->i32 { compute(1) }"
                .into(),
        },
        broken_patch(),
    ];
    let loaded = faux_pipeline::load_program(
        faux::emit_artifacts(&files).unwrap(),
        1,
        Default::default(),
        None,
        &Default::default(),
    )
    .unwrap();
    assert!(loaded.systems().is_empty());
    assert!(loaded.views().is_empty());
    let mut session = Session::new(&loaded.program).unwrap();
    let fault = session
        .root(
            "fault.world::read",
            0,
            false,
            FrameMeter {
                budget: 500,
                fuel: 500,
            },
        )
        .unwrap()
        .unwrap_err();
    check_fault_source(&loaded, &fault);
}

#[test]
fn resolve_fault_info_recovers_source_location_and_mod_flag() {
    let mut sources = base_wgpu_sources();
    sources.push(SourceFile {
        path: "fault/world.fox".into(),
        is_mod: false,
        text: r#"module fault.world : sim; use std.game.*
phase update
struct AccState { v: i32 }; var acc: AccState = default
fn compute(d: i32) -> i32 {
    10 / d
}
system tick in update {
    acc.v = compute(1)
}
"#
        .into(),
    });
    sources.push(broken_patch());
    let hosts = sources.iter().filter(|s| !s.is_mod).count();
    let artifacts = faux::emit_artifacts(&sources).unwrap();
    let script: Script = serde_json::from_value(json!({"frames": 1})).unwrap();
    let loaded =
        load_modules_with_options(artifacts, hosts, &script, None, &wgpu_load_options()).unwrap();
    let mut session = Session::new(&loaded.program).unwrap();
    let fault = session
        .step(
            loaded.systems(),
            vec![],
            FrameMeter {
                budget: script.budget,
                fuel: script.fuel,
            },
        )
        .unwrap()
        .unwrap_err();
    check_fault_source(&loaded, &fault);
}

#[test]
fn voxel_example_and_sunset_mod_compile_load_and_render_requests() {
    let mut sources = base_wgpu_sources();
    sources.push(SourceFile {
        path: "shell/wgpu/examples/voxel/world.fox".into(),
        text: support::fixture("shell/wgpu/examples/voxel/world.fox"),
        is_mod: false,
    });
    sources.push(SourceFile {
        path: "shell/wgpu/examples/voxel/view.fox".into(),
        text: support::fixture("shell/wgpu/examples/voxel/view.fox"),
        is_mod: false,
    });
    sources.push(SourceFile {
        path: "shell/wgpu/examples/voxel/mods/sunset_retro.fox".into(),
        text: support::fixture("shell/wgpu/examples/voxel/mods/sunset_retro.fox"),
        is_mod: true,
    });

    let hosts = sources.iter().filter(|s| !s.is_mod).count();
    let artifacts = faux::emit_artifacts(&sources).unwrap();
    let script: Script = serde_json::from_value(json!({"frames": 1})).unwrap();
    let loaded =
        load_modules_with_options(artifacts, hosts, &script, None, &wgpu_load_options()).unwrap();
    faux_exec::check::check(&loaded.program).unwrap();

    assert_eq!(
        loaded.systems(),
        &[
            "voxel.world::handle_input".to_string(),
            "voxel.world::orbit_crystal".to_string(),
        ]
    );
    assert_eq!(loaded.mods(), vec!["mod_sunset_retro".to_string()]);
    assert!(loaded.views().contains(&"voxel.view::render_world".to_string()));
    assert!(loaded.views().contains(&"voxel.view::render_hud".to_string()));
    assert!(loaded.views().contains(&"mod_sunset_retro::extra_beacons".to_string()));
    assert!(loaded.views().contains(&"mod_sunset_retro::sunset_post_fx".to_string()));

    let mut session = Session::new(&loaded.program).unwrap();
    register_wgpu_color_externs(&mut session);
    let meter = || FrameMeter {
        budget: script.budget,
        fuel: script.fuel,
    };
    session.root("voxel.world::setup", 0, false, meter()).unwrap().unwrap();
    let segments = session.step(loaded.systems(), vec![], meter()).unwrap().unwrap();
    let mut view = session.clone();
    view.frame -= 1;
    for (idx, id) in loaded.views().iter().enumerate() {
        view.root(id, segments + idx as u64, true, meter())
            .unwrap()
            .unwrap();
    }
    assert!(view.host_requests.iter().any(|r| r.call == "wgpu.gfx::clear"));
    assert!(view.host_requests.iter().any(|r| r.call == "wgpu.gfx::camera"));
    assert!(view.host_requests.iter().any(|r| r.call == "wgpu.gfx::light"));
    assert!(
        view.host_requests
            .iter()
            .filter(|r| r.call == "wgpu.gfx::draw_box")
            .all(|r| r.args.len() == 11)
    );
    assert!(
        view.host_requests
            .iter()
            .any(|r| r.call == "wgpu.gfx::draw_rect_2d" && r.args.len() == 10)
    );
    assert!(
        view.host_requests
            .iter()
            .any(|r| r.call == "wgpu.gfx::set_post_shader" && r.args.len() == 2)
    );
}
