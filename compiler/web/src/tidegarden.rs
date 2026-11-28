//! 《潮庭》表现层 `tidegarden.render` 里有返回值的外部函数。浏览器、Apple 外壳和命令行都登记它们。
//! 颜色是 (r, g, b) 三元组，页面按它填色；`fill_cell`、`panel_text` 没有返回值，记成请求交给页面。

use faux::code::{Float, Value};
use faux::vm::Native;

pub const NATIVES: &[(&str, Native)] = &[
    ("tidegarden.render.Color.rgb", |args| Some(Value::Tuple(args.to_vec()))),
    ("tidegarden.render.Color.mix", mix),
];

fn mix(args: &[Value]) -> Option<Value> {
    let [Value::Tuple(a), Value::Tuple(b), Value::Float(Float(ratio))] = args else { return None };
    let float = |value: &Value| match value {
        Value::Float(Float(x)) => *x,
        _ => 0.0,
    };
    Some(Value::Tuple(a.iter().zip(b).map(|(a, b)| Value::Float(Float(float(a) + (float(b) - float(a)) * ratio))).collect()))
}
