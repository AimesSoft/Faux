//! 源码执行和装载时按外部声明的协议识别标准操作。名字只用来选协议，
//! 允许调用者重命名形参与类型参数，传递方式与类型必须相同。
use crate::ast::{self, Claim, RoutineKind};
use crate::core::{Decl, Generic, GenericKind, Interface, Kind, Mode, Ty};
use crate::resolve::{Program, Resolution, SymId};
use crate::types::Signatures;

fn pure(module: &str, name: &str) -> Option<bool> {
    match module {
        "std.shell" if matches!(name, "SaveSlot.custom" | "save_ticket" | "write_save") => {
            Some(false)
        }
        "std.core" => Some(name != "print"),
        "std.io" | "std.tasks" | "std.program" => Some(false),
        "std.bits" | "std.text" => Some(true),
        _ => None,
    }
}

// 效果摘要包含后加的通知，不能用它反推外部声明上写的 pure 和 touches。
pub(crate) fn effects(module: &str, name: &str, source: &ast::Decl) -> Option<bool> {
    let ast::DeclKind::Routine(routine) = &source.kind else {
        return None;
    };
    if !source.external || routine.flavor != RoutineKind::Fn || routine.body.is_some() {
        return None;
    }
    let expected = pure(module, name)?;
    let mut pure = false;
    for claim in &routine.claims {
        match claim {
            Claim::NoSuspend => (),
            Claim::Pure => pure = true,
            Claim::Touches(_) => return Some(false),
        }
    }
    Some(pure == expected)
}

pub fn compatible_effects(decl: &Decl) -> bool {
    if decl.kind != Kind::Function
        || decl.id.derivation().is_some()
        || decl.body.is_some()
        || !decl.api.captures.is_empty()
    {
        return false;
    }
    let Some(expected) = pure(&decl.id.pkg, &decl.id.name) else {
        return false;
    };
    // 输出和写盘一定有外部效果，不能在纯函数承诺下执行。
    if !expected && decl.effects.external == Some(false) {
        return false;
    }
    // 老的独立模块只有效果摘要。最早的模块连 external 位也没有。
    decl.standard_effects.unwrap_or_else(|| {
        decl.effects
            .external
            .is_none_or(|external| external != expected)
    })
}

pub fn provides<'a>(decl: &Decl, lookup: impl Fn(&crate::core::Id) -> Option<&'a Decl>) -> bool {
    compatible_effects(decl)
        && signature(
            &decl.id.pkg,
            &decl.id.name,
            &decl.generics,
            &decl.api,
            |id| {
                lookup(id).is_some_and(|iface| {
                    iface.kind == Kind::Interface
                        && iface.members.is_empty()
                        && iface.assoc.as_ref().is_none_or(Vec::is_empty)
                })
            },
        )
}

pub(crate) fn source(
    program: &Program,
    resolution: &Resolution,
    signatures: &Signatures,
    id: SymId,
) -> bool {
    let symbol = &resolution.symbols[id.0];
    let decl = &program.files[symbol.file].1.decls[symbol.decl];
    if effects(&symbol.module, &symbol.name, decl) != Some(true) {
        return false;
    }
    let sig = &signatures.routines[&id];
    let generics =
        crate::emit::core_generics(resolution, &sig.generics, &sig.const_generics, &sig.bounds);
    signature(
        &symbol.module,
        &symbol.name,
        &generics,
        &crate::emit::signature_api(resolution, sig),
        |id| {
            program.files[symbol.file].1.decls.iter().any(|d| {
                let ast::DeclKind::Interface {
                    name,
                    methods,
                    assoc,
                } = &d.kind
                else {
                    return false;
                };
                name == &id.name && methods.is_empty() && assoc.is_empty()
            })
        },
    )
}

fn signature(
    module: &str,
    name: &str,
    generics: &[Generic],
    api: &Interface,
    marker: impl Fn(&crate::core::Id) -> bool,
) -> bool {
    use Mode::{Inout, Ref, Val};
    let prim = |name: &str| Ty::Prim { name: name.into() };
    let var = |name: &str| Ty::Var { name: name.into() };
    let app = |head: Ty, arg: Ty| Ty::App {
        head: Box::new(head),
        arg: Box::new(arg),
    };
    let array = |ty| app(prim("array"), ty);
    let optional = |ty| app(prim("optional"), ty);
    let accepts = |args: &[(Mode, Ty)], result: Ty| {
        api.result == result
            && api.params.len() == args.len()
            && api
                .params
                .iter()
                .zip(args)
                .all(|(p, (mode, ty))| &p.mode == mode && &p.ty == ty)
    };
    let text = prim("text");
    let int = prim("i32");
    let fix = prim("fix");
    let boolean = prim("bool");
    match (module, name, generics) {
        ("std.core", "print", []) => accepts(&[(Val, text)], prim("unit")),
        ("std.core", "floor" | "sin_turns" | "cos_turns", []) => {
            accepts(&[(Val, fix.clone())], fix)
        }
        ("std.core", "text_len", []) => accepts(&[(Val, text)], int),
        ("std.core", "text_take" | "text_drop", []) => {
            accepts(&[(Val, text.clone()), (Val, int)], text)
        }
        ("std.core", "text_contains", []) => accepts(&[(Val, text.clone()), (Val, text)], boolean),
        ("std.bits", "fix_to_bits", []) => accepts(&[(Val, fix)], prim("i64")),
        ("std.bits", "fix_from_bits", []) => accepts(&[(Val, prim("i64"))], fix),
        ("std.text", "Text.codes", []) => accepts(&[(Val, text)], array(int)),
        ("std.text", "text_from_codes", []) => accepts(&[(Val, array(int))], text),
        (
            "std.bits",
            "bit_and" | "bit_or" | "bit_xor",
            [
                Generic::Declared {
                    name,
                    kind: GenericKind::Type { bounds },
                },
            ],
        ) => {
            matches!(bounds.as_slice(), [id] if id.pkg == "std.bits" && id.name == "Bits" && id.derivation().is_none() && marker(id))
                && accepts(&[(Val, var(name)), (Val, var(name))], var(name))
        }
        ("std.core", op, [Generic::Plain(name)]) => {
            let t = || var(name);
            let set = || app(prim("set"), t());
            match op {
                "abs" => accepts(&[(Val, t())], t()),
                "min" | "max" => accepts(&[(Val, t()), (Val, t())], t()),
                "clamp" => accepts(&[(Val, t()), (Val, t()), (Val, t())], t()),
                "format" => accepts(&[(Val, t()), (Val, int)], text),
                "Array.len" => accepts(&[(Ref, array(t()))], int),
                "Array.first" => accepts(&[(Ref, array(t()))], optional(t())),
                "Array.contains" => accepts(&[(Ref, array(t())), (Val, t())], boolean),
                "Array.push" => accepts(&[(Inout, array(t())), (Val, t())], prim("unit")),
                "Array.pop" => accepts(&[(Inout, array(t()))], optional(t())),
                "Array.clear" => accepts(&[(Inout, array(t()))], prim("unit")),
                "Set.insert" | "Set.remove" => accepts(&[(Inout, set()), (Val, t())], boolean),
                "Set.has" => accepts(&[(Ref, set()), (Val, t())], boolean),
                "Set.len" => accepts(&[(Ref, set())], int),
                _ => false,
            }
        }
        ("std.core", op, [Generic::Plain(k), Generic::Plain(v)]) if k != v => {
            let Some((family, method)) = op.split_once('.') else {
                return false;
            };
            let head = match family {
                "Map" => prim("map"),
                "OrderedMap" => prim("orderedMap"),
                _ => return false,
            };
            let table = app(app(head, var(k)), var(v));
            match method {
                "has" => accepts(&[(Ref, table), (Val, var(k))], boolean),
                "remove" => accepts(&[(Inout, table), (Val, var(k))], optional(var(v))),
                "len" => accepts(&[(Ref, table)], int),
                _ => false,
            }
        }
        _ => false,
    }
}
