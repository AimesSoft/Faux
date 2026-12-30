use crate::host::{SessionHost, SourceEntry, StepOutcome};
use crate::tier2::EngineBackend::{self, *};
use std::{fs, path::PathBuf};

const BACKENDS: [EngineBackend; 3] = [Interp, Vm, Native];

fn source(text: &str) -> SourceEntry {
    SourceEntry {
        path: "program.fox".into(),
        text: text.into(),
        is_mod: false,
    }
}

fn temp(name: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("faux-{name}-{}", std::process::id()));
    fs::create_dir_all(&path).unwrap();
    path
}

fn step(host: &mut SessionHost) -> Vec<String> {
    match host.step_host_inputs(&[]) {
        StepOutcome::Advanced {
            new_output,
            view_errors,
            ..
        } => {
            assert!(view_errors.is_empty(), "{view_errors:?}");
            new_output
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn transient_roots_reset_only_on_load() {
    let program = r#"
module test.recovery : sim
use std.game.*
use std.shell.*
phase update
transient var held: bool = false
transient var mark: i32 = 13
var steps: i32 = 0
system tick in update {
    print(format(held) + " " + format(mark) + " " + format(steps))
    held = true
    mark += 1
    steps += 1
    let slot = SaveSlot.custom("explicit")
    with t = save_ticket(slot) { write_save(move t, slot, snapshot()) }
}
"#;
    let dir = temp("transient");
    let start = |backend, text: &str| {
        let mut host =
            SessionHost::start_with_backend(vec![source(text)], None, backend, Some(dir.clone()))
                .unwrap();
        host.set_save_dir(Some(dir.clone()));
        host
    };
    let mut old = start(Interp, &program.replace("transient ", ""));
    step(&mut old);
    old.save_slot("old").unwrap();
    for backend in BACKENDS {
        let mut host = start(backend, program);
        assert_eq!(step(&mut host), ["false 13 0"]);
        let path = host.save_slot(&backend.to_string()).unwrap();
        assert!(!fs::read_to_string(&path).unwrap().contains(".held"));
        assert_eq!(step(&mut host), ["true 14 1"]);
        host.load_save("explicit").unwrap();
        assert_eq!(step(&mut host), ["false 13 2"]);
        host.load_save("old").unwrap();
        assert_eq!(step(&mut host), ["false 13 1"]);
    }
    for backend in BACKENDS {
        let mut host = start(backend, program);
        for writer in BACKENDS {
            host.load_save(&writer.to_string()).unwrap();
            assert_eq!(step(&mut host), ["false 13 1"]);
        }
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn transient_rollback_precedes_retry() {
    let program = r#"
module test.retry : sim
use std.game.*
phase update
transient var count: i32 = 0
system tick in update {
    count += 1
    if count == 2 { print(format(10 / (count - 2))) }
    print(format(count))
}
"#;
    let dir = temp("rollback");
    for backend in BACKENDS {
        let mut host = SessionHost::start_with_backend(
            vec![source(program)],
            None,
            backend,
            Some(dir.clone()),
        )
        .unwrap();
        assert_eq!(step(&mut host), ["1"]);
        assert!(matches!(
            host.step_host_inputs(&[]),
            StepOutcome::Faulted(_)
        ));
        assert!(matches!(
            host.retry(),
            crate::host::RetryOutcome::StillFaulted(_)
        ));
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn asset_packs_are_ordered_immutable_and_setup_only() {
    let program = r#"
module test.reader : sim
use std.game.*
use std.assets.*
phase update
var result: Text = ""
fn setup() {
    result = pack_name(0) + ":" + pack_path(0, 0) + ":" + read_text(0, "r.json").text
    result = result + ":" + pack_name(1) + ":" + read_text(1, "r.json").text
    result = result + ":" + format(read_text(1, "missing").status)
    result = result + ":" + format(read_text(1, "../r.json").status)
    result = result + ":" + format(read_text(1, "bad").status)
    result = result + ":" + format(read_bytes(1, "bad").bytes[0])
}
system show in update { print(result + ":" + format(read_text(0, "r.json").status)) }
"#;
    let dir = temp("packs");
    let mut packs = crate::assets::Packs::default();
    for name in ["base", "extra"] {
        let folder = dir.join(name);
        fs::create_dir_all(&folder).unwrap();
        fs::write(
            folder.join("r.json"),
            if name == "base" { "10" } else { "20" },
        )
        .unwrap();
        if name == "base" {
            fs::write(folder.join("a.json"), "[]").unwrap();
        } else {
            fs::write(folder.join("bad"), [255]).unwrap();
        }
        packs.mount(name, &folder).unwrap();
        fs::write(folder.join("r.json"), "999").unwrap();
    }
    assert_ne!(
        packs.manifest().next().unwrap().1,
        packs.manifest().last().unwrap().1
    );
    for backend in BACKENDS {
        let mut host = SessionHost::start_with_packs(
            vec![source(program)],
            Some("test.reader.setup".into()),
            backend,
            Some(dir.clone()),
            packs.clone(),
        )
        .unwrap();
        for _ in 0..2 {
            assert_eq!(step(&mut host), ["base:a.json:10:extra:20:1:2:3:255:4"]);
            host.restart().unwrap();
        }
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(dir.join("extra"), dir.join("base/link")).unwrap();
        assert!(packs.mount("bad", &dir.join("base")).is_err());
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn channels_are_ordered_and_only_send_after_commit() {
    let send = r#"
module test.sender : sim
use std.game.*
use std.channel.*
phase update
system tick in update {
    let enabled = channel_available(2, 7)
    print(format(enabled))
    if enabled {
        with t = channel_ticket(2, 7) { send_message(move t, [1, 2, 255]) }
        with t = channel_ticket(2, 7) { send_message(move t, [3, 4, 5]) }
    }
}
"#;
    let recv = r#"
module test.receiver : sim
use std.game.*
use std.channel.*
phase update
system tick in update {
    for ev in inputs::<ChannelEvent>() {
        if ev.status == 0 {
            print(format(ev.peer) + "/" + format(ev.channel) + "/" + format(ev.sequence) + "/" + format(ev.data[2]))
        }
    }
}
"#;
    let dir = temp("channels");
    for backend in BACKENDS {
        let start = |src: &str| {
            SessionHost::start_with_backend(vec![source(src)], None, backend, Some(dir.clone()))
                .unwrap()
        };
        let mut a = start(send);
        let mut b = start(recv);
        assert_eq!(step(&mut a), ["false"]);
        let (left, right) = crate::channel::Port::pair(1, 2, [7]);
        a.set_port(Some(left)).unwrap();
        b.set_port(Some(right)).unwrap();
        assert_eq!(step(&mut a), ["true"]);
        assert_eq!(step(&mut b), ["1/7/1/255", "1/7/2/5"]);
        assert!(step(&mut b).is_empty());
        let replay = b
            .step_headless_inputs(
                &[],
                &[r#"{"Channel":[1,7,1,0,[1,2,255]]}"#.to_string()],
                &[],
            )
            .unwrap();
        assert!(matches!(replay,StepOutcome::Advanced{new_output,..} if new_output==["1/7/1/255"]));
        let bad = send
            .replace("phase update", "phase update\nvar zero: i32 = 0")
            .replace(
                "    }\n}",
                "        if channel_available(2, 9) { print(format(1 / zero)) }\n    }\n}",
            );
        let mut bad = start(&bad);
        let (left, right) = crate::channel::Port::pair(1, 2, [7, 9]);
        bad.set_port(Some(left)).unwrap();
        b.set_port(Some(right)).unwrap();
        assert!(matches!(bad.step_host_inputs(&[]), StepOutcome::Faulted(_)));
        assert!(step(&mut b).is_empty());
        assert!(matches!(
            bad.retry(),
            crate::host::RetryOutcome::StillFaulted(_)
        ));
        assert!(step(&mut b).is_empty());
        assert!(bad.revoke_channel(9));
        assert!(matches!(
            bad.retry(),
            crate::host::RetryOutcome::Recovered { .. }
        ));
        assert_eq!(step(&mut b), ["1/7/1/255", "1/7/2/5"]);
        assert!(step(&mut b).is_empty());
    }
    fs::remove_dir_all(dir).unwrap();
}
