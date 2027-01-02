//! 工程合并按记号对齐，不知道一段文字写在哪一项下面。一侧调换有标签的各项、另一侧改写其中一项
//! 时，改动不能接到别的名字后面。实参以落到的形参为准，与有没有写出名字无关。
use faux::SourceFile;
use faux_pipeline::release::Release;
use serde_json::json;

const FUNCTIONS: &str = "fn f(a:i32, b:i32)->i32 { a*10+b }
fn g(a:i32, b:i32)->i32 { a*100+b }
fn h(b:i32)->i32 { b }
fn two(x:i32, y:i32)->i32 { x*7+y }
fn free(a:i32 = 1, b:i32 = 1)->i32 { a*10+b }
fn only(a:i32)->i32 { a }
fn ended(a:i32, b:i32, c:i32 = 0)->i32 { a*100+b*10+c }
struct P { a:i32, b:i32 }
fn sum(p:P)->i32 { p.a*10+p.b }
enum K { A(i32), B(i32), C }
fn all(pick:fn(K)->i32)->i32 { pick(K.A(0))*100 + pick(K.B(0))*10 + pick(K.C) }
fn pair(run:fn(i32, i32)->i32)->i32 { run(1, 2) }";

fn files(text: String) -> Vec<SourceFile> {
    vec![SourceFile {
        path: "m.fox".into(),
        text,
        is_mod: false,
    }]
}

fn derive(base: &Release, draft: &[SourceFile]) -> Result<Release, String> {
    base.with_project_files(draft, &Default::default(), &json!([]))
}

fn run(release: &Release) -> i64 {
    let value = release.instantiate().unwrap().invoke("m::read", &[]);
    value.unwrap().as_i64().unwrap()
}

/// 双方从 sides[0] 出发各改一版，两种先后都合并。want 为空时须指出改动换了归属。
fn check(what: &str, sides: [String; 3], want: Option<i64>) {
    let [base, left, right] = sides.map(files);
    let base = Release::compile_project(&base).unwrap();
    for (first, second) in [(&left, &right), (&right, &left)] {
        let current = derive(&base, first).unwrap();
        let merged = current.merge_project(&base, second);
        match (merged, want) {
            (Ok(text), Some(want)) => {
                let next = derive(&current, &text).unwrap();
                assert_eq!(run(&next), want, "{what}: {}", text[0].text);
            }
            (Err(error), None) => assert!(error.contains("次序和取值"), "{what}: {error}"),
            (Ok(text), None) => panic!("{what}: {}", text[0].text),
            (Err(error), Some(_)) => panic!("{what}: {error}"),
        }
    }
}

fn expressions(cases: &[(&str, [&str; 3], Option<i64>)]) {
    for (what, sides, want) in cases {
        let sides =
            sides.map(|expr| format!("module m : sim\n{FUNCTIONS}\nfn read()->i32 {{ {expr} }}\n"));
        check(what, sides, *want);
    }
}

#[test]
fn an_argument_stays_with_the_parameter_it_was_written_for() {
    expressions(&[
        ("换位", ["f(a:1, b:1)", "f(b:1, a:1)", "f(a:9, b:1)"], None),
        (
            "嵌套换位",
            [
                "f(a:g(b:1,a:1), b:g(a:1,b:1))",
                "f(b:g(a:1,b:1), a:g(b:1,a:1))",
                "f(a:g(b:9,a:1), b:g(a:1,b:1))",
            ],
            None,
        ),
        // 名字的有无不影响它落到哪个形参。
        (
            "删去名字并换位",
            ["f(b:1, a:1)", "f(1, 1)", "f(b:9, a:1)"],
            None,
        ),
        (
            "删去名字",
            ["f(a:1, b:1)", "f(1, 1)", "f(a:9, b:1)"],
            Some(91),
        ),
        (
            "写出名字并换位",
            ["f(1, 1)", "f(b:1, a:1)", "f(9, 1)"],
            None,
        ),
        ("写出名字", ["f(1, 1)", "f(a:1, b:1)", "f(9, 1)"], Some(91)),
        ("换被调者", ["f(1, 1)", "two(1, 1)", "f(9, 1)"], Some(64)),
        // 多包一层可以接受，除非外面是同一个被调者的另一个形参，原来省略的也算。
        (
            "里面多一层",
            ["f(a:1, b:2)", "f(a:h(b:1), b:2)", "f(a:9, b:2)"],
            Some(92),
        ),
        (
            "外面多一层",
            ["f(a:1, b:2)", "g(a:0, b:f(a:1, b:2))", "f(a:9, b:2)"],
            Some(92),
        ),
        (
            "外面是自己",
            ["f(a:1, b:1)", "f(b:f(a:1, b:1), a:0)", "f(a:9, b:1)"],
            None,
        ),
        (
            "省略的形参",
            ["free(a:1)", "free(b:only(a:1))", "free(a:9)"],
            None,
        ),
        (
            "拆掉一层",
            ["f(a:h(b:1), b:2)", "f(a:1, b:2)", "f(a:h(b:9), b:2)"],
            Some(92),
        ),
        (
            "各改一项",
            ["f(a:1, b:1)", "f(a:1, b:7)", "f(a:9, b:1)"],
            Some(97),
        ),
        (
            "一侧加项",
            [
                "ended(a:1, b:2)",
                "ended(a:1+1, b:2)",
                "ended(a:1, b:2, c:3)",
            ],
            Some(223),
        ),
    ]);
}

#[test]
fn a_field_keeps_the_value_written_for_it() {
    expressions(&[
        (
            "换位",
            [
                "sum(P { a: 1, b: 1 })",
                "sum(P { b: 1, a: 1 })",
                "sum(P { a: 9, b: 1 })",
            ],
            None,
        ),
        (
            "删去末尾",
            [
                "sum(P { a: 1 + 2, b: 1 + 2 })",
                "sum(P { b: 1 + 2, a: 1 + 2 })",
                "sum(P { a: 1, b: 1 + 2 })",
            ],
            None,
        ),
        (
            "补在末尾",
            [
                "sum(P { a: 1, b: 1 })",
                "sum(P { b: 1, a: 1 })",
                "sum(P { a: 1 + 2, b: 1 })",
            ],
            None,
        ),
        (
            "with",
            [
                "sum(P { a: 0, b: 0 } with { a: 1, b: 1 })",
                "sum(P { a: 0, b: 0 } with { b: 1, a: 1 })",
                "sum(P { a: 0, b: 0 } with { a: 9, b: 1 })",
            ],
            None,
        ),
        // 两侧在同一位置写下相同的字，结果恰好等于其中一侧，另一侧的改动却落了空。
        (
            "写下相同的值",
            [
                "sum(P { a: 1, b: 1 })",
                "sum(P { b: 2, a: 1 })",
                "sum(P { a: 2, b: 1 })",
            ],
            None,
        ),
        (
            "各改一项",
            [
                "sum(P { a: 1, b: 1 })",
                "sum(P { a: 1, b: 7 })",
                "sum(P { a: 9, b: 1 })",
            ],
            Some(97),
        ),
    ]);
}

#[test]
fn a_branch_keeps_the_result_written_for_its_pattern() {
    let arms = |cases: &[(&str, [&str; 3], Option<i64>)]| {
        for (what, sides, want) in cases {
            let sides = sides.map(|arms| {
                format!("module m : sim\n{FUNCTIONS}\nfn read()->i32 {{ all(fn(k:K)->i32 {{ match k {{ {arms} }} }}) }}\n")
            });
            check(what, sides, *want);
        }
    };
    let base = "K.A(x)=>1, K.B(x)=>1, K.C=>1";
    let edited = "K.A(x)=>9, K.B(x)=>1, K.C=>1";
    arms(&[
        ("换位", [base, "K.B(x)=>1, K.A(x)=>1, K.C=>1", edited], None),
        (
            "换位并改绑定名",
            [base, "K.B(y)=>1, K.A(y)=>1, K.C=>1", edited],
            None,
        ),
        (
            "换位并改通配符",
            [base, "K.B(_)=>1, K.A(_)=>1, K.C=>1", edited],
            None,
        ),
        // 没有负载的变体与绑定写法相同。
        (
            "无负载换位",
            [
                "K.C=>1, K.A(x)=>1, K.B(x)=>1",
                "K.A(x)=>1, K.C=>1, K.B(x)=>1",
                "K.C=>9, K.A(x)=>1, K.B(x)=>1",
            ],
            None,
        ),
        (
            "只改绑定名",
            [base, "K.A(y)=>1, K.B(x)=>1, K.C=>1", edited],
            Some(911),
        ),
        (
            "改成通配符",
            [base, "K.A(_)=>1, K.B(x)=>1, K.C=>1", edited],
            Some(911),
        ),
        (
            "各改一支",
            [base, "K.A(x)=>1, K.B(x)=>1, K.C=>7", edited],
            Some(917),
        ),
    ]);
}

#[test]
fn parentheses_comments_and_number_formats_do_not_hide_an_item() {
    expressions(&[
        // 单项括号不产生语法节点，写在括号外面的改动也属于这一项。
        (
            "实参括号",
            ["f(a:(1), b:(1))", "f(b:(1), a:(1))", "f(a:-(1), b:(1))"],
            None,
        ),
        (
            "两层括号",
            [
                "f(a:((1)), b:((1)))",
                "f(b:((1)), a:((1)))",
                "f(a:((1) + 2), b:((1)))",
            ],
            None,
        ),
        (
            "构造括号",
            [
                "sum(P { a: (1), b: (1) })",
                "sum(P { b: (1), a: (1) })",
                "sum(P { a: -(1), b: (1) })",
            ],
            None,
        ),
        (
            "with 括号",
            [
                "sum(P { a: 0, b: 0 } with { a: (1), b: (1) })",
                "sum(P { a: 0, b: 0 } with { b: (1), a: (1) })",
                "sum(P { a: 0, b: 0 } with { a: -(1), b: (1) })",
            ],
            None,
        ),
        (
            "括号不动",
            ["f(a:(1), b:(1))", "f(a:(1), b:(7))", "f(a:-(1), b:(1))"],
            Some(-3),
        ),
        // 只改注释不改变任何一项的值。
        (
            "只改注释",
            [
                "f(\na: // 甲\n1, b: 1 // 乙\n)",
                "f(\nb: // 甲\n1, a: 1 // 乙\n)",
                "f(\na: // 甲甲\n1, b: 1 // 乙乙\n)",
            ],
            Some(11),
        ),
    ]);
    let number = |arms: &str| {
        format!(
            "module m : sim\nfn pick(n:i32)->i32 {{ match n {{ {arms}, _=>0 }} }}\nfn read()->i32 {{ pick(1000)*10 + pick(2000) }}\n"
        )
    };
    let base = "1000=>1, 2000=>1";
    for (what, left, right, want) in [
        (
            "换写法并换位",
            "2_000=>1, 1_000=>1",
            "1000=>9, 2000=>1",
            None,
        ),
        (
            "只换写法",
            "1_000=>1, 2_000=>1",
            "1000=>9, 2000=>1",
            Some(91),
        ),
        (
            "分支括号",
            "2000=>(1), 1000=>(1)",
            "1000=>-(1), 2000=>(1)",
            None,
        ),
    ] {
        let base = match what {
            "分支括号" => "1000=>(1), 2000=>(1)",
            _ => base,
        };
        check(what, [base, left, right].map(number), want);
    }
}

#[test]
fn a_moved_statement_takes_its_own_edit_with_it() {
    let text = |lines: [&str; 3]| {
        format!(
            "module m : sim\nfn read()->i32 {{\n  var t = 1\n  {}\n  t\n}}\n",
            lines.join("\n  ")
        )
    };
    let (add, scale, last) = ("t += 1 * 1", "t = t * 1 + 1", "t += 1");
    check(
        "换位并改写",
        [
            text([add, scale, last]),
            text([scale, add, last]),
            text([add, "t = t * 1 + 5", last]),
        ],
        None,
    );
    check(
        "各改一条",
        [
            text([add, scale, last]),
            text(["t += 1 * 3", scale, last]),
            text([add, "t = t * 1 + 5", last]),
        ],
        Some(10),
    );
    // 双方改同一条语句的不同部分仍可合并。
    check(
        "改同一条",
        [
            text([add, scale, last]),
            text([add, "t = t * 2 + 1", last]),
            text([add, "t = t * 1 + 5", last]),
        ],
        Some(10),
    );
}

#[test]
fn a_statement_written_twice_does_not_hide_a_misplaced_edit() {
    let text = |lines: &[&str]| {
        format!(
            "module m : sim\nfn read()->i32 {{\n  var t = 2\n  {}\n  t\n}}\n",
            lines.join("\n  ")
        )
    };
    let (add, scale, last) = ("t = t + 1", "t = t * 1", "t = t + 9");
    // 末尾原来就有一条 `t = t + 9`，不能当作改写后的第一条。
    check(
        "改成已有的写法",
        [
            text(&[add, scale, last]),
            text(&[scale, add, last]),
            text(&[last, scale, last]),
        ],
        None,
    );
    // 同一函数体里另有双方都改过的语句时也一样。
    check(
        "另有同时改写的语句",
        [
            text(&[add, scale, last, "t = t * 1 + 5"]),
            text(&[scale, add, last, "t = t * 3 + 5"]),
            text(&[last, scale, last, "t = t * 1 + 7"]),
        ],
        None,
    );
    // 换位的两条只差末尾，改写接到另一条上时份数仍然够，原来的一条却还在。
    check(
        "原来的写法还在",
        [
            text(&["t = t + 1", "t = t + 1 + 9", "t = t * 5"]),
            text(&["t = t + 1 + 9", "t = t + 1", "t = t * 5"]),
            text(&["t = t * 2 + 1 + 9", "t = t + 1 + 9", "t = t * 5"]),
        ],
        None,
    );
    // 没有换位时，改成已有的写法仍可合并。另一侧可以改写或删去原有的那一条。
    for (what, left, want) in [
        ("各改一条", vec![add, "t = t * 3", last], 42),
        ("改写原有的一条", vec![add, scale, "t = t + 8"], 19),
        ("删去原有的一条", vec![add, scale], 11),
    ] {
        check(
            what,
            [
                text(&[add, scale, last]),
                text(&left),
                text(&[last, scale, last]),
            ],
            Some(want),
        );
    }
}

#[test]
fn reordering_does_not_remove_a_statement_kept_by_both_sides() {
    let branch = "if t > 1 { t += 1 } else { t -= 1 }";
    let add = "t = t * 1 + 1";
    let extra = "if t > 1 { t += 2 } else { t -= 2 }";
    let program = |lines: &[&str]| {
        format!(
            "module m : sim\nfn read()->i32 {{\n    var t = 0\n    {}\n    t\n}}\n",
            lines.join("\n    ")
        )
    };
    // 两侧都保留了两条赋值。按记号拼接会漏掉第二条，把 -2 变成 -3。
    check(
        "换位与首尾增删",
        [
            program(&[branch, branch, add, branch, add]),
            program(&[branch, add, branch, branch, add]),
            program(&[branch, add, branch, add, extra]),
        ],
        None,
    );
}

#[test]
fn an_insertion_next_to_a_run_may_also_be_a_rewritten_copy() {
    let add = "t = t * 1 + 1";
    let with_value = |lines: &[&str]| {
        format!(
            "module m : sim\nfn read()->i32 {{\n    var t = 2\n    {}\n    t\n}}\n",
            lines.join("\n    ")
        )
    };
    // 右侧既可能在末尾加了 +5，也可能在最前面加了一份原句并改写原来的第二条。
    // 左侧改的是原来的第一条。两个顺序各得 15 和 18，不能替作者选择。
    let scale = "t = t * 4 + 1";
    let more = "t = t * 1 + 5";
    check(
        "相同赋值旁边多了一条同类赋值",
        [
            with_value(&[add, add]),
            with_value(&[scale, add]),
            with_value(&[add, add, more]),
        ],
        None,
    );
}

#[test]
fn an_edit_to_one_of_several_identical_statements_is_not_moved_to_another() {
    let text = |lines: &[&str]| {
        format!(
            "module m : sim\nfn read()->i32 {{\n  var t = 2\n  {}\n  t\n}}\n",
            lines.join("\n  ")
        )
    };
    let cases = |cases: &[(&str, [&[&str]; 3], Option<i64>)]| {
        for (what, sides, want) in cases {
            check(what, sides.map(text), *want);
        }
    };
    let same = "if t > 1 { t += 1 } else { t -= 1 }";
    let (body, head) = (
        "if t > 1 { t += 2 } else { t -= 2 }",
        "if t > 4 { t += 1 } else { t -= 1 }",
    );
    // 左边可以是改写中间一份，也可以是在第一份后面插入一份、再删去第三份。按后一种读法，右边改的
    // 是插入那份后面的一份，两处改动不能拼进同一条语句。
    cases(&[(
        "双方都像改了中间一份",
        [
            &[same, same, same],
            &[same, body, same],
            &[same, head, same],
        ],
        None,
    )]);
    let (double, other) = ("t = t * 2", "t = t * 3");
    cases(&[
        (
            "两份中的同一份",
            [&[same, same], &[body, same], &[head, same]],
            None,
        ),
        // 左边也可以是在末尾插入、删去第一份，右边的改动就落在最前面。
        (
            "改末尾一份和中间一份",
            [
                &[same, same, same],
                &[same, same, body],
                &[same, head, same],
            ],
            None,
        ),
        // 右边也可以是在末尾插入、删去第一份，左边插入的就在剩下那份的前面。
        (
            "中间插入一条，改后一份",
            [&[same, same], &[same, double, same], &[same, head]],
            None,
        ),
    ]);
    // 份数变了的，合并文字时就找不到唯一的位置。
    let uneven: [(&str, [&[&str]; 3]); 4] = [
        (
            "删去一份，改中间一份",
            [&[same, same, same], &[same, same], &[same, head, same]],
        ),
        (
            "多写一份，改其中一份",
            [&[same, same], &[same, same, same], &[same, head]],
        ),
        (
            "删去一份，中间插入一条",
            [
                &[same, same, same],
                &[same, same],
                &[same, double, same, same],
            ],
        ),
        // 不相邻，但隔开它们的语句也重复，仍然分辨不出。
        (
            "成对重复",
            [
                &[same, double, same, double, same, double],
                &[same, double, same, double],
                &[same, double, head, double, same, double],
            ],
        ),
    ];
    for (what, sides) in uneven {
        let [base, left, right] = sides.map(|lines| files(text(lines)));
        let base = Release::compile_project(&base).unwrap();
        for (first, second) in [(&left, &right), (&right, &left)] {
            let current = derive(&base, first).unwrap();
            let error = current.merge_project(&base, second).unwrap_err();
            assert!(error.contains("有多个合并位置"), "{what}: {error}");
        }
    }
    // 前后有只出现一次的语句，或者无论怎样读结果都相同，照常合并。
    cases(&[
        (
            "隔开的同一份",
            [
                &[same, double, same, other, same],
                &[same, double, body, other, same],
                &[same, double, head, other, same],
            ],
            Some(25),
        ),
        (
            "隔开的两份",
            [
                &[same, double, same, other, same],
                &[body, double, same, other, same],
                &[same, double, head, other, same],
            ],
            Some(28),
        ),
        (
            "删去隔开的一份",
            [
                &[same, double, same],
                &[double, same],
                &[same, double, head],
            ],
            Some(3),
        ),
        (
            "相邻两份各改一份",
            [&[same, same], &[body, same], &[same, head]],
            Some(3),
        ),
        (
            "三份改头尾",
            [
                &[same, same, same],
                &[body, same, same],
                &[same, same, head],
            ],
            Some(6),
        ),
        (
            "一侧改重复的语句，另一侧改别处",
            [
                &[same, same, same, double],
                &[same, body, same, double],
                &[same, same, same, other],
            ],
            Some(18),
        ),
        (
            "在几份后面插入，改最后一份",
            [
                &[same, same, other],
                &[same, same, double, other],
                &[same, head, other],
            ],
            Some(12),
        ),
        (
            "双方写成一样的",
            [
                &[same, same, same, double],
                &[same, body, same, other],
                &[same, body, same, double, "t = t + 5"],
            ],
            Some(23),
        ),
        (
            "一侧删去一份，另一侧改别处",
            [
                &[same, same, same, double],
                &[same, same, double],
                &[same, same, same, other],
            ],
            Some(12),
        ),
        (
            "一侧多写一份，另一侧在后面加一条",
            [
                &[same, same, double],
                &[same, same, same, double],
                &[same, same, double, other],
            ],
            Some(30),
        ),
    ]);
}

#[test]
fn the_order_in_which_items_are_written_is_part_of_the_result() {
    // 实参按写下的次序求值，再按名字落到形参。
    let text = |call: &str| {
        format!(
            "module m : sim
var n:i32 = 0
fn tick()->i32 {{ n += 1; n }}
fn f(a:i32, b:i32)->i32 {{ a*10+b }}
fn g(x:i32, y:i32)->i32 {{ x }}
fn read()->i32 {{ n = 0; {call} }}
"
        )
    };
    let base = "f(a:g(x:tick(),y:tick()),b:g(x:tick(),y:tick()))";
    let outer = "f(b:g(x:tick(),y:tick()),a:g(x:tick(),y:tick()))";
    let inner = "f(a:g(y:tick(),x:tick()),b:g(x:tick(),y:tick()))";
    let other = "f(a:g(x:tick(),y:tick()),b:g(x:tick(),y:0))";
    check("外层和里层各自换位", [base, outer, inner].map(text), None);
    check("各改一项", [base, other, inner].map(text), Some(23));
}

#[test]
fn declarations_nobody_touched_do_not_conflict() {
    // 混写名字的调用和未命名的实现，在合并结果中的写法或编号与三份原文不同。
    let text = |first: &str, second: &str, left: &str, right: &str| {
        format!(
            "module m : sim
{first}interface S {{ fn get(self)->i32 }}
struct R {{ n:i32 }}
{second}impl S for R {{ fn get(self)->i32 {{ self.n }} }}
fn f(a:i32, b:i32)->i32 {{ a*10+b }}
fn mixed()->i32 {{ f(b:2, 1) }}
fn left()->i32 {{ {left} }}
fn right()->i32 {{ {right} }}
fn read()->i32 {{ mixed()*100 + left()*10 + right() + R{{n:0}}.get() }}
"
        )
    };
    let base = || text("", "", "0", "0");
    check(
        "各改一个函数",
        [base(), text("", "", "3", "0"), text("", "", "0", "4")],
        Some(1234),
    );
    check(
        "各在实现前加一个函数",
        [
            base(),
            text("fn one()->i32 { 1 }\n", "", "0", "0"),
            text("", "fn two()->i32 { 2 }\n", "0", "0"),
        ],
        Some(1200),
    );
    // 补丁中的 `linear` 记有行列，上面多出几行注释不算改写它。
    let text = |first: &str, second: &str| {
        [
            "module m : sim\nfn apply(n:i32)->i32 { n + 1 }\nfn read()->i32 { apply(1) }\n".into(),
            format!(
                "module math : sim
{first}fn double(n:i32)->i32 {{ n*2 }}
{second}patch once on m.apply {{ linear around(n) {{ #call double(#pass next(n)) }} }}
"
            ),
        ]
    };
    let files = |texts: [String; 2]| {
        let paths = [("m.fox", false), ("math.fox", true)].into_iter();
        let files = paths.zip(texts).map(|((path, is_mod), text)| SourceFile {
            path: path.into(),
            text,
            is_mod,
        });
        files.collect::<Vec<_>>()
    };
    let base = Release::compile_project(&files(text("", ""))).unwrap();
    let (left, right) = (files(text("// 一\n", "")), files(text("", "// 二\n")));
    for (first, second) in [(&left, &right), (&right, &left)] {
        let current = derive(&base, first).unwrap();
        let merged = current.merge_project(&base, second).unwrap();
        assert_eq!(run(&derive(&current, &merged).unwrap()), 4);
    }
}

#[test]
fn labels_and_parameters_of_functions_inside_a_body_are_followed_too() {
    expressions(&[
        (
            "标签换位",
            [
                "#x h(1) + #y h(1)*10",
                "#y h(1) + #x h(1)*10",
                "#x h(9) + #y h(1)*10",
            ],
            None,
        ),
        (
            "只改标签",
            [
                "#x h(1) + #y h(1)*10",
                "#z h(1) + #y h(1)*10",
                "#x h(9) + #y h(1)*10",
            ],
            Some(19),
        ),
    ]);
    // 默认值写在形参后面，同样不能接到另一个形参上。调用都写明名字，换序不改变它们的含义。
    let text = |params: &str| {
        format!(
            "module m : sim\nfn take({params})->i32 {{ a*10+b }}\nfn read()->i32 {{ take(a: 3) + take(b: 4) }}\n"
        )
    };
    let [base, left, right] = [
        "a:i32 = 1, b:i32 = 1",
        "b:i32 = 1, a:i32 = 1",
        "a:i32 = 9, b:i32 = 1",
    ]
    .map(|params| files(text(params)));
    let base = Release::compile_project(&base).unwrap();
    for (first, second) in [(&left, &right), (&right, &left)] {
        let current = derive(&base, first).unwrap();
        let error = current.merge_project(&base, second).unwrap_err();
        assert!(error.contains("m::take"), "{error}");
    }
    check(
        "各改一个默认值",
        [
            text("a:i32 = 1, b:i32 = 1"),
            text("a:i32 = 1, b:i32 = 7"),
            text("a:i32 = 9, b:i32 = 1"),
        ],
        Some(37 + 94),
    );
}
