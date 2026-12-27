use crate::host::{SessionHost, SourceEntry, StepOutcome};
use crate::tier2::EngineBackend::{self, *};
use std::{fs, path::PathBuf};

const BACKENDS: [EngineBackend; 3] = [Interp, Vm, Native];

fn source(text: &str) -> SourceEntry {
    SourceEntry { path: "program.fx".into(), text: text.into(), is_mod: false }
}

fn temp(name: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("faux-{name}-{}", std::process::id()));
    fs::create_dir_all(&path).unwrap();
    path
}

fn step(host: &mut SessionHost) -> Vec<String> {
    match host.step_host_inputs(&[]) {
        StepOutcome::Advanced { new_output, view_errors, .. } => {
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
        let mut host = SessionHost::start_with_backend(vec![source(text)], None, backend, Some(dir.clone())).unwrap();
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
        let mut host = SessionHost::start_with_backend(vec![source(program)], None, backend, Some(dir.clone())).unwrap();
        assert_eq!(step(&mut host), ["1"]);
        assert!(matches!(host.step_host_inputs(&[]), StepOutcome::Faulted(_)));
        assert!(matches!(host.retry(), crate::host::RetryOutcome::StillFaulted(_)));
    }
    fs::remove_dir_all(dir).unwrap();
}
