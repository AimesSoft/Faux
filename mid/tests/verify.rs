//! 结构校验：好样例全部通过；每个坏样例只坏一处，被拒且报错指到那一处。

use faux_mid::{
    ir::{BlockId, FrameId, Module},
    verify::{Spot, verify, verify_structure},
};

macro_rules! samples {
    ($($name:ident),* $(,)?) => {
        const SAMPLES: &[(&str, &str)] = &[$(
            (stringify!($name), include_str!(concat!("../samples/", stringify!($name), ".mid"))),
        )*];
    };
}
samples!(
    scalar, integers, loop, fix, float, sum, index, grid, record, case, map, array, entity, outbox,
    extern, meter, balance, debit, raw, cursor, query, rows, inline, yield, call, layer,
);

fn parse(name: &str, text: &str) -> Module {
    text.parse().unwrap_or_else(|err| panic!("{name}: {err}"))
}

#[test]
fn good_samples_pass() {
    let mut failures = vec![];
    for (name, source) in SAMPLES {
        if let Err(errors) = verify_structure(&parse(name, source)) {
            failures.extend(errors.iter().map(|error| format!("{name}：{error}")));
        }
    }
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}

fn sample(name: &str) -> &'static str {
    SAMPLES
        .iter()
        .find(|(sample, _)| *sample == name)
        .unwrap_or_else(|| panic!("没有样例 {name}"))
        .1
}

/// 一个坏样例：在好样例上做一处改动（可能要改几段文字），应报在哪个函数的哪一处。
struct Bad {
    name: &'static str,
    sample: &'static str,
    edits: Vec<(&'static str, &'static str)>,
    function: &'static str,
    spot: Spot,
    words: &'static str,
}

fn bad(
    name: &'static str,
    sample: &'static str,
    edits: &[(&'static str, &'static str)],
    function: &'static str,
    spot: Spot,
    words: &'static str,
) -> Bad {
    Bad {
        name,
        sample,
        edits: edits.to_vec(),
        function,
        spot,
        words,
    }
}

fn inst(block: u32, index: usize) -> Spot {
    Spot::Inst(BlockId(block), index)
}
fn end(block: u32) -> Spot {
    Spot::End(BlockId(block))
}
fn block(block: u32) -> Spot {
    Spot::Block(BlockId(block))
}
fn frame(frame: u32) -> Spot {
    Spot::Frame(FrameId(frame))
}

const EMPTY: &str = "  Ret [\"v2\"]\nfunc empty {\"header\":{\"signature\":{\"params\":[],\"result\":\"i32\"},\"slots\":{},\"owner\":null,\"lower\":null},\"frames\":[{\"region\":\"empty\",\"caller\":null,\"layer\":false,\"owner\":null}]}\n";

fn cases() -> Vec<Bad> {
    vec![
        // —— SSA ——
        bad(
            "值重复定义",
            "scalar",
            &[(
                "  v1: i32 = Const 1\n",
                "  v1: i32 = Const 1\n  v0: i32 = Const 7\n",
            )],
            "main",
            inst(0, 2),
            "重复定义",
        ),
        bad(
            "用到未定义的值",
            "scalar",
            &[("Ret [\"v2\"]", "Ret [\"v9\"]")],
            "main",
            end(0),
            "未定义",
        ),
        bad(
            "定义不支配使用",
            "loop",
            &[("Ret [\"v3\"]", "Ret [\"v6\"]")],
            "count",
            end(3),
            "不支配",
        ),
        bad(
            "同块里先用后定义",
            "scalar",
            &[(
                "OvArith [\"Add\",\"v0\",\"v1\"]",
                "OvArith [\"Add\",\"v0\",\"v2\"]",
            )],
            "main",
            inst(0, 2),
            "不支配",
        ),
        bad(
            "类型本身不成立",
            "scalar",
            &[(
                "  v1: i32 = Const 1\n",
                "  v1: i32 = Const 1\n  v9: tag \"i32\" = Const \"x\"\n",
            )],
            "main",
            inst(0, 2),
            "类型不成立",
        ),
        bad(
            "平铺值写成不透明值",
            "raw",
            &[(
                "\"outputs\":[\"seen\"]} @\"seen:0\" f0\n",
                "\"outputs\":[\"seen\"]} @\"seen:0\" f0\n  v9: opaque {\"Value\":\"Ping\"} = Const {\"n\":1}\n",
            )],
            "seen",
            inst(0, 1),
            "按叶展开",
        ),
        // —— 块与边 ——
        bad(
            "跳转实参个数不符",
            "loop",
            &[("Jump [\"b1\",[\"v1\",\"v1\"]]", "Jump [\"b1\",[\"v1\"]]")],
            "count",
            end(0),
            "参数",
        ),
        bad(
            "跳转实参类型不符",
            "float",
            &[("[\"b1\",[\"v1\"]]]", "[\"b1\",[\"v6\"]]]")],
            "blend",
            end(0),
            "参数",
        ),
        bad(
            "跳到不存在的块",
            "float",
            &[("[\"b1\",[\"v1\"]]]", "[\"b5\",[\"v1\"]]]")],
            "blend",
            end(0),
            "不存在",
        ),
        bad(
            "块号重复",
            "case",
            &[(
                "  Ret [\"v8\"]\n",
                "  Ret [\"v8\"]\nb1():\n  Ret [\"v8\"]\n",
            )],
            "peek",
            block(1),
            "重复",
        ),
        bad(
            "跳回入口块",
            "loop",
            &[("Jump [\"b1\",[\"v6\",\"v8\"]]", "Jump [\"b0\",[\"v6\"]]")],
            "count",
            end(2),
            "入口",
        ),
        bad(
            "块不可达",
            "sum",
            &[(
                "Br [\"v6\",[\"b2\",[]],[\"b3\",[]]]",
                "Br [\"v6\",[\"b2\",[]],[\"b2\",[]]]",
            )],
            "pick",
            block(3),
            "不可达",
        ),
        bad(
            "条件不是布尔",
            "loop",
            &[("Br [\"v5\",", "Br [\"v4\",")],
            "count",
            end(1),
            "布尔",
        ),
        bad(
            "返回值类型不符",
            "scalar",
            &[("Ret [\"v2\"]", "Ret [\"v3\"]")],
            "main",
            end(0),
            "返回值",
        ),
        bad(
            "入口块参数不合签名",
            "record",
            &[("b0(v0: i32, v1: i32):", "b0(v0: i32, v1: i32, v11: i32):")],
            "swap",
            Spot::Head,
            "入口块",
        ),
        bad(
            "函数没有块",
            "scalar",
            &[("  Ret [\"v2\"]\n", EMPTY)],
            "empty",
            Spot::Head,
            "没有块",
        ),
        // —— 位点与内联帧 ——
        bad(
            "检查缺位点",
            "scalar",
            &[(
                "Check [\"Overflow\",\"v3\"] @\"main:0\" f0",
                "Check [\"Overflow\",\"v3\"]",
            )],
            "main",
            inst(0, 3),
            "缺位点",
        ),
        bad(
            "世界写缺位点",
            "record",
            &[(
                "Store [\"v3\",[\"v1\"]] @\"swap:3\" f0",
                "Store [\"v3\",[\"v1\"]]",
            )],
            "swap",
            inst(0, 5),
            "缺位点",
        ),
        bad(
            "出箱缺位点",
            "outbox",
            &[("Print \"v0\" @\"report:3\" f0", "Print \"v0\"")],
            "report",
            inst(0, 3),
            "缺位点",
        ),
        bad(
            "原样指令缺位点",
            "raw",
            &[("\"outputs\":[]} @\"seen:1\" f0", "\"outputs\":[]}")],
            "seen",
            inst(0, 1),
            "缺位点",
        ),
        bad(
            "断言缺位点",
            "grid",
            &[(
                "Assume [\"Overflow\",\"v20\",\"Range\"] @\"offset:0\" f2",
                "Assume [\"Overflow\",\"v20\",\"Range\"]",
            )],
            "cell",
            inst(2, 3),
            "缺位点",
        ),
        bad(
            "位点的帧号不在表里",
            "scalar",
            &[("@\"main:0\" f0", "@\"main:0\" f3")],
            "main",
            inst(0, 3),
            "帧表",
        ),
        bad(
            "计费类别与帧的归属不符",
            "loop",
            &[(
                "Charge \"Inherited\" @\"again:0\" f0",
                "Charge \"Owned\" @\"again:0\" f0",
            )],
            "count",
            inst(2, 4),
            "计费类别",
        ),
        bad(
            "f0 不是函数本体",
            "scalar",
            &[(
                "\"frames\":[{\"region\":\"main\"",
                "\"frames\":[{\"region\":\"other\"",
            )],
            "main",
            frame(0),
            "f0",
        ),
        bad(
            "调用者是后面的帧",
            "inline",
            &[(
                "{\"region\":\"heal\",\"caller\":{\"frame\":\"f1\"",
                "{\"region\":\"heal\",\"caller\":{\"frame\":\"f2\"",
            )],
            "outer",
            frame(2),
            "排在前面",
        ),
        bad(
            "内联帧的区域不在模块里",
            "grid",
            &[(
                "{\"region\":\"inside\",\"caller\":{",
                "{\"region\":\"inner\",\"caller\":{",
            )],
            "cell",
            frame(1),
            "没有函数",
        ),
        bad(
            "层帧不是调用者的下层",
            "inline",
            &[(
                "{\"region\":\"heal\",\"caller\":{\"frame\":\"f1\"",
                "{\"region\":\"outer\",\"caller\":{\"frame\":\"f1\"",
            )],
            "outer",
            frame(2),
            "下层",
        ),
        bad(
            "内联帧的归属不对",
            "meter",
            &[(
                "\"ordinal\":2}},\"layer\":false,\"owner\":\"mod-b\"}",
                "\"ordinal\":2}},\"layer\":false,\"owner\":null}",
            )],
            "spin",
            frame(1),
            "归属",
        ),
        // —— 指令类型 ——
        bad(
            "比较两边类型不同",
            "integers",
            &[(
                "Icmp [\"Lt\",\"v10\",\"v11\"]",
                "Icmp [\"Lt\",\"v10\",\"v0\"]",
            )],
            "mix",
            inst(0, 9),
            "类型不同",
        ),
        bad(
            "算术结果类型不对",
            "integers",
            &[("v5: u8.wrap = Arith", "v5: i64 = Arith")],
            "mix",
            inst(0, 2),
            "结果应为",
        ),
        bad(
            "常量不合类型",
            "scalar",
            &[("v1: i32 = Const 1", "v1: i32 = Const \"one\"")],
            "main",
            inst(0, 1),
            "常量",
        ),
        bad(
            "浮点转为带检查的整数",
            "float",
            &[(
                "  v2: f64 = Fconvert \"v0\"\n",
                "  v2: f64 = Fconvert \"v0\"\n  v12: i32 = Fconvert \"v0\"\n",
            )],
            "blend",
            inst(0, 1),
            "带检查的整数",
        ),
        bad(
            "载荷解释的不是裸字",
            "sum",
            &[(
                "Payload [\"v4\",\"opt\",\"some\",0]",
                "Payload [\"v5\",\"opt\",\"some\",0]",
            )],
            "pick",
            inst(2, 0),
            "裸字",
        ),
        bad(
            "载荷按错误的类型解释",
            "sum",
            &[(
                "  v7: i32 = Payload [\"v4\",\"opt\",\"some\",0]\n",
                "  v7: i32 = Payload [\"v4\",\"opt\",\"some\",0]\n  v8: text = Payload [\"v4\",\"opt\",\"some\",0]\n",
            )],
            "pick",
            inst(2, 1),
            "结果应为",
        ),
        bad(
            "载荷的叶序号越界",
            "sum",
            &[(
                "Payload [\"v4\",\"opt\",\"some\",0]",
                "Payload [\"v4\",\"opt\",\"some\",1]",
            )],
            "pick",
            inst(2, 0),
            "没有第 1 个",
        ),
        bad(
            "外部调用的结果不合返回布局",
            "extern",
            &[("[[\"v0\"]],\"i32\"]", "[[\"v0\"]],\"bool\"]")],
            "ask",
            inst(0, 1),
            "结果应为",
        ),
        bad(
            "重叠门禁的操作数不是位置",
            "record",
            &[("Disjoint [\"v3\",\"v4\"]", "Disjoint [\"v3\",\"v0\"]")],
            "swap",
            inst(0, 3),
            "位置",
        ),
        bad(
            "未知资源",
            "index",
            &[("Resource \"store\"", "Resource \"stores\"")],
            "pick",
            inst(0, 0),
            "资源",
        ),
        bad(
            "记录没有该字段",
            "index",
            &[(
                "ProjField [\"v1\",\"cells\"]",
                "ProjField [\"v1\",\"rows\"]",
            )],
            "pick",
            inst(0, 3),
            "字段",
        ),
        bad(
            "和型没有该分支",
            "case",
            &[("IsCase [\"v3\",\"full\"]", "IsCase [\"v3\",\"half\"]")],
            "peek",
            inst(0, 4),
            "分支",
        ),
        bad(
            "写只读位置",
            "record",
            &[(
                "v3: inout \"i32\" = ProjField",
                "v3: readonly \"i32\" = ProjField",
            )],
            "swap",
            inst(0, 5),
            "只读",
        ),
        bad(
            "写入的值不合布局",
            "case",
            &[("Store [\"v0\",[\"v1\",\"v2\"]]", "Store [\"v0\",[\"v1\"]]")],
            "peek",
            inst(0, 2),
            "写入的值",
        ),
        bad(
            "读出的结果不合布局",
            "case",
            &[(
                "v1: tag \"Slot\", v2: bits = Load",
                "v1: tag \"Slot\", v2: bits, v9: bits = Load",
            )],
            "peek",
            inst(0, 1),
            "结果应为",
        ),
        bad(
            "弹出的结果不是可选值",
            "array",
            &[(
                "Sort \"v1\" @\"edit:4\" f0\n",
                "Sort \"v1\" @\"edit:4\" f0\n  v9: bits = Pop \"v1\" @\"edit:9\" f0\n",
            )],
            "edit",
            inst(0, 6),
            "可选结果",
        ),
        bad(
            "启动任务的实参不合签名",
            "outbox",
            &[("\"args\":{\"n\":[\"v1\"]}}", "\"args\":{\"n\":[\"v0\"]}}")],
            "report",
            inst(0, 2),
            "实参",
        ),
        // —— 原样指令 ——
        bad(
            "原样指令少了读的槽",
            "raw",
            &[(
                "\"inputs\":{\"digits\":[\"v1\"],\"n\":[\"v0\"]}",
                "\"inputs\":{\"n\":[\"v0\"]}",
            )],
            "show",
            inst(0, 0),
            "输入应恰是",
        ),
        bad(
            "原样指令的槽不在槽表里",
            "raw",
            &[
                ("[\"row\",\"kind\",{", "[\"row\",\"sort\",{"),
                (
                    "\"inputs\":{\"kind\":[\"v0\"]}",
                    "\"inputs\":{\"sort\":[\"v0\"]}",
                ),
            ],
            "row",
            inst(0, 0),
            "没有槽",
        ),
        bad(
            "原样指令的结果不合输出槽",
            "raw",
            &[(
                "v0: opaque {\"Value\":\"Pings\"} = RawOp",
                "v0: opaque {\"Value\":\"Pings\"}, v9: i32 = RawOp",
            )],
            "seen",
            inst(0, 0),
            "结果应为",
        ),
        bad(
            "两个出口的操作写成原样指令",
            "raw",
            &[(
                "{\"op\":\"Todo\",\"inputs\":{}}",
                "{\"op\":{\"AdvanceInput\":[\"c\",null,\"seen:2\"]},\"inputs\":{}}",
            )],
            "seen",
            inst(0, 1),
            "原样终结",
        ),
        bad(
            "控制操作作原样指令",
            "raw",
            &[(
                "{\"op\":\"Todo\",\"inputs\":{}}",
                "{\"op\":\"Yield\",\"inputs\":{}}",
            )],
            "seen",
            inst(0, 1),
            "控制操作",
        ),
        bad(
            "原样终结的正常出口少了槽",
            "cursor",
            &[(
                "\"normal\":{\"outputs\":[\"it\",\"e\"]",
                "\"normal\":{\"outputs\":[\"it\"]",
            )],
            "total",
            end(1),
            "正常出口",
        ),
        bad(
            "原样终结的耗尽出口少了游标",
            "query",
            &[(
                "\"exhausted\":{\"outputs\":[\"q\"]",
                "\"exhausted\":{\"outputs\":[]",
            )],
            "heal",
            end(1),
            "耗尽出口",
        ),
        // —— 调用与进入下层 ——
        bad(
            "调用缺实参",
            "call",
            &[("\"args\":{\"x\":[\"v0\"]}", "\"args\":{}")],
            "main",
            end(0),
            "实参",
        ),
        bad(
            "调用结果没接在后继前面",
            "call",
            &[("\"next\":[\"b1\",[]]", "\"next\":[\"b1\",[\"v0\"]]")],
            "main",
            end(0),
            "去 b1",
        ),
        bad(
            "调用未知函数",
            "call",
            &[("\"callee\":\"split\"", "\"callee\":\"splits\"")],
            "main",
            end(2),
            "没有函数",
        ),
        bad(
            "进入的不是本区域的下层",
            "layer",
            &[(
                "Next {\"lower\":\"greet\",\"window\":{\"n\":[\"v2\"]}",
                "Next {\"lower\":\"greet.mod-a\",\"window\":{\"n\":[\"v2\"]}",
            )],
            "greet.mod-a",
            end(0),
            "下层应是",
        ),
        // —— 帧状态 ——
        bad(
            "帧状态的值在挂起点不可用",
            "yield",
            &[(
                "\"slots\":{\"acc\":[\"v2\"]}",
                "\"slots\":{\"acc\":[\"v6\"]}",
            )],
            "tick",
            end(0),
            "不支配",
        ),
        bad(
            "挂起后继的实参不在帧状态里",
            "yield",
            &[(
                "\"next\":[\"b1\",[\"v2\",\"v0\"]]",
                "\"next\":[\"b1\",[\"v2\",\"v1\"]]",
            )],
            "tick",
            end(0),
            "不在帧状态里",
        ),
        bad(
            "挂起之后用挂起前的值",
            "yield",
            &[(
                "OvArith [\"Add\",\"v4\",\"v5\"]",
                "OvArith [\"Add\",\"v4\",\"v0\"]",
            )],
            "tick",
            inst(1, 0),
            "挂起",
        ),
        bad(
            "帧状态的槽不在槽表里",
            "yield",
            &[(
                "\"slots\":{\"acc\":[\"v2\"]}",
                "\"slots\":{\"sum\":[\"v2\"]}",
            )],
            "tick",
            end(0),
            "槽表",
        ),
        bad(
            "参数窗口不完整",
            "yield",
            &[("\"window\":{\"n\":[\"v0\"]}", "\"window\":{}")],
            "tick",
            end(0),
            "参数窗口",
        ),
        bad(
            "挂起带了结果槽",
            "yield",
            &[("\"result\":null", "\"result\":\"acc\"")],
            "tick",
            end(0),
            "不该有结果槽",
        ),
        bad(
            "结果槽与调用结果不符",
            "call",
            &[(
                "\"right\":{\"Value\":\"i32\"}",
                "\"right\":{\"Value\":\"bool\"}",
            )],
            "main",
            end(1),
            "结果槽",
        ),
        bad(
            "帧状态的归属与帧不符",
            "layer",
            &[(
                "\"result\":\"first\",\"owner\":\"mod-a\"}",
                "\"result\":\"first\",\"owner\":null}",
            )],
            "greet.mod-a",
            end(0),
            "归属",
        ),
    ]
}

#[test]
fn bad_samples_are_rejected_where_they_break() {
    let cases = cases();
    assert!(cases.len() >= 30);
    let mut failures = vec![];
    for case in &cases {
        let mut text = sample(case.sample).to_owned();
        for (from, to) in &case.edits {
            assert_eq!(
                text.matches(from).count(),
                1,
                "{}：改动处 {from} 应恰出现一次",
                case.name
            );
            text = text.replacen(from, to, 1);
        }
        let errors = match verify_structure(&parse(case.name, &text)) {
            Ok(()) => {
                failures.push(format!("{}：没被拒", case.name));
                continue;
            }
            Err(errors) => errors,
        };
        let elsewhere = errors
            .iter()
            .any(|error| error.function != case.function || error.spot != case.spot);
        if elsewhere || !errors[0].message.contains(case.words) {
            let reported: Vec<String> = errors.iter().map(|error| format!("  {error}")).collect();
            failures.push(format!(
                "{}：应只报在函数 {} {}（含「{}」），实报：\n{}",
                case.name,
                case.function,
                case.spot,
                case.words,
                reported.join("\n")
            ));
        }
    }
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}

/// 把样例里每一处值号、块号换成别的号，校验只报错、不崩溃。
#[test]
fn swapped_references_never_crash_the_verifier() {
    let mut checked = 0;
    for (_, source) in SAMPLES {
        for (prefix, replacements) in [
            ("\"v", ["\"v0\"", "\"v99\""]),
            ("\"b", ["\"b0\"", "\"b9\""]),
        ] {
            for (at, _) in source.match_indices(prefix) {
                let rest = &source[at + 2..];
                let digits = rest.chars().take_while(char::is_ascii_digit).count();
                if digits == 0 || !rest[digits..].starts_with('"') {
                    continue;
                }
                for replacement in replacements {
                    let text = format!("{}{replacement}{}", &source[..at], &rest[digits + 1..]);
                    if let Ok(module) = text.parse::<Module>() {
                        let _ = verify(&module);
                        checked += 1;
                    }
                }
            }
        }
    }
    assert!(checked > 500, "只核对了 {checked} 个变体");
}
