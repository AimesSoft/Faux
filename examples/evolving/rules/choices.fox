module actions : sim
use rules.rule

fn count(n: i32) -> i32 { n * 2 }
rule repeat(n: i32) -> i32 { #seed count(n) }

fn apply(n: i32) -> i32 { repeat(n) }

fn present() -> i32 {
    if let key = #choice rules.Rules.bonus? { 1 } else { 0 }
}

fn dispatch(n: i32) -> i32 {
    if let key = rules.Rules.bonus? {
        return rules.Rules[key].run(n)
    }
    repeat(n)
}
