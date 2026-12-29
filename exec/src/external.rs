//! 同一外调名出现多个不兼容签名时，按名字分派的宿主不能猜测布局。
use crate::{
    abi::{Names, Ty},
    ir::{Op, Program},
};

use std::sync::Arc;

/// 实际进入宿主时的执行布局。参数和结果均来自当前调用点的已检查槽。
#[derive(Clone, Copy)]
pub struct Call<'a> {
    pub name: &'a str,
    pub params: &'a [String],
    pub result: &'a str,
}

pub type Handler<T> = Arc<dyn Fn(&str, &[T]) -> Option<Result<T, String>> + Send + Sync>;
pub type TypedHandler<T> = Arc<dyn Fn(Call<'_>, &[T]) -> Option<Result<T, String>> + Send + Sync>;

pub fn by_name<T: 'static>(handler: Handler<T>) -> TypedHandler<T> {
    Arc::new(move |site, args| handler(site.name, args))
}

#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Signature {
    pub params: Vec<String>,
    pub result: String,
}

impl Signature {
    pub fn matches(&self, call: Call<'_>) -> bool {
        self.params == call.params && self.result == call.result
    }
}

pub fn signatures(program: &Program) -> Names<Option<Signature>> {
    overloads(program)
        .into_iter()
        .map(|(name, mut group)| {
            let unique = if group.len() == 1 { group.pop() } else { None };
            (name, unique)
        })
        .collect()
}

/// 一个泛型外调可有多个具体调用形。缺少类型信息时不允许从其余调用猜测。
pub fn overloads(program: &Program) -> Names<Vec<Signature>> {
    let mut signatures: Names<Vec<Signature>> = Names::new();
    for region in program.regions.values() {
        let layout = |id: &String| {
            let ty = region.header.slots.get(id).or_else(|| {
                region
                    .header
                    .signature
                    .params
                    .iter()
                    .find(|(key, _)| key == id)
                    .map(|(_, ty)| ty)
            });
            if let Some(Ty::Value(name)) = ty {
                Some(name.clone())
            } else {
                None
            }
        };
        for step in &region.steps {
            if let Op::ExternCall(dst, entry, args, _) = &step.op {
                let signature = layout(dst).and_then(|result| {
                    Some(Signature {
                        params: args.iter().map(layout).collect::<Option<Vec<_>>>()?,
                        result,
                    })
                });
                signatures
                    .entry(entry.clone())
                    .and_modify(|group| match &signature {
                        Some(sig) if !group.is_empty() && !group.contains(sig) => {
                            group.push(sig.clone())
                        }
                        None => group.clear(),
                        _ => {}
                    })
                    .or_insert_with(|| signature.into_iter().collect());
            }
        }
    }
    signatures
}
