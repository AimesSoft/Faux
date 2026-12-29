use super::*;
use faux_runtime::{RegionContext, RegionContextV2, RegionFaultV2};
use std::{
    io::Write as _,
    mem::{align_of, offset_of, size_of},
    process::{Command, Stdio},
};

/// 用实际的生成器前言核对跨语言传递的结构。C 只能看到堆的公共前缀。
#[test]
fn hosted_layout_matches_c() {
    let mut source = prelude().to_owned();
    let mut check = |expression: &str, expected: usize| {
        writeln!(
            source,
            "_Static_assert({expression} == {expected}, \"{expression}\");"
        )
        .unwrap();
    };
    macro_rules! layout {
        ($rust:ty, $c:ident, $size:expr $(, $field:ident)*) => {
            check(concat!("sizeof(", stringify!($c), ")"), $size);
            check(concat!("_Alignof(", stringify!($c), ")"), align_of::<$rust>());
            $(check(concat!("offsetof(", stringify!($c), ", ", stringify!($field), ")"),
                offset_of!($rust, $field));)*
        };
    }
    macro_rules! complete {
        ($rust:ty, $c:ident $(, $field:ident)*) => {
            layout!($rust, $c, size_of::<$rust>() $(, $field)*);
        };
    }
    complete!(
        Entry,
        N6Entry,
        id,
        fields,
        sums,
        components,
        arrays,
        tables,
        spans,
        slots,
        guards,
        buffer_count,
        input_item,
        queries,
        literal_count
    );
    complete!(EntrySlot, N6Slot, code, entry);
    complete!(
        Call,
        N6Call,
        entry,
        births,
        births_len,
        params,
        result,
        buffers,
        inputs,
        inputs_len,
        inputs_item,
        metered,
        depth,
        heap
    );
    complete!(
        Array, N6Array, words, len, cap, low, since, epoch, born, base, shared
    );
    layout!(
        Heap,
        N6Heap,
        offset_of!(Heap, chunks),
        cur,
        end,
        epoch,
        chunk,
        grow,
        version
    );
    complete!(Buffer, N6Buffer, words, len, cap);
    complete!(
        Operands, N6Operands, entry, index, born, install, key, value, output, input
    );
    complete!(
        RegionFieldV2,
        N3RegionFieldV2,
        column,
        root_column,
        offset,
        width,
        kind
    );
    complete!(RegionSumV2, N3RegionSumV2);
    complete!(
        RegionArrayV2,
        N3RegionArrayV2,
        index,
        root_column,
        column,
        width
    );
    complete!(RegionFaultV2, N3RegionFaultV2, site, operation, kind);
    complete!(RegionContext, N3RegionContext);
    complete!(RegionContextV2, N3RegionContextV2);
    let [budget, fuel] = RegionContextV2::METER_OFFSETS;
    check("offsetof(N3RegionContextV2, budget)", budget);
    check("offsetof(N3RegionContextV2, fuel)", fuel);

    let mut clang = Command::new(crate::aot::find_clang().unwrap())
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args([
            "-std=c11",
            "-I../runtime/include",
            "-fsyntax-only",
            "-x",
            "c",
            "-",
        ])
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    clang
        .stdin
        .take()
        .unwrap()
        .write_all(source.as_bytes())
        .unwrap();
    assert!(clang.wait().unwrap().success());
}
