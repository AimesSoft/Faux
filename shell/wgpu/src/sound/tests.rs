use super::*;
use crate::host::{SessionHost, SourceEntry, StepOutcome};
use crate::protocol::HostInput;
use crate::tier2::EngineBackend;

fn note(pitch: f32, loud: f32, seconds: f32, voice: i32) -> Command {
    Command::Note { pitch, loud, seconds, voice, pan: 0.0, delay: 0.0 }
}

const VOICE_COUNT: i32 = tone::VOICES as i32;

const DRY: Command = Command::Room { size: 0.0, echo: 0.0, damp: 0.0 };

/// 先奏一帧，再空等 `frames` 帧，返回左声道。
fn record(commands: &[Command], frames: usize) -> Vec<f32> {
    let mut recorder = Recorder::default();
    recorder.frame(commands, 0.05);
    for _ in 0..frames {
        recorder.frame(&[], 0.05);
    }
    recorder.samples().iter().step_by(2).copied().collect()
}

fn peak(x: &[f32]) -> f32 {
    x.iter().fold(0.0, |a, x| a.max(x.abs()))
}

/// 某个频率上的幅度，加汉宁窗。
fn at(x: &[f32], hz: f64) -> f64 {
    let step = std::f64::consts::TAU / f64::from(RATE);
    let turn = std::f64::consts::TAU / x.len() as f64;
    let (mut re, mut im) = (0.0, 0.0);
    for (i, x) in x.iter().enumerate() {
        let window = 0.5 - 0.5 * (turn * i as f64).cos();
        let (sin, cos) = (step * hz * i as f64).sin_cos();
        re += f64::from(*x) * window * cos;
        im += f64::from(*x) * window * sin;
    }
    re.hypot(im)
}

#[test]
fn pitched_voices_are_in_tune() {
    for voice in 0..7 {
        for pitch in [110.0f32, 440.0, 1318.5] {
            let x = record(&[DRY, note(pitch, 0.6, 2.0, voice)], 40);
            let x = &x[14_400..62_400];
            let best: i32 = (-40..=40)
                .step_by(4)
                .max_by_key(|c| (at(x, f64::from(pitch) * (f64::from(*c) / 1200.0).exp2()) * 1e6) as i64)
                .unwrap();
            assert!(best.abs() <= 16, "音色 {voice} 在 {pitch} Hz 偏了 {best} 音分");
        }
    }
}

#[test]
fn every_voice_sounds_then_falls_silent_without_offset() {
    for voice in 0..VOICE_COUNT {
        let x = record(&[DRY, note(330.0, 0.7, 0.5, voice)], 300);
        let loud = peak(&x);
        assert!((0.05..0.8).contains(&loud), "音色 {voice} 的峰值 {loud}");
        let mean = x.iter().sum::<f32>() / x.len() as f32;
        assert!(mean.abs() < 1e-4, "音色 {voice} 有直流偏移 {mean}");
        assert_eq!(peak(&x[x.len() - 4800..]), 0.0, "音色 {voice} 没有停下");
    }
}

/// 四阶差分粗略地取出高频，咔嗒声在里面是孤立的尖峰；返回它与峰值之比。
fn sharpness(per_frame: i32) -> f32 {
    let mut recorder = Recorder::default();
    for i in 0..120 {
        let pitch = |k| 110.0 * (1 + (i + k) % 5) as f32;
        let mut commands = vec![DRY];
        commands.extend((0..per_frame).map(|k| note(pitch(k), 0.3, 0.4, 1)));
        recorder.frame(&commands, 0.05);
    }
    let x: Vec<f32> = recorder.samples().iter().step_by(2).copied().collect();
    let sharp = x.windows(5).map(|w| (w[0] - 4.0 * w[1] + 6.0 * w[2] - 4.0 * w[3] + w[4]).abs());
    sharp.fold(0.0, f32::max) / peak(&x)
}

#[test]
fn stealing_a_voice_does_not_click() {
    // 每帧十二个音要不停地挤掉旧音；每帧一个音不会，以它本身的摩擦噪声为准。
    let (calm, crowded) = (sharpness(1), sharpness(12));
    assert!(crowded < 1.2 * calm, "{crowded} / {calm}");
}

#[test]
fn limiter_holds_under_any_load() {
    let mut recorder = Recorder::default();
    for i in 0..60 {
        let mut commands = vec![Command::Room { size: 1.0, echo: 1.0, damp: 0.0 }];
        commands.extend((0..40).map(|k| note(60.0 + 37.0 * k as f32, 1.0, 5.0, (i + k) % VOICE_COUNT)));
        commands.extend((0..16).map(|slot| Command::Drone {
            slot,
            pitch: 80.0 + 30.0 * slot as f32,
            loud: 1.0,
            voice: slot % VOICE_COUNT,
            bright: 1.0,
        }));
        recorder.frame(&commands, 0.05);
    }
    let loud = peak(recorder.samples());
    assert!(loud > 0.5 && loud <= space::CEILING + 1e-4, "{loud}");
}

#[test]
fn the_quietest_note_gives_way() {
    let (mut control, mut synth) = channel(RATE as f32);
    let mut out = vec![0.0; 9600];
    let mut commands = vec![DRY];
    commands.extend((0..NOTES).map(|i| note(200.0 + i as f32, if i == 7 { 0.05 } else { 0.5 }, 9.0, 1)));
    control.frame(&commands);
    synth.render(&mut out);
    assert_eq!(synth.sounding(), NOTES);
    control.frame(&[note(2000.0, 0.5, 9.0, 1)]);
    synth.render(&mut out);
    assert_eq!(synth.sounding(), NOTES);
    let pitches = synth.pitches();
    assert!(!pitches.contains(&207.0) && pitches.contains(&2000.0));
}

#[test]
fn drones_follow_their_targets_and_fade_when_dropped() {
    let drone = |pitch, voice| Command::Drone { slot: 3, pitch, loud: 0.6, voice, bright: 0.5 };
    let mut recorder = Recorder::default();
    for i in 0..80 {
        recorder.frame(&[DRY, drone(if i < 40 { 300.0 } else { 450.0 }, 1)], 0.05);
    }
    for _ in 0..80 {
        recorder.frame(&[], 0.05);
    }
    let x: Vec<f32> = recorder.samples().iter().step_by(2).copied().collect();
    let (early, late) = (&x[48_000..90_000], &x[120_000..180_000]);
    assert!(at(early, 300.0) > 20.0 * at(early, 450.0));
    assert!(at(late, 450.0) > 20.0 * at(late, 300.0));
    assert_eq!(peak(&x[x.len() - 4800..]), 0.0);

    // 控制线程不再送帧时也会淡出。
    let (mut control, mut synth) = channel(RATE as f32);
    let mut out = vec![0.0; RATE as usize];
    control.frame(&[DRY, drone(300.0, 4)]);
    synth.render(&mut out);
    assert!(peak(&out) > 0.01);
    for _ in 0..12 {
        synth.render(&mut out);
    }
    assert_eq!(peak(&out), 0.0);
}

#[test]
fn a_backlog_is_not_replayed_when_the_device_comes_back() {
    let (mut control, mut synth) = channel(RATE as f32);
    for _ in 0..20_000 {
        control.frame(&[DRY, note(440.0, 0.5, 0.1, 0)]);
    }
    let mut out = vec![0.0; 9600];
    // 满了的队列先丢掉旧帧，之后新来的一帧照常发声。
    synth.render(&mut out);
    assert!(synth.sounding() == 0, "{}", synth.sounding());
    control.frame(&[note(440.0, 0.5, 0.1, 0)]);
    synth.render(&mut out);
    assert_eq!(synth.sounding(), 1);
}

#[test]
fn bad_arguments_are_ignored() {
    let x = record(
        &[
            note(f32::NAN, 0.5, 1.0, 0),
            note(440.0, f32::INFINITY, 1.0, 0),
            note(440.0, 0.5, 1.0, 9),
            note(-3.0, 0.5, 1.0, 0),
            Command::Drone { slot: 16, pitch: 440.0, loud: 0.5, voice: 0, bright: 0.5 },
            Command::Master(f32::NAN),
        ],
        4,
    );
    assert_eq!(peak(&x), 0.0);
}

#[test]
fn wav_is_24_bit_stereo_and_as_long_as_the_frames() {
    let mut recorder = Recorder::default();
    for _ in 0..3 {
        recorder.frame(&[note(440.0, 0.5, 0.1, 2)], 1.0 / 60.0);
    }
    let path = std::env::temp_dir().join(format!("faux-sound-{}.wav", std::process::id()));
    recorder.save(&path).unwrap();
    let bytes = std::fs::read(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    assert_eq!((&bytes[..4], &bytes[8..16]), (&b"RIFF"[..], &b"WAVEfmt "[..]));
    assert_eq!(bytes.len(), 44 + 2400 * 6);
}

const PROGRAM: &str = r#"
module demo.tune : view
use std.game.*
use wgpu.gfx.*
use wgpu.sound.*
system play in render {
    note(440.0, 0.5, 0.25, 2)
    note(660.0, 0.25, 0.5, 0, pan: -0.5, delay: 0.125)
    drone(3, 110.0, 0.5, 4)
    room(0.75, damp: 0.25)
    master(0.5)
}
"#;

const WORLD: &str = "module demo.world : sim\nuse std.game.*\nstruct Clock { n: i32 }\nvar clock: Clock = default\nphase tick\nsystem count in tick { clock.n += 1 }\n";

fn host(program: &str, backend: EngineBackend) -> SessionHost {
    let entry = |path: &str, text: &str| SourceEntry { path: path.into(), text: text.into(), is_mod: false };
    let sources = vec![
        entry("api/input.fox", include_str!("../../api/input.fox")),
        entry("api/gfx.fox", include_str!("../../api/gfx.fox")),
        entry("api/sound.fox", include_str!("../../api/sound.fox")),
        entry("world.fox", WORLD),
        entry("tune.fox", program),
    ];
    SessionHost::start_with_backend(sources, None, backend, None).unwrap()
}

#[test]
fn all_engines_send_the_same_commands() {
    let expected = [
        note(440.0, 0.5, 0.25, 2),
        Command::Note { pitch: 660.0, loud: 0.25, seconds: 0.5, voice: 0, pan: -0.5, delay: 0.125 },
        Command::Drone { slot: 3, pitch: 110.0, loud: 0.5, voice: 4, bright: 0.5 },
        Command::Room { size: 0.75, echo: 0.0, damp: 0.25 },
        Command::Master(0.5),
    ];
    for backend in [EngineBackend::Interp, EngineBackend::Vm, EngineBackend::Native] {
        let mut host = host(PROGRAM, backend);
        for _ in 0..2 {
            assert!(matches!(host.step_host_inputs(&[]), StepOutcome::Advanced { .. }));
            assert_eq!(host.collect_sound(), expected, "{backend}");
        }
    }
}

#[test]
fn a_silent_program_never_opens_the_device() {
    let mut host = host("module demo.tune : view\nuse std.game.*\nuse wgpu.gfx.*\nsystem draw in render { clear(Color.rgb(0.0, 0.0, 0.0)) }\n", EngineBackend::Interp);
    let mut speaker = Speaker::default();
    for _ in 0..3 {
        host.step_host_inputs(&[HostInput::Tick(0.05)]);
        assert!(speaker.frame(&host.collect_sound()).is_none());
    }
    assert!(speaker.frame(&[note(440.0, 0.5, 0.1, 0)]).is_some());
}

#[test]
fn sample_cache_playback_and_restore_are_consistent() {
    // click.ogg 是 45 ms 衰减白噪声。三个后端使用相同的解码器和混音器。
    let program = r#"
module demo.click : view
use std.game.*
use wgpu.gfx.*
use wgpu.sound.*
system click in render {
    if not sample_cached("click.ogg") {
        let loaded = load_sample("click.ogg")
    }
    if sample_cached("click.ogg") {
        play_sample("click.ogg", 5, 0.75, 1.5, -1.0)
    }
}
"#;
    let dir = std::env::temp_dir().join(format!("faux-vorbis-{}",std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut expected = None;
    for backend in [EngineBackend::Interp, EngineBackend::Vm, EngineBackend::Native] {
        let mut host = host(program, backend);
        host.set_asset_root(dir.clone());
        host.set_save_dir(Some(dir.clone()));
        let path = dir.join("click.ogg");
        std::fs::write(&path, b"invalid").unwrap();
        assert!(matches!(host.step_host_inputs(&[]), StepOutcome::Advanced { .. }));
        assert!(host.collect_sound().is_empty());
        std::fs::write(&path, include_bytes!("../../tests/click.ogg")).unwrap();
        assert!(matches!(host.step_host_inputs(&[]), StepOutcome::Advanced{view_errors,..} if view_errors.is_empty()));
        let commands = host.collect_sound();
        assert!(matches!(commands.as_slice(), [Command::Play {slot:5,..}]),"{backend}");
        assert!(host.collect_sound().is_empty());
        std::fs::remove_file(&path).unwrap();
        host.step_host_inputs(&[]);
        let again = host.collect_sound();
        let [Command::Play{sample:a,..}] = &commands[..] else { unreachable!() };
        let [Command::Play{sample:b,..}] = &again[..] else { panic!("cache miss") };
        assert!(std::sync::Arc::ptr_eq(a,b));
        let mut recorder = Recorder::default();
        recorder.frame(&commands, 0.10);
        let out = recorder.samples();
        assert!(peak(out)>0.01);
        assert!(out.iter().skip(1).step_by(2).all(|x| x.abs()<1e-5));
        if let Some(first) = &expected {assert_eq!(out,first);} else { expected=Some(out.to_vec()); }
        let mut speaker = Speaker::default();
        let player = speaker.frame(&commands).unwrap();
        let mut live = vec![0.0;out.len()];
        player.render(&mut live, 2);
        assert_eq!(&live[..],out);
        let mut stopped = Recorder::default();
        stopped.frame(&[commands[0].clone(), Command::Stop(5)],0.1);
        assert_eq!(peak(stopped.samples()),0.0);
        host.save_slot("test").unwrap();
        host.step_host_inputs(&[]);
        host.load_save("test").unwrap();
        assert!(host.collect_sound().is_empty());
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn sample_paths_cannot_escape_the_asset_root() {
    let mut bank = Bank::default();
    let root = std::env::temp_dir().join(format!("faux-sample-path-{}", std::process::id()));
    std::fs::create_dir_all(root.join("public")).unwrap();
    std::fs::write(root.join("outside.ogg"), include_bytes!("../../tests/click.ogg")).unwrap();
    bank.set_root(Some(root.join("public")));
    assert!(!bank.load("../outside.ogg"));
    assert!(!bank.load(root.join("outside.ogg").to_str().unwrap()));
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(root.join("outside.ogg"), root.join("public/link.ogg")).unwrap();
        assert!(!bank.load("link.ogg"));
    }
    std::fs::remove_dir_all(root).unwrap();
}
