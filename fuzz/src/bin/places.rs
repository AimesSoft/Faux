use faux::{SourceFile, build, run::Session};

fn program(seed: u32) -> (String, bool) {
    let fresh = seed & 4 != 0;
    let width = 1 + (seed >> 4) % 7;
    let index = (seed >> 7) % width;
    let values = (0..width)
        .map(|offset| (seed + offset).to_string())
        .collect::<Vec<_>>()
        .join(",");
    let key = (seed >> 10) % 131;
    let (fields, setup, place, edit, end) = match seed % 4 {
        0 => (
            "items:[i32]",
            format!("out.items = [{values}]"),
            format!("out.items[{index}]"),
            "out.items = out.items".into(),
            "",
        ),
        kind @ (1 | 2) => {
            let place = format!("out.items[{key}]");
            let edit = if kind == 1 {
                "out.items = out.items".into()
            } else {
                format!("out.items.remove({key}); {place} = {seed}")
            };
            (
                "items:Map<i32,i32>",
                format!("{place} = {seed}"),
                place,
                edit,
                "",
            )
        }
        _ => (
            "items:i32",
            format!(
                "let entity = spawn(Item {{ value:{seed} }}); for (id,item) in query1::<&Item>() {{"
            ),
            "item.value".into(),
            format!("id.remove::<Item>(); id.add(Item {{ value:{seed} }})"),
            "}",
        ),
    };
    let capture = format!("alias slot = {place}");
    let sequence = if fresh && seed % 4 == 3 {
        format!("{edit}\nfor (other,newItem) in query1::<&Item>() {{ alias slot = newItem.value")
    } else if fresh {
        format!("{edit}\n{capture}")
    } else {
        format!("{capture}\n{edit}")
    };
    let close = if fresh && seed % 4 == 3 { "}" } else { "" };
    let access = if seed & 8 == 0 {
        "out.seen = slot".into()
    } else {
        format!("slot = {seed}; out.seen = slot")
    };
    let expected = if seed % 4 == 0 && seed & 8 == 0 {
        seed + index
    } else {
        seed
    };
    (
        format!(
            "module sample : sim; use std.game.*\nuse std.core.*\nphase tick\nstruct Item {{ value:i32 }}; impl Component for Item {{}}\nstruct OutState {{ {fields}, seen:i32 }}; var out: OutState = default\nsystem check in tick {{\nout.seen = -1\n{setup}\n{sequence}\n{access}\n{close}{end}\nif out.seen != {expected} {{ out.seen = 1 / 0 }}\n}}"
        ),
        fresh,
    )
}

fn main() {
    let mut args = std::env::args().skip(1);
    let start: u32 = args.next().expect("需要起点").parse().unwrap();
    let count: u32 = args.next().expect("需要数量").parse().unwrap();
    let mut files = [
        SourceFile {
            path: "core.fox".into(),
            text: include_str!("../../../std/core.fox").into(),
            is_mod: false,
        },
        SourceFile {
            path: "sample.fox".into(),
            text: String::new(),
            is_mod: false,
        },
    ];
    let mut counts = [0usize; 8];
    for seed in start..start + count {
        let (text, fresh) = program(seed);
        let line = text
            .lines()
            .position(|line| {
                line.starts_with("out.seen = slot") || line.starts_with("slot =")
            })
            .unwrap()
            + 1;
        files[1].text = text;
        let built = build(&files).unwrap_or_else(|errors| panic!("种子 {seed}：{errors:?}"));
        let mut session = Session::new(built.code, &[]).unwrap();
        let ok = session.step(vec![]);
        assert!(
            if fresh {
                ok && session.frame() == 1
            } else {
                !ok && session.frame() == 0
                    && session.fault().is_some_and(|fault| {
                        fault.message == "读写的位置不存在"
                            && fault.file == "sample.fox"
                            && fault.line as usize == line
                    })
            },
            "种子 {seed}：{}",
            session.snapshot()
        );
        counts[(seed % 8) as usize] += 1;
    }
    println!("{start} {counts:?}");
}
