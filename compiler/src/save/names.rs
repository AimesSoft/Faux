//! 早期存档只写声明的短名。程序以后可以在别的模块里新增同名类型，短名要按保存位置的
//! 声明类型补成全名，不能在全部声明中查找。执行形的读档用同样的规则。
//! 短名没有记下类型来自哪个模块。同一位置后来改用别的模块中同名的类型时，只能靠字段和
//! 取值校验发现，需要区分来源的程序应使用写全名的存档。
use super::*;
use crate::code::TimerSignature;

/// 组件的短名只与组件比较，同名的普通记录不参与。
pub(crate) fn find_component(code: &Program, name: &str) -> Result<Option<SymId>, String> {
    let components = || code.records.iter().filter(|(_, info)| info.component);
    let full = components().find(|(id, _)| code.qualified_names.get(id).is_some_and(|full| full == name));
    if let Some((id, _)) = full {
        return Ok(Some(*id));
    }
    let mut short = components().filter(|(_, info)| info.name == name);
    match (short.next(), short.next()) {
        (Some((id, _)), None) => Ok(Some(*id)),
        (Some(_), Some(_)) => Err(format!("组件短名 `{name}` 存在歧义")),
        // 写全名的普通记录由调用方报告。组件已撤下时，不改选后来同名的普通记录。
        (None, _) => {
            let full = |id: &&SymId| code.qualified_names.get(*id).is_some_and(|full| full == name);
            Ok(code.records.keys().find(full).copied())
        }
    }
}

/// 按选定的签名读出定时动作的实参，另给出告警和用到的最大编号。没有选中的签名不能
/// 影响恢复后的世界。
pub(super) fn timer_arguments(
    code: &Program,
    registries: &HashMap<SymId, Vec<(String, Value)>>,
    timer: &SavedTimer,
    signature: &TimerSignature,
) -> Result<(Vec<Value>, Vec<String>, u64), String> {
    let params = &signature.params;
    // 入队时已求出默认值。读档只检查实参，不调用当前版本的默认表达式。
    if params.len() != timer.args.len() {
        return Err(format!(
            "定时器动作 `{}` 参数数量不匹配：需要 {} 项，实际 {} 项",
            timer.func, params.len(), timer.args.len()
        ));
    }
    let (mut warnings, mut max_tag) = (vec![], 0);
    let mut args = Vec::with_capacity(params.len());
    for (index, (arg, ty)) in timer.args.iter().zip(params).enumerate() {
        let arg = qualified(code, arg, ty);
        let value = decode_value_inner(code, registries, &arg, &mut warnings, &mut max_tag)?;
        validate_value_type(code, &value, ty, &format!("{}[{index}]", timer.func))?;
        args.push(value);
    }
    Ok((args, warnings, max_tag))
}

/// 把 ty 处的值里的短名补成全名。类型不符的值保持原样，由解码和校验报告。
pub(super) fn qualified(code: &Program, value: &EncodedValue, ty: &Ty) -> EncodedValue {
    let mut value = value.clone();
    qualify(code, &mut value, ty);
    value
}

fn qualify(code: &Program, value: &mut EncodedValue, ty: &Ty) {
    let complete = |name: &mut String, short: &str, id: &SymId| {
        if name == short && let Some(full) = code.qualified_names.get(id) {
            name.clone_from(full);
        }
    };
    match (value, ty) {
        (EncodedValue::Record { name, fields }, Ty::Record(id)) => {
            let info = &code.records[id];
            complete(name, &info.name, id);
            let types = code.field_types.get(id);
            for (field, value) in fields {
                let at = info.fields.iter().position(|known| known == field);
                if let Some(ty) = at.and_then(|at| types?.get(at)) {
                    qualify(code, value, ty);
                }
            }
        }
        (EncodedValue::Variant { enum_name, variant, args, .. }, Ty::Enum(id)) => {
            let (short, variants) = &code.enums[id];
            complete(enum_name, short, id);
            let at = variants.iter().position(|known| known == variant);
            let types = at.and_then(|at| code.payload_types.get(id)?.get(at));
            // 单个元组参数可以按各项展开保存，与解码的规则相同。
            let types = match types.map(Vec::as_slice) {
                Some([Ty::Tuple(items)]) if args.len() > 1 => items,
                types => types.unwrap_or_default(),
            };
            for (value, ty) in args.iter_mut().zip(types) {
                qualify(code, value, ty);
            }
        }
        (EncodedValue::Array { items, .. }, Ty::Array(ty) | Ty::FixedArray(ty, _)) => {
            items.iter_mut().for_each(|(_, value)| qualify(code, value, ty));
        }
        (EncodedValue::Tuple(items), Ty::Tuple(types)) => {
            for (value, ty) in items.iter_mut().zip(types) {
                qualify(code, value, ty);
            }
        }
        (EncodedValue::Optional(Some(value)), Ty::Optional(ty)) => qualify(code, value, ty),
        (EncodedValue::Map { entries, .. }, Ty::Map(key, ty) | Ty::OrderedMap(key, ty)) => {
            for (name, value) in entries {
                qualify(code, name, key);
                qualify(code, value, ty);
            }
        }
        (EncodedValue::Set { items, .. }, Ty::Set(ty)) => {
            items.iter_mut().for_each(|value| qualify(code, value, ty));
        }
        // 捕获的类型由函数值的目标决定，保存位置的类型里看不到。
        (EncodedValue::Function { target, types, captures, .. }, Ty::Function { .. }) => {
            if let Ok(signature) = closure::signature(code, target, types, None) {
                for (value, ty) in captures.iter_mut().zip(&signature.captures) {
                    qualify(code, value, ty);
                }
            }
        }
        _ => {}
    }
}
