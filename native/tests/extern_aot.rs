#[path = "../../compiler/tests/support/mod.rs"]
mod support;

use faux::SourceFile;
use faux_exec::{
    abi::{Fields, Layout},
    model::Fault,
    number::Number,
    reference::{Event, ExternFn, FrameMeter, HostRequest as OracleRequest, Session as Oracle},
};
use faux_native::aot::{AotModule, infer_domains};
use faux_pipeline::{LoadOptions, Script, load_modules_with_options};
use faux_runtime::{RuntimeIds, Value as RtValue};
use faux_vm::{ExternHandler, HostRequest};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

fn unique_cache_dir(tag: &str) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let seq = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "faux-native-extern-aot-{tag}-{}-{seq}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn wgpu_load_options() -> LoadOptions {
    let color = Layout::Record(Fields::from_iter(
        ["0", "1", "2", "3"].map(|lane| (lane.into(), "f64".into())),
    ));
    LoadOptions {
        extern_layouts: BTreeMap::from([("wgpu.gfx::Color".into(), color)]),
    }
}

fn base_wgpu_sources() -> Vec<SourceFile> {
    vec![
        support::runner(),
        SourceFile {
            path: "std/core.fx".into(),
            text: include_str!("../../std/core.fx").into(),
            is_mod: false,
        },
        SourceFile {
            path: "std/shell.fx".into(),
            text: include_str!("../../std/shell.fx").into(),
            is_mod: false,
        },
        SourceFile {
            path: "shell/wgpu/api/input.fx".into(),
            text: include_str!("../../shell/wgpu/api/input.fx").into(),
            is_mod: false,
        },
        SourceFile {
            path: "shell/wgpu/api/gfx.fx".into(),
            text: include_str!("../../shell/wgpu/api/gfx.fx").into(),
            is_mod: false,
        },
    ]
}

// --- Oracle (JSON) Color externs ---

fn oracle_color_rgb(args: &[Value]) -> Result<Value, String> {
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

fn oracle_color_rgba(args: &[Value]) -> Result<Value, String> {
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

fn oracle_color_mix(args: &[Value]) -> Result<Value, String> {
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

fn register_oracle_wgpu_externs(session: &mut Oracle<'_>) {
    session.register_externs([
        ("wgpu.gfx::Color.rgb", oracle_color_rgb as ExternFn),
        ("wgpu.gfx::Color.rgba", oracle_color_rgba),
        ("wgpu.gfx::Color.mix", oracle_color_mix),
    ]);
}

// --- Zero-JSON Runtime Value Color extern handler (shared by vm & native AOT) ---

fn make_rt_color_handler(ids: &RuntimeIds) -> ExternHandler {
    let lanes = [
        ids.fields.resolve("0").unwrap(),
        ids.fields.resolve("1").unwrap(),
        ids.fields.resolve("2").unwrap(),
        ids.fields.resolve("3").unwrap(),
    ];
    Arc::new(move |name: &str, args: &[RtValue]| match name {
        "wgpu.gfx::Color.rgb" => Some((|| {
            let [RtValue::Word(r), RtValue::Word(g), RtValue::Word(b)] = args else {
                return Err("Color.rgb 需要 3 个 f32 参数".into());
            };
            let vals = [
                f64::from(f32::from_bits(*r as u32)).to_bits(),
                f64::from(f32::from_bits(*g as u32)).to_bits(),
                f64::from(f32::from_bits(*b as u32)).to_bits(),
                1.0f64.to_bits(),
            ];
            Ok(RtValue::Record(
                lanes
                    .into_iter()
                    .zip(vals)
                    .map(|(id, bits)| (id, RtValue::Word(bits)))
                    .collect(),
            ))
        })()),
        "wgpu.gfx::Color.rgba" => Some((|| {
            let [
                RtValue::Word(r),
                RtValue::Word(g),
                RtValue::Word(b),
                RtValue::Word(a),
            ] = args
            else {
                return Err("Color.rgba 需要 4 个 f32 参数".into());
            };
            let vals = [
                f64::from(f32::from_bits(*r as u32)).to_bits(),
                f64::from(f32::from_bits(*g as u32)).to_bits(),
                f64::from(f32::from_bits(*b as u32)).to_bits(),
                f64::from(f32::from_bits(*a as u32)).to_bits(),
            ];
            Ok(RtValue::Record(
                lanes
                    .into_iter()
                    .zip(vals)
                    .map(|(id, bits)| (id, RtValue::Word(bits)))
                    .collect(),
            ))
        })()),
        "wgpu.gfx::Color.mix" => Some((|| {
            let [
                RtValue::Record(first),
                RtValue::Record(second),
                RtValue::Word(ratio),
            ] = args
            else {
                return Err("Color.mix 需要 (Color, Color, f32)".into());
            };
            let t = f64::from(f32::from_bits(*ratio as u32));
            let mut out = BTreeMap::new();
            for lane in lanes {
                let (RtValue::Word(a), RtValue::Word(b)) = (&first[&lane], &second[&lane]) else {
                    return Err("Color 字段必须是 f64".into());
                };
                let mixed = f64::from_bits(*a) + (f64::from_bits(*b) - f64::from_bits(*a)) * t;
                out.insert(lane, RtValue::Word(mixed.to_bits()));
            }
            Ok(RtValue::Record(out))
        })()),
        _ => None,
    })
}

/// 将强类型 `faux_runtime::Value` 转为与 `exec::reference` 可逐字段比对的规范 JSON 表示。
fn rt_to_oracle_json(value: &RtValue, ids: &RuntimeIds) -> Value {
    match value {
        RtValue::Unit => json!({}),
        RtValue::Word(bits) => {
            // 区分负整数（高 32 位全 1）与无符号/浮点位模式：在 wgpu.gfx 请求中负数为 i32（如 -1），
            // 非负整数和 f32/f64 均为无符号位模式。
            let signed = *bits as i64;
            if signed < 0 && i32::try_from(signed).is_ok() {
                json!(signed as i32)
            } else {
                json!(*bits)
            }
        }
        RtValue::Text(s) => json!(s),
        RtValue::Record(map) => {
            let mut obj = serde_json::Map::new();
            for (id, val) in map {
                let key = ids.fields.identity(*id).unwrap().to_owned();
                obj.insert(key, rt_to_oracle_json(val, ids));
            }
            Value::Object(obj)
        }
        RtValue::Array(items) => {
            Value::Array(items.iter().map(|v| rt_to_oracle_json(v, ids)).collect())
        }
        RtValue::Case(tag, inner) => {
            let key = ids.variants.identity(*tag).unwrap().to_owned();
            json!({ key: rt_to_oracle_json(inner, ids) })
        }
        RtValue::Map(_) | RtValue::Set(_) => unreachable!(),
    }
}

fn requests_to_oracle(reqs: &[HostRequest], ids: &RuntimeIds) -> Vec<OracleRequest> {
    reqs.iter()
        .map(|req| OracleRequest {
            call: req.call.clone(),
            args: req.args.iter().map(|v| rt_to_oracle_json(v, ids)).collect(),
            params: req.params.clone(),
            result: req.result.to_string(),
        })
        .collect()
}

fn fix_bits(value: f64) -> i64 {
    (value * ((1u64 << 32) as f64)).round() as i64
}

fn frame_inputs(frame: usize) -> Vec<Event> {
    let layout = "wgpu.input::InputEvent".to_owned();
    let mut events = Vec::new();
    match frame {
        0 => {
            events.push(Event {
                layout: layout.clone(),
                value: json!({"Key": {"0": "KeyW", "1": true}}),
            });
            events.push(Event {
                layout: layout.clone(),
                value: json!({"Tick": fix_bits(1.0 / 60.0)}),
            });
        }
        1 => {
            events.push(Event {
                layout: layout.clone(),
                value: json!({"PointerDelta": {"0": fix_bits(0.12), "1": fix_bits(-0.04)}}),
            });
            events.push(Event {
                layout: layout.clone(),
                value: json!({"Wheel": 1}),
            });
            events.push(Event {
                layout: layout.clone(),
                value: json!({"Tick": fix_bits(1.0 / 60.0)}),
            });
        }
        2 => {
            events.push(Event {
                layout: layout.clone(),
                value: json!({"Key": {"0": "KeyW", "1": false}}),
            });
            events.push(Event {
                layout: layout.clone(),
                value: json!({"Key": {"0": "Space", "1": true}}),
            });
            events.push(Event {
                layout: layout.clone(),
                value: json!({"Tick": fix_bits(1.0 / 60.0)}),
            });
        }
        _ => {
            events.push(Event {
                layout,
                value: json!({"Tick": fix_bits(1.0 / 60.0)}),
            });
        }
    }
    events
}

#[test]
fn voxel_example_and_sunset_mod_frame_by_frame_consistency() {
    let mut base_sources = base_wgpu_sources();
    base_sources.push(SourceFile {
        path: "shell/wgpu/examples/voxel/world.fx".into(),
        text: include_str!("../../shell/wgpu/examples/voxel/world.fx").into(),
        is_mod: false,
    });
    base_sources.push(SourceFile {
        path: "shell/wgpu/examples/voxel/view.fx".into(),
        text: include_str!("../../shell/wgpu/examples/voxel/view.fx").into(),
        is_mod: false,
    });
    let hosts = base_sources.len();

    let mut modded_sources = base_sources.clone();
    modded_sources.push(SourceFile {
        path: "shell/wgpu/examples/voxel/mods/sunset_retro.fx".into(),
        text: include_str!("../../shell/wgpu/examples/voxel/mods/sunset_retro.fx").into(),
        is_mod: true,
    });

    let script: Script = serde_json::from_value(json!({"frames": 4})).unwrap();
    let options = wgpu_load_options();

    let base_artifacts = faux::emit_artifacts(&base_sources).unwrap();
    let baseline =
        load_modules_with_options(base_artifacts, hosts, &script, None, &options).unwrap();

    let modded_artifacts = faux::emit_artifacts(&modded_sources).unwrap();
    let mut loaded =
        load_modules_with_options(modded_artifacts, hosts, &script, None, &options).unwrap();
    faux_exec::check::check(&loaded.program).unwrap();

    let meter = || FrameMeter {
        budget: script.budget,
        fuel: script.fuel,
    };

    // 3. Native AOT (`AotModule::compile_program`, all-in-one clang -O3 dylib + cache test)
    let cache_dir = unique_cache_dir("voxel");
    let mut all_roots: Vec<String> = loaded
        .systems()
        .iter()
        .chain(loaded.views())
        .cloned()
        .collect();
    all_roots.push("voxel.world::setup".into());
    let aot_full =
        AotModule::compile_program(&loaded.program, &all_roots, loaded.views(), &cache_dir)
            .unwrap();
    assert!(!aot_full.artifact().cache_hit, "首次编译应未命中缓存");
    // 再次编译相同镜像应命中磁盘缓存，无需再次调用 clang
    let aot_full_cached =
        AotModule::compile_program(&loaded.program, &all_roots, loaded.views(), &cache_dir)
            .unwrap();
    assert!(aot_full_cached.artifact().cache_hit, "二次编译应命中磁盘缓存");
    let mut aot_session = aot_full.session(None).unwrap();
    aot_session.set_extern_handler(Some(make_rt_color_handler(aot_session.runtime_ids())));
    aot_session
        .root("voxel.world::setup", meter())
        .unwrap()
        .unwrap();

    // 4. Native Base AOT + Mod VM Shared World (`AotModule::compile_with_mods`)
    let domains = infer_domains(&loaded);
    let (aot_mixed, audit) = AotModule::compile_with_mods(
        &baseline,
        &mut loaded,
        Some("voxel.world::setup"),
        &domains,
        &cache_dir,
    )
    .unwrap();
    assert!(audit.signed > 0, "未被模组改动的本体函数应走 AOT 原生签版");
    assert!(
        audit.checked > 0,
        "被 sunset_retro 改写或新增的模组函数应在共享世界走快速 VM"
    );
    let mut mixed_session = aot_mixed.session(None).unwrap();
    mixed_session.set_extern_handler(Some(make_rt_color_handler(mixed_session.runtime_ids())));
    mixed_session
        .root("voxel.world::setup", meter())
        .unwrap()
        .unwrap();

    // 1. Reference Oracle (`exec::reference`)
    let mut oracle = Oracle::new(&loaded.program).unwrap();
    register_oracle_wgpu_externs(&mut oracle);
    oracle
        .root("voxel.world::setup", 0, false, meter())
        .unwrap()
        .unwrap();

    // 2. Fast VM (`faux_vm::Simulation`)
    let vm_code = faux_vm::compile(&loaded.program).unwrap();
    let mut vm_sim = vm_code.simulation();
    let vm_handler = make_rt_color_handler(vm_sim.runtime_ids());
    vm_sim.set_extern_handler(Some(vm_handler));
    vm_sim
        .root::<true>("voxel.world::setup", meter())
        .unwrap()
        .unwrap();

    // 逐帧比对 4 个执行引擎的 HostRequest 与世界状态！
    for frame in 0..4 {
        let inputs = frame_inputs(frame);

        // Oracle
        let segments = oracle
            .step(loaded.systems(), inputs.clone(), meter())
            .unwrap()
            .unwrap();
        let mut oracle_view = oracle.clone();
        oracle_view.frame -= 1;
        for (idx, id) in loaded.views().iter().enumerate() {
            oracle_view
                .root(id, segments + idx as u64, true, meter())
                .unwrap()
                .unwrap();
        }
        let oracle_reqs = &oracle_view.host_requests;

        // VM
        let vm_segments = vm_sim
            .step::<true>(loaded.systems(), inputs.clone(), meter())
            .unwrap()
            .unwrap();
        assert_eq!(vm_segments, segments);
        let vm_faults = vm_sim
            .present::<true>(loaded.views(), vm_segments, meter())
            .unwrap();
        assert!(vm_faults.is_empty());

        // Native AOT (full)
        let aot_segments = aot_session
            .step(loaded.systems(), inputs.clone(), meter())
            .unwrap()
            .unwrap();
        assert_eq!(aot_segments, segments);
        let aot_faults = aot_session.present(loaded.views(), &inputs, meter).unwrap();
        assert!(aot_faults.is_empty());

        // Native AOT (base cached dylib + sunset_retro mod in VM)
        let mixed_segments = mixed_session
            .step(loaded.systems(), inputs.clone(), meter())
            .unwrap()
            .unwrap();
        assert_eq!(mixed_segments, segments);
        let mixed_faults = mixed_session
            .present(loaded.views(), &inputs, meter)
            .unwrap();
        assert!(mixed_faults.is_empty());

        // 校验关键渲染请求存在（含 sunset_sky 的 Color.mix、draw_box、set_post_shader）
        assert!(
            aot_session
                .host_requests
                .iter()
                .any(|r| r.call == "wgpu.gfx::clear")
        );
        assert!(
            aot_session
                .host_requests
                .iter()
                .any(|r| r.call == "wgpu.gfx::draw_box" && r.args.len() == 11)
        );
        assert!(
            aot_session
                .host_requests
                .iter()
                .any(|r| r.call == "wgpu.gfx::set_post_shader" && r.args.len() == 2)
        );

        // 1) VM vs Native AOT (full) 零 JSON 强类型 HostRequest 逐位完全一致
        assert_eq!(
            aot_session.host_requests, vm_sim.host_requests,
            "第 {frame} 帧：Native AOT 与 VM 的 HostRequest 不一致"
        );
        // 2) VM vs Oracle (JSON) 逐请求、逐参数完全一致
        assert_eq!(
            requests_to_oracle(&vm_sim.host_requests, vm_sim.runtime_ids()),
            *oracle_reqs,
            "第 {frame} 帧：VM 与 exec::reference 的 HostRequest 不一致"
        );
        // 3) Native AOT (full) vs Oracle 逐请求、逐参数完全一致
        assert_eq!(
            requests_to_oracle(&aot_session.host_requests, aot_session.runtime_ids()),
            *oracle_reqs,
            "第 {frame} 帧：Native AOT 与 exec::reference 的 HostRequest 不一致"
        );
        // 4) Native Base AOT + Mod VM vs Oracle 逐请求、逐参数完全一致
        assert_eq!(
            requests_to_oracle(&mixed_session.host_requests, mixed_session.runtime_ids()),
            *oracle_reqs,
            "第 {frame} 帧：Base AOT + Mod VM 混合会话与 exec::reference 的 HostRequest 不一致"
        );

        // 5) 模拟世界状态（资源 & 实体快照）完全一致
        assert_eq!(aot_session.snapshot().resources, vm_sim.resources());
        assert_eq!(aot_session.snapshot().entities, vm_sim.entities());
        assert_eq!(mixed_session.snapshot().resources, vm_sim.resources());
        assert_eq!(mixed_session.snapshot().entities, vm_sim.entities());
    }

    drop(mixed_session);
    drop(aot_session);
    drop(aot_mixed);
    drop(aot_full_cached);
    drop(aot_full);
    let _ = fs::remove_dir_all(cache_dir);
}

#[test]
fn extern_call_14_args_and_host_error_consistency() {
    let mut sources = base_wgpu_sources();
    sources.push(SourceFile {
        path: "demo/sim.fx".into(),
        is_mod: false,
        text: r#"module demo.sim : sim; use std.game.*
phase update
struct StState {
    yaw: fix
}; var st: StState = default
system spin in update {
    st.yaw += 0.25
}
"#
        .into(),
    });
    sources.push(SourceFile {
        path: "demo/view.fx".into(),
        is_mod: false,
        text: r#"module demo.view : view; use std.game.*
use demo.sim.*
use wgpu.gfx.*

fn tint() -> Color {
    Color.rgba(0.2, 0.4, 0.6, 0.8)
}

system draw in render {
    draw_box_rotated(
        1.0,
        2.0,
        3.0,
        0.5,
        0.5,
        0.5,
        0.0,
        f32(st.yaw),
        0.0,
        tint(),
        face_mask: 21,
    )
}
"#
        .into(),
    });
    sources.push(SourceFile {
        path: "demo/mods/tint.fx".into(),
        is_mod: true,
        text: r#"module mod_tint : view
use wgpu.gfx.*
use demo.view.tint

patch warm on tint {
    around() -> Color {
        Color.mix(next(), Color.rgb(1.0, 0.5, 0.0), ratio: 0.5)
    }
}

patch lift on wgpu.gfx.draw_box_rotated {
    around(x, y, z, sx, sy, sz, rx, ry, rz, color, tex_top, tex_side, tex_bottom, face_mask) {
        next(x, y + 10.0, z, sx, sy, sz, rx, ry, rz, color, tex_top, tex_side, tex_bottom, face_mask)
    }
}
"#
        .into(),
    });

    let hosts = sources.iter().filter(|s| !s.is_mod).count();
    let artifacts = faux::emit_artifacts(&sources).unwrap();
    let script: Script = serde_json::from_value(json!({"frames": 2})).unwrap();
    let loaded =
        load_modules_with_options(artifacts, hosts, &script, None, &wgpu_load_options()).unwrap();
    let meter = || FrameMeter {
        budget: script.budget,
        fuel: script.fuel,
    };

    let cache_dir = unique_cache_dir("14args");
    let roots: Vec<String> = loaded
        .systems()
        .iter()
        .chain(loaded.views())
        .cloned()
        .collect();
    let aot =
        AotModule::compile_program(&loaded.program, &roots, loaded.views(), &cache_dir).unwrap();

    // (A) 正常 14 参数（含负数默认参数 -1 与 Color.mix）逐引擎一致
    let mut oracle = Oracle::new(&loaded.program).unwrap();
    register_oracle_wgpu_externs(&mut oracle);
    let vm_code = faux_vm::compile(&loaded.program).unwrap();
    let mut vm_sim = vm_code.simulation();
    vm_sim.set_extern_handler(Some(make_rt_color_handler(vm_sim.runtime_ids())));
    let mut aot_session = aot.session(None).unwrap();
    aot_session.set_extern_handler(Some(make_rt_color_handler(aot_session.runtime_ids())));

    for _ in 0..2 {
        let seg = oracle
            .step(loaded.systems(), vec![], meter())
            .unwrap()
            .unwrap();
        let mut view = oracle.clone();
        view.frame -= 1;
        for (idx, id) in loaded.views().iter().enumerate() {
            view.root(id, seg + idx as u64, true, meter())
                .unwrap()
                .unwrap();
        }
        let vm_seg = vm_sim
            .step::<true>(loaded.systems(), vec![], meter())
            .unwrap()
            .unwrap();
        assert!(
            vm_sim
                .present::<true>(loaded.views(), vm_seg, meter())
                .unwrap()
                .is_empty()
        );
        aot_session
            .step(loaded.systems(), vec![], meter())
            .unwrap()
            .unwrap();
        assert!(
            aot_session
                .present(loaded.views(), &[], meter)
                .unwrap()
                .is_empty()
        );

        assert_eq!(aot_session.host_requests.len(), 1);
        assert_eq!(aot_session.host_requests[0].args.len(), 14);
        assert_eq!(aot_session.host_requests, vm_sim.host_requests);
        assert_eq!(
            requests_to_oracle(&aot_session.host_requests, aot_session.runtime_ids()),
            view.host_requests
        );
    }

    // (B) 未注册有返回值的外部函数（Color.rgba）时，三端均报 Fault::HostError 且位点一致
    let mut oracle_unreg = Oracle::new(&loaded.program).unwrap();
    let seg = oracle_unreg
        .step(loaded.systems(), vec![], meter())
        .unwrap()
        .unwrap();
    let mut oracle_view = oracle_unreg.clone();
    oracle_view.frame -= 1;
    let oracle_fault = oracle_view
        .root(&loaded.views()[0], seg, true, meter())
        .unwrap()
        .unwrap_err();
    assert_eq!(oracle_fault.kind, Fault::HostError);

    let mut vm_unreg = vm_code.simulation();
    let vm_seg = vm_unreg
        .step::<true>(loaded.systems(), vec![], meter())
        .unwrap()
        .unwrap();
    let vm_faults = vm_unreg
        .present::<true>(loaded.views(), vm_seg, meter())
        .unwrap();
    assert_eq!(vm_faults.len(), 1);
    assert_eq!(vm_faults[0].kind, Fault::HostError);
    assert_eq!(vm_faults[0].site, oracle_fault.site);

    let mut aot_unreg = aot.session(None).unwrap();
    aot_unreg
        .step(loaded.systems(), vec![], meter())
        .unwrap()
        .unwrap();
    let aot_faults = aot_unreg.present(loaded.views(), &[], meter).unwrap();
    assert_eq!(aot_faults.len(), 1);
    assert_eq!(aot_faults[0].kind, Fault::HostError);
    assert_eq!(aot_faults[0].site, oracle_fault.site);

    // (C) 回调显式返回 Err(...) 时，三端均报 Fault::HostError
    let err_handler: ExternHandler = Arc::new(|name, _| {
        if name == "wgpu.gfx::Color.rgba" {
            Some(Err("宿主拒绝".into()))
        } else {
            None
        }
    });
    vm_unreg.set_extern_handler(Some(err_handler.clone()));
    aot_unreg.set_extern_handler(Some(err_handler));
    let vm_faults = vm_unreg
        .present::<true>(loaded.views(), vm_seg, meter())
        .unwrap();
    let aot_faults = aot_unreg.present(loaded.views(), &[], meter).unwrap();
    assert_eq!(vm_faults[0].kind, Fault::HostError);
    assert_eq!(aot_faults[0].kind, Fault::HostError);
    assert_eq!(vm_faults[0].site, aot_faults[0].site);

    drop(aot_unreg);
    drop(aot_session);
    drop(aot);
    let _ = fs::remove_dir_all(cache_dir);
}

#[test]
fn view_domain_pure_fn_enters_shared_hosted_and_matches_all_engines() {
    let mut base_sources = base_wgpu_sources();
    base_sources.push(SourceFile {
        path: "vh/sim.fx".into(),
        is_mod: false,
        text: r#"module vh.sim : sim; use std.game.*
phase update
struct StState {
    tick: i32,
    yaw: fix,
    items: [i32],
}; var st: StState = default
system rebuild_visible in update {
    st.tick += 1
    st.yaw += 0.25
    st.items.clear()
    for i in 0..5 {
        st.items.push(i + st.tick)
    }
    let popped = st.items.pop()
    if let v = popped {
        st.items.push(v * 2)
    }
}
"#
        .into(),
    });
    base_sources.push(SourceFile {
        path: "vh/view.fx".into(),
        is_mod: false,
        text: r#"module vh.view : view; use std.game.*
use vh.sim.*
use wgpu.gfx.*

fn calc_height(x: f32, bias: f32) -> f32 {
    let count = f32(st.items.len())
    let first = f32(st.items[0])
    let yaw = f32(st.yaw)
    let raw = abs(x * 0.5 - bias) + (yaw % 1.5) + first * 0.1 + count * 0.05
    clamp(raw, 0.25, 10.0)
}

fn tint() -> Color {
    Color.rgb(0.25, 0.5, 0.75)
}

system draw in render {
    let h = calc_height(f32(st.tick), 0.75)
    draw_box(0.0, h, 0.0, 1.0, h, 1.0, tint())
}

// 同一批数据的二维统计图，与三维图共用模型和可替换配色。
system chart in render after draw {
    for i in 0..st.items.len() {
        draw_rect_2d(f32(i) * 8.0, 0.0, 6.0, f32(st.items[i]), tint())
    }
}
"#
        .into(),
    });
    let hosts = base_sources.len();

    let mut modded_sources = base_sources.clone();
    modded_sources.push(SourceFile {
        path: "vh/mods/warm.fx".into(),
        is_mod: true,
        text: r#"module vh.mod_warm : view
use wgpu.gfx.*
use vh.view.tint

patch warm on tint {
    around() -> Color {
        Color.mix(next(), Color.rgb(1.0, 0.4, 0.2), ratio: 0.5)
    }
}
"#
        .into(),
    });

    let script: Script = serde_json::from_value(json!({"frames": 4})).unwrap();
    let options = wgpu_load_options();
    let base_artifacts = faux::emit_artifacts(&base_sources).unwrap();
    let baseline =
        load_modules_with_options(base_artifacts, hosts, &script, None, &options).unwrap();
    let modded_artifacts = faux::emit_artifacts(&modded_sources).unwrap();
    let mut loaded =
        load_modules_with_options(modded_artifacts, hosts, &script, None, &options).unwrap();
    faux_exec::check::check(&loaded.program).unwrap();

    let meter = || FrameMeter {
        budget: script.budget,
        fuel: script.fuel,
    };

    let cache_dir = unique_cache_dir("view-hosted");
    let all_roots: Vec<String> = loaded
        .systems()
        .iter()
        .chain(loaded.views())
        .cloned()
        .collect();
    let aot_full =
        AotModule::compile_program(&loaded.program, &all_roots, loaded.views(), &cache_dir)
            .unwrap();
    assert!(
        aot_full.hosted_entries().contains(&"vh.view::calc_height"),
        "Domain::View 纯函数 calc_height 应进入 hosted_entries，实际为：{:?}",
        aot_full.hosted_entries()
    );
    assert!(
        aot_full.hosted_entries().contains(&"vh.sim::rebuild_visible"),
        "含数组 clear/push/pop/len 的模拟系统 rebuild_visible 应进入 hosted_entries，实际为：{:?}",
        aot_full.hosted_entries()
    );

    for entry in ["vh.view::draw", "vh.view::chart"] {
        assert!(aot_full.hosted_entries().contains(&entry), "{entry}");
    }
    assert!(aot_full.bytecode_entries().is_empty());

    let domains = infer_domains(&loaded);
    let (aot_mixed, _audit) = AotModule::compile_with_mods(
        &baseline,
        &mut loaded,
        None,
        &domains,
        &cache_dir,
    )
    .unwrap();
    assert!(
        aot_mixed.hosted_entries().contains(&"vh.view::calc_height"),
        "带模组混合会话中未改动的 Domain::View 纯函数 calc_height 也应进入 hosted_entries，实际为：{:?}",
        aot_mixed.hosted_entries()
    );
    assert!(
        aot_mixed.hosted_entries().contains(&"vh.sim::rebuild_visible"),
        "带模组混合会话中未改动的模拟系统 rebuild_visible 也应进入 hosted_entries，实际为：{:?}",
        aot_mixed.hosted_entries()
    );

    let mut oracle = Oracle::new(&loaded.program).unwrap();
    register_oracle_wgpu_externs(&mut oracle);

    let vm_code = faux_vm::compile(&loaded.program).unwrap();
    let mut vm_sim = vm_code.simulation();
    vm_sim.set_extern_handler(Some(make_rt_color_handler(vm_sim.runtime_ids())));

    let mut aot_session = aot_full.session(None).unwrap();
    aot_session.set_extern_handler(Some(make_rt_color_handler(aot_session.runtime_ids())));

    let mut mixed_session = aot_mixed.session(None).unwrap();
    mixed_session.set_extern_handler(Some(make_rt_color_handler(mixed_session.runtime_ids())));

    for frame in 0..4 {
        let seg = oracle
            .step(loaded.systems(), vec![], meter())
            .unwrap()
            .unwrap();
        let mut oracle_view = oracle.clone();
        oracle_view.frame -= 1;
        for (idx, id) in loaded.views().iter().enumerate() {
            oracle_view
                .root(id, seg + idx as u64, true, meter())
                .unwrap()
                .unwrap();
        }

        let vm_seg = vm_sim
            .step::<true>(loaded.systems(), vec![], meter())
            .unwrap()
            .unwrap();
        assert_eq!(vm_seg, seg);
        assert!(vm_sim.present::<true>(loaded.views(), vm_seg, meter()).unwrap().is_empty());

        let aot_seg = aot_session
            .step(loaded.systems(), vec![], meter())
            .unwrap()
            .unwrap();
        assert_eq!(aot_seg, seg);
        assert!(aot_session.present(loaded.views(), &[], meter).unwrap().is_empty());

        let mixed_seg = mixed_session
            .step(loaded.systems(), vec![], meter())
            .unwrap()
            .unwrap();
        assert_eq!(mixed_seg, seg);
        assert!(mixed_session.present(loaded.views(), &[], meter).unwrap().is_empty());

        assert_eq!(aot_session.host_requests.len(), 6);
        assert_eq!(aot_session.host_requests, vm_sim.host_requests, "第 {frame} 帧 AOT vs VM");
        assert_eq!(mixed_session.host_requests, vm_sim.host_requests, "第 {frame} 帧 Mixed vs VM");
        assert_eq!(
            requests_to_oracle(&aot_session.host_requests, aot_session.runtime_ids()),
            oracle_view.host_requests,
            "第 {frame} 帧 AOT vs Oracle"
        );
        assert_eq!(aot_session.snapshot().resources, vm_sim.resources());
        assert_eq!(mixed_session.snapshot().resources, vm_sim.resources());
    }

    drop(mixed_session);
    drop(aot_session);
    drop(aot_mixed);
    drop(aot_full);
    let _ = fs::remove_dir_all(cache_dir);
}

#[test]
fn voxel_render_trees_enter_hosted() {
    let options = wgpu_load_options();
    let script: Script = serde_json::from_value(json!({"frames": 1})).unwrap();

    // examples/voxel (无模组基线)
    let mut voxel_sources = base_wgpu_sources();
    voxel_sources.push(SourceFile {
        path: "examples/voxel/world.fx".into(),
        text: include_str!("../../shell/wgpu/examples/voxel/world.fx").into(),
        is_mod: false,
    });
    voxel_sources.push(SourceFile {
        path: "examples/voxel/view.fx".into(),
        text: include_str!("../../shell/wgpu/examples/voxel/view.fx").into(),
        is_mod: false,
    });
    let voxel_hosts = voxel_sources.len();
    let voxel_loaded = load_modules_with_options(
        faux::emit_artifacts(&voxel_sources).unwrap(),
        voxel_hosts,
        &script,
        None,
        &options,
    )
    .unwrap();
    let mut voxel_roots: Vec<String> = voxel_loaded
        .systems()
        .iter()
        .chain(voxel_loaded.views())
        .cloned()
        .collect();
    voxel_roots.push("voxel.world::setup".into());
    let voxel_cache = unique_cache_dir("voxel-hosted-check");
    let voxel_aot = AotModule::compile_program(
        &voxel_loaded.program,
        &voxel_roots,
        voxel_loaded.views(),
        &voxel_cache,
    )
    .unwrap();
    let voxel_hosted = voxel_aot.hosted_entries();
    eprintln!("voxel hosted_entries ({}): {:?}", voxel_hosted.len(), voxel_hosted);
    assert!(
        voxel_hosted.contains(&"voxel.view::render_world"),
        "voxel.view::render_world 应进入 hosted，实际：{voxel_hosted:?}"
    );
    assert!(
        voxel_hosted.contains(&"voxel.view::render_hud"),
        "voxel.view::render_hud 应进入 hosted，实际：{voxel_hosted:?}"
    );
    drop(voxel_aot);
    let _ = fs::remove_dir_all(voxel_cache);
}

#[test]
fn frame_input_reaches_views_but_not_independent_host_calls() {
    use faux::{code::Value as SourceValue, run::Session};
    let sources = [
        support::runner(),
        SourceFile {
            path: "meter.fx".into(),
            is_mod: false,
            text: "module meter : sim
                use std.game.*
                phase sample
                struct Reading { value: i32 }
                var seen: i32 = 0
                fn total() -> i32 {
                    var n = 0
                    for row in inputs::<Reading>() { n += row.value }
                    n
                }
                fn independent() { seen = total() }
                system capture in sample {
                    seen = total()
                    if seen < 0 { seen = 1 / (seen + 1) }
                }".into(),
        },
        SourceFile {
            path: "panel.fx".into(),
            is_mod: false,
            text: "module panel : view
                use std.game.*
                use meter.*
                extern fn display(n: i32)
                system show in sample { display(total()) }".into(),
        },
    ];
    let script: Script = serde_json::from_value(json!({
        "frames":2, "inputs":[[{"type":"meter.Reading","data":{"value":17}}],[]]
    })).unwrap();
    let mut source = Session::new(faux::build(&sources).unwrap().code, &[]).unwrap();
    let loaded = faux_pipeline::load_modules(faux::emit_artifacts(&sources).unwrap(), sources.len(), &script).unwrap();
    let mut oracle = Oracle::new(&loaded.program).unwrap();
    let meter = || FrameMeter { budget: script.budget, fuel: script.fuel };
    let vm = faux_vm::compile(&loaded.program).unwrap();
    let mut sim = vm.simulation();
    let call = "meter::independent";
    let mut roots = loaded.systems().to_vec();
    roots.extend_from_slice(loaded.views());
    roots.push(call.into());
    let cache = unique_cache_dir("input");
    let module = AotModule::compile_program(&loaded.program, &roots, loaded.views(), &cache).unwrap();
    let mut native = module.session(None).unwrap();

    for (inputs, expected) in loaded.script_inputs(&script).unwrap().into_iter().zip([17, 0]) {
        let raw = inputs.iter().map(|event| source.input(&event.layout, &event.value.to_string()).unwrap()).collect();
        assert!(source.step(raw));
        assert_eq!(source.resource("seen"), Some(&SourceValue::Int(expected)));
        assert_eq!(source.overlay[0].args, [SourceValue::Int(expected)]);
        source.call("meter.independent", vec![]).unwrap();
        assert_eq!(source.resource("seen"), Some(&SourceValue::Int(0)));

        let seg = oracle.step(loaded.systems(), inputs.clone(), meter()).unwrap().unwrap();
        let vs = sim.step::<true>(loaded.systems(), inputs.clone(), meter()).unwrap().unwrap();
        let ns = native.step(loaded.systems(), inputs.clone(), meter()).unwrap().unwrap();
        assert_eq!((vs, ns), (seg, seg));
        assert_eq!(oracle.world.resource_snapshot()["meter::seen"], json!(expected));
        assert_eq!(sim.resources()["meter::seen"], json!(expected));
        assert_eq!(native.snapshot().resources["meter::seen"], json!(expected));

        // 失败的下一帧与同版重新装载都不能替换已提交的输入。
        let bad = vec![Event { layout: "meter::Reading".into(), value: json!({"value":-1}) }];
        assert!(oracle.step(loaded.systems(), bad.clone(), meter()).unwrap().is_err());
        assert!(sim.step::<true>(loaded.systems(), bad.clone(), meter()).unwrap().is_err());
        assert!(native.step(loaded.systems(), bad, meter()).unwrap().is_err());
        sim = sim.switch_code(&vm).unwrap();
        oracle.root(call, 0, false, meter()).unwrap().unwrap();
        sim.root::<true>(call, meter()).unwrap().unwrap();
        native.invoke(call, &[], meter()).unwrap().unwrap();
        let mut view = oracle.clone();
        view.frame -= 1;
        view.root(&loaded.views()[0], seg, true, meter()).unwrap().unwrap();
        assert!(sim.present::<true>(loaded.views(), vs, meter()).unwrap().is_empty());
        assert!(native.present(loaded.views(), &inputs, meter).unwrap().is_empty());
        assert_eq!(view.host_requests[0].args, [json!(expected)]);
        assert_eq!(requests_to_oracle(&native.host_requests, native.runtime_ids()), view.host_requests);
        assert_eq!(
            (oracle.world.resource_snapshot()["meter::seen"].clone(), requests_to_oracle(&sim.host_requests, sim.runtime_ids())),
            (json!(0), view.host_requests)
        );
        assert_eq!(sim.resources()["meter::seen"], 0);
        assert_eq!(native.snapshot().resources["meter::seen"], 0);
    }
    drop(native);
    drop(module);
    fs::remove_dir_all(cache).unwrap();
}

#[test]
fn concurrent_builders_share_one_complete_artifact_in_the_same_cache() {
    let cache = unique_cache_dir("concurrent");
    let barrier = std::sync::Barrier::new(4);
    let results = std::thread::scope(|scope| {
        let workers = (0..4)
            .map(|_| {
                scope.spawn(|| {
                    let base = faux_pipeline::release::Release::compile(&[SourceFile {
                        path: "parallel.fx".into(),
                        text: "module parallel : sim\nfn read(n:i32)->i32 { n+1 }".into(),
                        is_mod: false,
                    }])
                    .unwrap();
                    let loaded = base.load_program(Default::default()).unwrap();
                    let name = "parallel::read";
                    barrier.wait();
                    let app = AotModule::compile_program(
                        &loaded.program,
                        &[name.into()],
                        &[],
                        &cache,
                    )?;
                    let value = app
                        .session(None)?
                        .invoke(name, &[json!(6)], FrameMeter { budget: 500, fuel: 500 })?
                        .unwrap();
                    assert_eq!(value, Some(json!(7)));
                    Ok::<_, String>((app.artifact().cache_hit, app.artifact().path.clone()))
                })
            })
            .collect::<Vec<_>>();
        workers.into_iter().map(|work| work.join().unwrap().unwrap()).collect::<Vec<_>>()
    });
    assert_eq!(results.iter().filter(|(hit, _)| !hit).count(), 1);
    assert!(results.iter().all(|(_, path)| path == &results[0].1));
    assert!(fs::read_dir(&cache).unwrap().all(|item| !item.unwrap().file_type().unwrap().is_dir()));
    fs::remove_dir_all(cache).unwrap();
}
