//! cargo run --manifest-path pipeline/Cargo.toml --example evolve
use faux::SourceFile;
use faux_pipeline::evolution::{Change, Error, Instance, Revision};

fn tick(instance: &mut Instance<'_>) -> Result<(), Error> {
    instance.call("counter::tick")?;
    println!(
        "generation={} count={}",
        instance.generation(),
        instance.value("counter::count").unwrap()
    );
    Ok(())
}

fn main() -> Result<(), Error> {
    let host = SourceFile {
        path: "counter.fox".into(),
        text: "module counter : sim
               var count: i32 = 0
               fn amount() -> i32 { 1 }
               fn tick() { count += amount() }"
            .into(),
        is_mod: false,
    };
    let mut sources = vec![host];
    let initial = Revision::compile(&sources)?;
    let mut instance = Instance::new(&initial)?;
    tick(&mut instance)?;

    sources.push(SourceFile {
        path: "extra.fox".into(),
        text: "module extra : sim
               fn stride() -> i32 { 2 }
               patch use_stride on counter.amount { replace() { stride() } }"
            .into(),
        is_mod: true,
    });
    let first = instance.revision().derive(&Change::compile(&sources)?)?;
    let plan = instance.prepare(&first)?;
    instance.adopt(&plan)?;
    tick(&mut instance)?;

    // 第二个扩展修改第一个扩展引入的函数。
    sources.push(SourceFile {
        path: "revise.fox".into(),
        text: "module revise : sim
               patch change_stride on extra.stride { replace() { 5 } }"
            .into(),
        is_mod: true,
    });
    let second = instance.revision().derive(&Change::compile(&sources)?)?;
    let update = instance.prepare(&second)?;
    instance.adopt(&update)?;
    tick(&mut instance)?;

    assert_eq!(instance.adopt(&plan), Err(Error::Stale));
    tick(&mut instance)
}
