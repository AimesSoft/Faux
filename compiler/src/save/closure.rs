//! v1 的源码闭包与执行形闭包只在同一套制品间互读。
use super::*;
use crate::core::Ty as Wire;
use sha2::{Digest, Sha256};

/// 两端共享的闭包程序身份。仅目标名和捕获布局相同不代表回调仍属于同一版本。
pub fn closure_origin(artifacts: &[crate::core::Artifact], mods: &[String]) -> String {
    let mut hash = Sha256::new();
    serde_json::to_writer(&mut hash, &("faux-closures.1", artifacts, mods)).unwrap();
    format!("{:x}", hash.finalize())
}

pub(crate) fn source_origin(program: &crate::resolve::Program, mods: &[String]) -> String {
    let mut hash = Sha256::new();
    serde_json::to_writer(&mut hash, &("faux-source-closures.1", &program.files, mods)).unwrap();
    format!("{:x}", hash.finalize())
}

fn erase_escaping(ty: &mut Wire) {
    match ty {
        Wire::Fn(function) => {
            function.escaping = true;
            function.params.iter_mut().for_each(|param| erase_escaping(&mut param.ty));
            erase_escaping(&mut function.result);
        }
        Wire::App { head, arg } => { erase_escaping(head); erase_escaping(arg); }
        _ => (),
    }
}

/// v1 存档中的枚举名沿用递归抹去逃逸标记的旧格式。这个名字不能用作
/// 派发的签名：目标是否允许保存回调参数，必须按完整的嵌套类型核对。
pub fn layout(mut ty: Wire) -> String {
    erase_escaping(&mut ty);
    format!("$fn:{}", serde_json::to_string(&ty).unwrap())
}

pub(super) fn signature<'a>(
    code: &'a Program,
    target: &crate::core::Id,
    types: &[(String, crate::core::Ty)],
    expected: Option<&Ty>,
) -> Result<&'a crate::code::ClosureSignature, String> {
    code.closure_signatures.get(target)
        .filter(|_| code.closures.contains_key(target))
        .and_then(|signatures| signatures.iter().find(|sig| {
            sig.types == types && expected.is_none_or(|ty| match (&sig.ty, ty) {
                // 与检查器的 expect 一致：可以多活一段时间的函数也可以只用一次。
                (Ty::Function { params, result, sim, escaping: true },
                 Ty::Function { params: other, result: out, sim: effects, escaping: false }) =>
                    params == other && result == out && sim == effects,
                _ => ty == &sig.ty,
            })
        }))
        .ok_or_else(|| format!("当前程序中没有匹配的函数值目标和签名 `{}::{}`", target.pkg, target.key_name()))
}

pub(super) fn validate(code: &Program, value: &Value, expected: Option<&Ty>, context: &str) -> Result<(), String> {
    let Value::Function { origin, target, types, captures } = value else {
        return Err(format!("`{context}` 期望函数值"));
    };
    if origin != &code.closure_origin {
        return Err(format!("`{context}` 函数值的程序版本不匹配"));
    }
    let sig = signature(code, target, &types.0, expected)?;
    if captures.len() != sig.captures.len() {
        return Err(format!("`{context}` 函数值的捕获数量不符"));
    }
    for (item, ty) in captures.iter().zip(&sig.captures) {
        validate_value_type(code, item, ty, context)?;
    }
    Ok(())
}

// 对应执行形的 indirect_environment。含函数值的捕获需要一层间接记录，
// 注册表编号只保存键，不递归进入登记项。
fn indirect(code: &Program, captures: &[Ty]) -> bool {
    let mut pending = captures.iter().collect::<Vec<_>>();
    let mut seen = BTreeSet::new();
    while let Some(ty) = pending.pop() {
        match ty {
            Ty::Function { .. } => return true,
            Ty::Record(id) if seen.insert(id) => pending.extend(&code.field_types[id]),
            Ty::Enum(id) if seen.insert(id) => pending.extend(code.payload_types[id].iter().flatten()),
            Ty::Array(item) | Ty::Optional(item) | Ty::Set(item) | Ty::FixedArray(item, _) => pending.push(item),
            Ty::Map(k, v) | Ty::OrderedMap(k, v) => { pending.push(k); pending.push(v); }
            Ty::Tuple(items) => pending.extend(items),
            _ => (),
        }
    }
    false
}

pub(super) fn execution(
    code: &Program,
    registries: &HashMap<SymId, Vec<(String, Value)>>,
    origin: &Option<String>,
    layout: &str,
    variant: &str,
    args: &[EncodedValue],
    warnings: &mut Vec<String>,
    max_tag: &mut u64,
) -> Result<Value, String> {
    if origin.as_deref() != Some(&code.closure_origin) {
        return Err("函数值缺少来源或程序版本不匹配".into());
    }
    let (target, signature) = code.closure_signatures.iter().find_map(|(id, signatures)| {
        if !code.closures.contains_key(id) { return None; }
        let key = format!("{}::{}", id.pkg, id.key_name());
        let sig = signatures.iter().find(|sig| {
            sig.layout == layout && specialized_name(&key, &sig.types) == variant
        })?;
        Some((id, sig))
    }).ok_or_else(|| format!("没有与执行形匹配的函数值目标和签名 `{variant}`"))?;
    let mut captures = Vec::with_capacity(signature.captures.len());
    if signature.captures.is_empty() {
        if !args.is_empty() { return Err(format!("函数值 `{variant}` 不接受捕获")); }
    } else {
        let [arg] = args else { return Err(format!("函数值 `{variant}` 需要一份捕获记录")); };
        let record = if indirect(code, &signature.captures) {
            let EncodedValue::Array { items, .. } = arg else { return Err("缺少间接闭包环境".into()); };
            let [(_, record)] = items.as_slice() else { return Err("闭包环境只能有一份记录".into()); };
            record
        } else { arg };
        let EncodedValue::Record { name, fields } = record else { return Err("缺少闭包捕获记录".into()); };
        let expected = format!("$captures:{}", variant.replacen("::", ".", 1));
        if name != &expected || fields.len() != signature.captures.len() {
            return Err(format!("函数值 `{variant}` 的捕获记录不匹配"));
        }
        for (index, ((key, raw), ty)) in fields.iter().zip(&signature.captures).enumerate() {
            if key != &format!("capture{index}") {
                return Err(format!("函数值 `{variant}` 的捕获位置不符"));
            }
            let value = decode_value_inner(code, registries, raw, warnings, max_tag)?;
            validate_value_type(code, &value, ty, key)?;
            captures.push(value);
        }
    }
    Ok(Value::Function {
        origin: code.closure_origin.clone(),
        target: target.clone(),
        types: FunctionTypes(signature.types.clone()),
        captures,
    })
}
