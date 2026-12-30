//! 独立发布线程校验同一基础镜像。机器码可复用，调用表、状态和闭包不能跨线程借用。
use faux::SourceFile;
use faux_native::delivery::{Executable, Instance, Profile};
use faux_pipeline::release::Release;
use serde_json::json;
use std::{fs, sync::mpsc, thread};

#[test]
fn another_owner_rechecks_the_batch_and_outlives_its_first_session() {
    let dir = std::env::temp_dir().join(format!("faux-shared-reload-{}", std::process::id()));
    let package = dir.join("application");
    let source = Release::compile(&[SourceFile {
        path: "service.fox".into(),
        is_mod: false,
        text: "module ledger : sim\nvar total:i32=0\nfn credit(n:i32)->i32 { total+=n; total }"
            .into(),
    }])
    .unwrap();
    let next=source.edit(&json!([{"add":"module billing : sim\nfn post(n:i32)->i32 { ledger.credit(n)*2 }\nfn checked(n:i32)->i32 { 100/n }"}])).unwrap();
    let base = Executable::build_program(source, Default::default(), &dir, Profile::Jit).unwrap();
    let mut original = Instance::new(base.prepare(next.clone()).unwrap()).unwrap();
    drop(base);
    original.executable().export(&package).unwrap();
    let before = original.watch();
    let emitted = original.executable().report().compiled.clone();
    assert!(emitted.contains("billing::post") && emitted.contains("billing::checked"));
    let call = |app: &mut Instance, n| app.invoke("billing::post", &[json!(n)]).unwrap();
    assert_eq!(call(&mut original, 3), 6);
    let (ready, started) = mpsc::channel();
    let (resume, wait) = mpsc::channel();
    let shared = package.clone();
    let owner = thread::spawn(move || {
        let exe = Executable::load(&shared, Profile::Jit).unwrap();
        let report = exe.report();
        ready
            .send((report.reused_jit.clone(), report.compile_ns))
            .unwrap();
        assert!(report.bytecode.is_empty());
        let mut second = Instance::new(exe).unwrap();
        assert_eq!(call(&mut second, 9), 18);
        wait.recv().unwrap();
        assert_eq!(call(&mut second, 2), 22);
        assert!(second.invoke("billing::checked", &[json!(0)]).is_err());
        let updated = next
            .edit(&json!([{"revise":"billing::checked","body":"{ 100/(n+1) }"}]))
            .unwrap();
        let plan = second
            .prepare_async(updated, Default::default())
            .unwrap()
            .finish()
            .unwrap();
        assert!(plan.report().reused_jit.contains("billing::post"));
        assert_eq!(
            plan.report()
                .compiled
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            ["billing::checked"]
        );
        second.adopt(plan).unwrap();
        assert_eq!(second.invoke("billing::checked", &[json!(0)]).unwrap(), 100);
        assert_eq!(call(&mut second, 1), 24);
    });
    let (reused, compile_ns) = started.recv().unwrap();
    assert_eq!(call(&mut original, 1), 8);
    drop(original);
    let active = before.live_batches();
    resume.send(()).unwrap();
    owner.join().unwrap();
    assert_eq!(reused, emitted);
    assert_eq!(compile_ns, 0);
    assert_eq!(active, 1);
    assert_eq!(before.live_batches(), 0);
    let reopened = Executable::load(&package, Profile::Jit).unwrap();
    assert_eq!(reopened.report().compiled, emitted);
    drop(reopened);
    fs::remove_dir_all(dir).unwrap();
}

// 未领取的准备票据只能保留自己选中的批次。其他实例用过的代码应能独立回收。
#[test]
fn ready_background_plan_keeps_only_the_batches_it_actually_selected() {
    let dir = std::env::temp_dir().join(format!("faux-selected-reload-{}", std::process::id()));
    let src = Release::compile(&[SourceFile {
        path: "stamp.fox".into(),
        is_mod: false,
        text: "module stamp : sim\nfn value()->i32 { 4 }".into(),
    }])
    .unwrap();
    let base =
        Executable::build_program(src.clone(), Default::default(), &dir, Profile::Jit).unwrap();
    let insert = |name: &str, n: i32| {
        src.edit(&json!([{"add":format!("module {name} : sim\nfn score()->i32 {{ stamp.value()+{n} }}")}]))
            .unwrap()
    };
    let selected = insert("kept", 1);
    let a = Instance::new(base.prepare(selected.clone()).unwrap()).unwrap();
    let b = Instance::new(base.prepare(insert("unused", 2)).unwrap()).unwrap();
    let mut online = Instance::new(base).unwrap();
    let watchers = (a.watch(), b.watch());
    let ready = online.prepare_async(selected, Default::default()).unwrap();
    drop((a, b));
    let start = std::time::Instant::now();
    while !ready.is_finished() {
        assert!(start.elapsed().as_secs() < 60);
        thread::sleep(std::time::Duration::from_millis(1));
    }
    assert!(!watchers.0.alive() && !watchers.1.alive());
    assert_eq!(watchers.0.live_batches(), 1);
    assert_eq!(watchers.1.live_batches(), 0);
    let plan = ready.finish().unwrap();
    assert!(plan.report().compiled.is_empty());
    assert!(plan.report().reused_jit.contains("kept::score"));
    online.adopt(plan).unwrap();
    assert_eq!(online.invoke("kept::score", &[]).unwrap(), 5);
    drop(online);
    assert_eq!(watchers.0.live_batches(), 0);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn active_calls_keep_their_own_host_while_the_publishing_thread_unloads() {
    use faux_pipeline::evolution::Error;
    use faux_runtime::Value;
    use std::{
        sync::{
            Arc, Mutex,
            atomic::{AtomicUsize, Ordering},
        },
        time::Duration,
    };
    let dir = std::env::temp_dir().join(format!("faux-call-reload-{}", std::process::id()));
    let package = dir.join("app");
    let base = Release::compile(&[SourceFile {
        path: "account.fox".into(),
        is_mod: false,
        text: "module account : sim\nvar total:i32=0\nfn credit(n:i32)->i32 { total+=n; total }"
            .into(),
    }])
    .unwrap();
    let changes = base
        .edit(&json!([{"add":r#"module worker : sim
        extern fn rate()->i32
        fn post(divisor:i32)->i32 { account.credit(rate()) / divisor }
    "#}]))
        .unwrap();
    let exe = Executable::build_program(base, Default::default(), &dir, Profile::Jit).unwrap();
    let publisher = Instance::new(exe.prepare(changes).unwrap()).unwrap();
    let watch = publisher.watch();
    let compiled = &publisher.executable().report().compiled.clone();
    publisher.executable().export(&package).unwrap();
    let (entered, paused) = mpsc::channel();
    let limit = Duration::from_secs(30);
    thread::scope(|scope| {
        let mut resume = Vec::new();
        for rate in 1..=4u64 {
            let package = &package;
            let entered = entered.clone();
            let (go, wait) = mpsc::channel();
            resume.push(go);
            scope.spawn(move || {
                let loaded = Executable::load(package, Profile::Jit).unwrap();
                assert_eq!(&loaded.report().reused_jit, compiled);
                assert!(loaded.report().compiled.is_empty());
                let mut session = Instance::new(loaded).unwrap();
                let count = Arc::new(AtomicUsize::new(0));
                let callback_count = count.clone();
                let wait = Mutex::new(wait);
                let owner = thread::current().id();
                session.set_extern_handler(Some(Arc::new(move |name, _| {
                    if name != "worker::rate" {
                        return None;
                    }
                    if thread::current().id() != owner {
                        return Some(Err("回调进入了错误的宿主线程".into()));
                    }
                    if callback_count.fetch_add(1, Ordering::SeqCst) == 0 {
                        entered.send(rate).unwrap();
                        wait.lock().unwrap().recv_timeout(limit).unwrap();
                    }
                    Some(Ok(Value::Word(rate)))
                })));
                for i in 1..=32 {
                    assert_eq!(
                        session.invoke("worker::post", &[json!(1)]).unwrap(),
                        rate * i
                    );
                    assert!(matches!(
                        session.work("worker::post", &[json!(0)]),
                        Err(Error::Fault(_))
                    ));
                    assert_eq!(session.snapshot().resources["account::total"], rate * i);
                }
                assert_eq!(count.load(Ordering::SeqCst), 64);
            });
        }
        drop(entered);
        let mut rates: Vec<_> = (0..4)
            .map(|_| paused.recv_timeout(limit).unwrap())
            .collect();
        rates.sort();
        assert_eq!(rates, [1, 2, 3, 4]);
        drop(publisher);
        assert!(!watch.alive());
        assert_eq!(watch.live_batches(), 1);
        for go in resume {
            go.send(()).unwrap();
        }
    });
    assert_eq!(watch.live_batches(), 0);
    fs::remove_dir_all(dir).unwrap();
}
