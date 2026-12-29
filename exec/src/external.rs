//! 同一外调名出现多个不兼容签名时，按名字分派的宿主不能猜测布局。
use crate::{
    abi::{Names, Ty},
    ir::{Op, Program},
};

#[derive(Clone, PartialEq, Eq)]
pub struct Signature {
    pub params: Vec<String>,
    pub result: String,
}

pub fn signatures(program: &Program) -> Names<Option<Signature>> {
    let mut signatures = Names::new();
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
                    .and_modify(|prior| {
                        if *prior != signature {
                            *prior = None;
                        }
                    })
                    .or_insert(signature);
            }
        }
    }
    signatures
}
