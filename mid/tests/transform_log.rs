mod common;

use faux_mid::{
    build,
    ir::{BlockId, FrameId, Module, ValueId},
    transform_log::{Change, Checker, Entry, Error, InstRef, Kind, Log},
};

const LOG: &str = concat!(
    "[",
    r#"{"function":"main","change":{"Hoist":{"from":{"block":"b1","index":0},"to":{"block":"b0","index":2}}}},"#,
    r#"{"function":"main","change":{"ReadMerge":{"kept":{"block":"b0","index":1},"removed":{"block":"b1","index":3},"replacement":["v2","v3"]}}},"#,
    r#"{"function":"main","change":{"StoreForward":{"store":{"block":"b1","index":4},"removed":{"block":"b2","index":0},"replacement":["v4"]}}},"#,
    r#"{"function":"main","change":{"Inline":{"call":"b2","frame":"f1"}}}"#,
    "]"
);

fn inst(block: u32, index: usize) -> InstRef {
    InstRef {
        block: BlockId(block),
        index,
    }
}

#[test]
fn format_round_trips() {
    let changes = [
        Change::Hoist {
            from: inst(1, 0),
            to: inst(0, 2),
        },
        Change::ReadMerge {
            kept: inst(0, 1),
            removed: inst(1, 3),
            replacement: vec![ValueId(2), ValueId(3)],
        },
        Change::StoreForward {
            store: inst(1, 4),
            removed: inst(2, 0),
            replacement: vec![ValueId(4)],
        },
        Change::Inline {
            call: BlockId(2),
            frame: FrameId(1),
        },
    ];
    let log = Log {
        entries: changes
            .into_iter()
            .map(|change| Entry {
                function: "main".into(),
                change,
            })
            .collect(),
    };
    assert_eq!(LOG.parse::<Log>().unwrap(), log);
    assert_eq!(log.to_string(), LOG);

    let pretty = serde_json::to_string_pretty(&log).unwrap();
    assert_eq!(pretty.parse::<Log>().unwrap(), log);

    let empty_replacement = Log {
        entries: vec![Entry {
            function: "main".into(),
            change: Change::StoreForward {
                store: inst(0, 0),
                removed: inst(0, 1),
                replacement: vec![],
            },
        }],
    };
    let text = empty_replacement.to_string();
    assert_eq!(text.parse::<Log>().unwrap(), empty_replacement);
}

#[test]
fn malformed_format_is_rejected() {
    for (from, to) in [
        ("\"Hoist\"", "\"Unknown\""),
        ("\"index\":0", "\"index\":-1"),
        ("\"index\":0", "\"index\":0.5"),
        ("\"index\":0", "\"index\":18446744073709551616"),
        ("\"index\":0", "\"unknown\":0,\"index\":0"),
        ("\"function\":\"main\"", "\"extra\":1,\"function\":\"main\""),
        ("\"function\":\"main\",", ""),
        ("\"to\":", "\"extra\":1,\"to\":"),
        ("\"frame\":\"f1\"", "\"extra\":1,\"frame\":\"f1\""),
        ("\"block\":\"b1\",", ""),
        ("\"b1\"", "\"b01\""),
        ("\"v2\"", "\"v02\""),
        ("\"v2\"", "\"b2\""),
        ("\"f1\"", "\"f01\""),
        ("\"f1\"", "\"v1\""),
    ] {
        let text = LOG.replacen(from, to, 1);
        assert_ne!(text, LOG);
        assert!(text.parse::<Log>().is_err(), "{text}");
    }
    for text in ["", "{}", "null", "123", "[1]", "[] []"] {
        assert!(text.parse::<Log>().is_err(), "{text}");
    }
}

#[test]
fn empty_log_checks_sample_modules() {
    let log = "[]".parse::<Log>().unwrap();
    assert_eq!(log, Log::default());
    assert_eq!(log.to_string(), "[]");
    let checker = Checker::default();
    for (name, program) in common::programs() {
        let before = build::module(&program).unwrap_or_else(|err| panic!("{name}：{err}"));
        checker
            .check(&before, &before.clone(), &log)
            .unwrap_or_else(|err| panic!("{name}：{err}"));
    }
    for (name, source) in [
        ("scalar", include_str!("../samples/scalar.mid")),
        ("record", include_str!("../samples/record.mid")),
        ("inline", include_str!("../samples/inline.mid")),
        ("layer", include_str!("../samples/layer.mid")),
        ("call", include_str!("../samples/call.mid")),
        ("yield", include_str!("../samples/yield.mid")),
        ("rows", include_str!("../samples/rows.mid")),
    ] {
        let before: Module = source.parse().unwrap_or_else(|err| panic!("{name}：{err}"));
        checker
            .check(&before, &before.clone(), &log)
            .unwrap_or_else(|err| panic!("{name}：{err}"));
    }
}

fn array_module() -> Module {
    let program = include_str!("../../exec/samples/array.exec")
        .parse()
        .unwrap();
    build::module(&program).unwrap()
}

#[test]
fn empty_log_rejects_different_modules() {
    let before = array_module();
    let mut config_changed = before.clone();
    config_changed.config.fuel += 1;
    assert_eq!(
        Checker::default().check(&before, &config_changed, &Log::default()),
        Err(Error::EmptyLogWithChanges)
    );

    let mut body_changed = before.clone();
    body_changed.functions.get_mut("main").unwrap().blocks[0]
        .body
        .pop();
    assert_eq!(
        Checker::default().check(&before, &body_changed, &Log::default()),
        Err(Error::EmptyLogWithChanges)
    );
}

#[test]
fn checker_dispatches_rules_and_reports_entry_errors() {
    let before = array_module();
    let mut after = before.clone();
    let block = &mut after.functions.get_mut("main").unwrap().blocks[0];
    let from = inst(block.id.0, 3);
    let to = inst(block.id.0, 1);
    let moved = block.body.remove(from.index);
    block.body.insert(to.index, moved);

    let log = Log {
        entries: vec![Entry {
            function: "main".into(),
            change: Change::Hoist { from, to },
        }],
    };
    let mut checker = Checker::default();
    assert_eq!(
        checker
            .check(&before, &after, &log)
            .unwrap_err()
            .to_string(),
        "日志项 0（函数 main）：缺少 Hoist 的检查规则"
    );

    // 以指令相等性探测规则收到的快照及条目。
    checker.register(Kind::Hoist, |before, after, entry| {
        let Change::Hoist { from, to } = entry.change else {
            return Err("收到其他变换种类".into());
        };
        let original = from.resolve(&before.functions[&entry.function]);
        let moved = to.resolve(&after.functions[&entry.function]);
        if original == moved {
            Ok(())
        } else {
            Err("移动的指令不同".into())
        }
    });
    checker.check(&before, &after, &log).unwrap();

    for (function, from_ref, to_ref, message) in [
        ("missing", from, to, "变换前缺少函数"),
        ("main", inst(0, 999), to, "变换前缺少块 b0 的第 999 条指令"),
        ("main", from, inst(0, 2), "移动的指令不同"),
        (
            "main",
            from,
            inst(0, 999),
            "变换后缺少块 b0 的第 999 条指令",
        ),
    ] {
        let mut bad = log.clone();
        bad.entries.push(Entry {
            function: function.into(),
            change: Change::Hoist {
                from: from_ref,
                to: to_ref,
            },
        });
        assert_eq!(
            checker.check(&before, &after, &bad),
            Err(Error::Entry {
                index: 1,
                function: function.into(),
                message: message.into(),
            })
        );
    }

    let mut missing_after_fn = after.clone();
    missing_after_fn.functions.remove("main");
    assert_eq!(
        checker.check(&before, &missing_after_fn, &log),
        Err(Error::Entry {
            index: 0,
            function: "main".into(),
            message: "变换后缺少函数".into(),
        })
    );
}

#[test]
fn read_merge_checks_refs_and_dispatches_rule() {
    let before: Module = r#"
{"session":"read-merge","entry":"main","layouts":{"Pair":{"Record":{"x":"i32","y":"i32"}},"bool":"Bool","i32":"I32"},"resources":{"pair":["Pair",{"x":1,"y":2}]},"components":{},"installed":[],"before_resume":null,"budget":8,"fuel":4}
func main {"header":{"signature":{"params":[],"result":"i32"},"slots":{},"owner":null,"lower":null},"frames":[{"region":"main","caller":null,"layer":false,"owner":null}]}
b0():
  v0: inout "Pair" = Resource "pair"
  v1: i32, v2: i32 = Load "v0"
  Jump ["b1",["v1"]]
b1(v3: i32):
  v4: i32, v5: i32 = Load "v0"
  v6: i32 = Arith ["Add","Wrap","v3","v4"]
  Ret ["v6"]
"#
    .parse()
    .unwrap();
    let after: Module = r#"
{"session":"read-merge","entry":"main","layouts":{"Pair":{"Record":{"x":"i32","y":"i32"}},"bool":"Bool","i32":"I32"},"resources":{"pair":["Pair",{"x":1,"y":2}]},"components":{},"installed":[],"before_resume":null,"budget":8,"fuel":4}
func main {"header":{"signature":{"params":[],"result":"i32"},"slots":{},"owner":null,"lower":null},"frames":[{"region":"main","caller":null,"layer":false,"owner":null}]}
b0():
  v0: inout "Pair" = Resource "pair"
  v1: i32, v2: i32 = Load "v0"
  Jump ["b1",["v1"]]
b1(v3: i32):
  v6: i32 = Arith ["Add","Wrap","v3","v3"]
  Ret ["v6"]
"#
    .parse()
    .unwrap();

    let kept = inst(0, 1);
    let removed = inst(1, 0);
    let log = Log {
        entries: vec![Entry {
            function: "main".into(),
            change: Change::ReadMerge {
                kept,
                removed,
                // 混合块参数与指令结果，验证两处 SSA 定义都被接受。
                replacement: vec![ValueId(3), ValueId(2)],
            },
        }],
    };
    let mut checker = Checker::default();
    assert_eq!(
        checker.check(&before, &after, &log),
        Err(Error::Entry {
            index: 0,
            function: "main".into(),
            message: "缺少 ReadMerge 的检查规则".into(),
        })
    );

    checker.register(Kind::ReadMerge, |before, after, entry| {
        let Change::ReadMerge {
            kept,
            removed,
            replacement,
        } = &entry.change
        else {
            return Err("种类错误".into());
        };
        let b_fn = &before.functions[&entry.function];
        let a_fn = &after.functions[&entry.function];
        if kept.resolve(b_fn).is_some()
            && removed.resolve(b_fn).is_some()
            && replacement.len() == 2
            && a_fn.blocks[1].body.len() == 1
        {
            Ok(())
        } else {
            Err("读合并校验失败".into())
        }
    });
    checker.check(&before, &after, &log).unwrap();

    for (bad_kept, bad_removed, bad_rep, message) in [
        (
            inst(0, 9),
            removed,
            vec![ValueId(3), ValueId(2)],
            "变换前缺少块 b0 的第 9 条指令",
        ),
        (
            kept,
            inst(1, 9),
            vec![ValueId(3), ValueId(2)],
            "变换前缺少块 b1 的第 9 条指令",
        ),
        (
            removed,
            removed,
            vec![ValueId(3), ValueId(2)],
            "保留指令与被删指令不能相同",
        ),
        (
            kept,
            removed,
            vec![ValueId(3)],
            "替换值数量 1 与被删指令结果数 2 不符",
        ),
        (
            kept,
            removed,
            vec![ValueId(3), ValueId(99)],
            "变换后缺少替换值 v99",
        ),
        (
            kept,
            removed,
            vec![ValueId(98), ValueId(99)],
            "变换后缺少替换值 v98",
        ),
    ] {
        let bad = Log {
            entries: vec![Entry {
                function: "main".into(),
                change: Change::ReadMerge {
                    kept: bad_kept,
                    removed: bad_removed,
                    replacement: bad_rep,
                },
            }],
        };
        assert_eq!(
            checker.check(&before, &after, &bad),
            Err(Error::Entry {
                index: 0,
                function: "main".into(),
                message: message.into(),
            })
        );
    }
}

#[test]
fn store_forward_checks_refs_and_dispatches_rule() {
    let before: Module = r#"
{"session":"store-forward","entry":"main","layouts":{"bool":"Bool","i32":"I32","unit":{"Record":{}}},"resources":{"num":["i32",0],"unit":["unit",{}]},"components":{},"installed":[],"before_resume":null,"budget":8,"fuel":4}
func main {"header":{"signature":{"params":[],"result":"i32"},"slots":{},"owner":null,"lower":null},"frames":[{"region":"main","caller":null,"layer":false,"owner":null}]}
b0():
  v0: inout "i32" = Resource "num"
  v1: i32 = Const 7
  Store ["v0",["v1"]] @"s:0" f0
  v2: i32 = Load "v0"
  v3: inout "unit" = Resource "unit"
  Store ["v3",[]] @"s:1" f0
  Load "v3"
  Ret ["v2"]
"#
    .parse()
    .unwrap();
    let after: Module = r#"
{"session":"store-forward","entry":"main","layouts":{"bool":"Bool","i32":"I32","unit":{"Record":{}}},"resources":{"num":["i32",0],"unit":["unit",{}]},"components":{},"installed":[],"before_resume":null,"budget":8,"fuel":4}
func main {"header":{"signature":{"params":[],"result":"i32"},"slots":{},"owner":null,"lower":null},"frames":[{"region":"main","caller":null,"layer":false,"owner":null}]}
b0():
  v0: inout "i32" = Resource "num"
  v1: i32 = Const 7
  Store ["v0",["v1"]] @"s:0" f0
  v3: inout "unit" = Resource "unit"
  Store ["v3",[]] @"s:1" f0
  Ret ["v1"]
"#
    .parse()
    .unwrap();

    let log = Log {
        entries: vec![
            Entry {
                function: "main".into(),
                change: Change::StoreForward {
                    store: inst(0, 2),
                    removed: inst(0, 3),
                    replacement: vec![ValueId(1)],
                },
            },
            Entry {
                function: "main".into(),
                change: Change::StoreForward {
                    store: inst(0, 5),
                    removed: inst(0, 6),
                    replacement: vec![],
                },
            },
        ],
    };
    let mut checker = Checker::default();
    assert_eq!(
        checker.check(&before, &after, &log),
        Err(Error::Entry {
            index: 0,
            function: "main".into(),
            message: "缺少 StoreForward 的检查规则".into(),
        })
    );
    checker.register(Kind::StoreForward, |_, _, _| Ok(()));
    checker.check(&before, &after, &log).unwrap();

    for (store, removed, replacement, message) in [
        (
            inst(0, 3),
            inst(0, 3),
            vec![ValueId(1)],
            "写指令与被删读指令不能相同",
        ),
        (
            inst(0, 2),
            inst(0, 3),
            vec![],
            "替换值数量 0 与被删指令结果数 1 不符",
        ),
        (
            inst(0, 5),
            inst(0, 6),
            vec![ValueId(1)],
            "替换值数量 1 与被删指令结果数 0 不符",
        ),
        (
            inst(0, 2),
            inst(0, 3),
            vec![ValueId(99)],
            "变换后缺少替换值 v99",
        ),
    ] {
        let bad = Log {
            entries: vec![Entry {
                function: "main".into(),
                change: Change::StoreForward {
                    store,
                    removed,
                    replacement,
                },
            }],
        };
        assert_eq!(
            checker.check(&before, &after, &bad),
            Err(Error::Entry {
                index: 0,
                function: "main".into(),
                message: message.into(),
            })
        );
    }
}

#[test]
fn inline_checks_call_and_next_frames() {
    let before: Module = include_str!("../samples/inline.mid").parse().unwrap();
    let call_only: Module = r#"
{"session":"inline","entry":"outer","layouts":{"Hero":{"Record":{"hp":"i32"}},"bool":"Bool","i32":"I32","unit":{"Record":{}}},"resources":{"hero":["Hero",{"hp":3}]},"components":{},"installed":[],"before_resume":null,"budget":8,"fuel":4}
func heal {"header":{"signature":{"params":[["hp",{"Inout":"i32"}],["by",{"Value":"i32"}]],"result":"unit"},"slots":{},"owner":null,"lower":null},"frames":[{"region":"heal","caller":null,"layer":false,"owner":null}]}
b0(v0: inout "i32", v1: i32):
  Ret []
func heal.mod-a {"header":{"signature":{"params":[["hp",{"Inout":"i32"}],["by",{"Value":"i32"}]],"result":"unit"},"slots":{},"owner":"mod-a","lower":"heal"},"frames":[{"region":"heal.mod-a","caller":null,"layer":false,"owner":"mod-a"}]}
b0(v0: inout "i32", v1: i32):
  Next {"lower":"heal","window":{"by":["v1"],"hp":["v0"]},"state":null,"next":["b1",[]]} @"heal.mod-a.next:2" f0
b1():
  Ret []
func outer {"header":{"signature":{"params":[],"result":"unit"},"slots":{},"owner":null,"lower":null},"frames":[{"region":"outer","caller":null,"layer":false,"owner":null}]}
b0():
  v0: inout "Hero" = Resource "hero"
  v1: inout "i32" = ProjField ["v0","hp"]
  v2: i32 = Const 5
  Call {"callee":"heal.mod-a","args":{"by":["v2"],"hp":["v1"]},"state":null,"next":["b1",[]]} @"outer.call:2" f0
b1():
  Ret []
"#
    .parse()
    .unwrap();
    let after = before.clone();

    let call_log = Log {
        entries: vec![Entry {
            function: "outer".into(),
            change: Change::Inline {
                call: BlockId(0),
                frame: FrameId(1),
            },
        }],
    };
    let next_log = Log {
        entries: vec![Entry {
            function: "heal.mod-a".into(),
            change: Change::Inline {
                call: BlockId(0),
                frame: FrameId(2),
            },
        }],
    };
    // 给 heal.mod-a 准备一个已展开下层的快照用于验证 Next 路径。
    let mut next_after = before.clone();
    let mut frames = next_after.functions["outer"].frames.clone();
    frames[0].region = "heal.mod-a".into();
    frames[1].region = "heal.mod-a".into();
    frames[1].owner = Some("mod-a".into());
    next_after.functions.get_mut("heal.mod-a").unwrap().frames = frames;

    let mut checker = Checker::default();
    assert_eq!(
        checker.check(&call_only, &after, &call_log),
        Err(Error::Entry {
            index: 0,
            function: "outer".into(),
            message: "缺少 Inline 的检查规则".into(),
        })
    );
    checker.register(Kind::Inline, |_, _, _| Ok(()));
    checker.check(&call_only, &after, &call_log).unwrap();
    checker.check(&before, &next_after, &next_log).unwrap();

    // Call 终结指令的引用检查错误。
    for (bad_block, bad_frame, message) in [
        (BlockId(9), FrameId(1), "变换前缺少块 b9"),
        (
            BlockId(1),
            FrameId(1),
            "变换前块 b1 的终结指令应为 Call 或 Next",
        ),
        (BlockId(0), FrameId(99), "变换后缺少帧 f99"),
        (BlockId(0), FrameId(0), "变换后的帧 f0 缺少调用者"),
        (
            BlockId(0),
            FrameId(2),
            "变换后的帧 f2 的区域应为 heal.mod-a，实际是 heal",
        ),
    ] {
        let bad = Log {
            entries: vec![Entry {
                function: "outer".into(),
                change: Change::Inline {
                    call: bad_block,
                    frame: bad_frame,
                },
            }],
        };
        assert_eq!(
            checker.check(&call_only, &after, &bad),
            Err(Error::Entry {
                index: 0,
                function: "outer".into(),
                message: message.into(),
            })
        );
    }

    // 层标记不匹配与 caller 顺序越界。
    let mut bad_layer = after.clone();
    bad_layer.functions.get_mut("outer").unwrap().frames[1].layer = true;
    assert_eq!(
        checker.check(&call_only, &bad_layer, &call_log),
        Err(Error::Entry {
            index: 0,
            function: "outer".into(),
            message: "变换后的帧 f1 的层标记应为 false，实际是 true".into(),
        })
    );

    let mut bad_next_layer = next_after.clone();
    bad_next_layer
        .functions
        .get_mut("heal.mod-a")
        .unwrap()
        .frames[2]
        .layer = false;
    assert_eq!(
        checker.check(&before, &bad_next_layer, &next_log),
        Err(Error::Entry {
            index: 0,
            function: "heal.mod-a".into(),
            message: "变换后的帧 f2 的层标记应为 true，实际是 false".into(),
        })
    );

    let mut bad_caller_order = after.clone();
    bad_caller_order.functions.get_mut("outer").unwrap().frames[1]
        .caller
        .as_mut()
        .unwrap()
        .frame = FrameId(1);
    assert_eq!(
        checker.check(&call_only, &bad_caller_order, &call_log),
        Err(Error::Entry {
            index: 0,
            function: "outer".into(),
            message: "变换后的帧 f1 的调用者 f1 必须排在前面".into(),
        })
    );
}
