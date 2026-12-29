//! 在宿主的 JSON 执行布局和快速后端的值之间转换同步回调。
//! 对名字及参数、结果出现歧义的声明，不能仅凭名字选择一种 ABI。
use crate::{
    ExternHandler,
    runtime::{pack, unpack},
};
use faux_exec::{
    abi::{Names, Ty},
    check::fits,
    ir::{Config, Op, Program},
    reference,
};
use faux_runtime::RuntimeIds;
use serde_json::Value;
use std::sync::Arc;

#[derive(PartialEq)]
struct Signature {
    params: Vec<String>,
    result: String,
}

pub struct JsonExtern {
    signatures: Names<Option<Signature>>,
    ids: RuntimeIds,
    config: Config,
}

impl JsonExtern {
    /// 须提供同一次装载产生的执行形和运行时编号。
    pub fn new(program: &Program, ids: &RuntimeIds) -> Self {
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
        Self {
            signatures,
            ids: ids.clone(),
            config: program.config.clone(),
        }
    }

    fn arguments(&self, entry: &str, args: &[faux_runtime::Value]) -> Result<Vec<Value>, String> {
        let signature = self
            .signatures
            .get(entry)
            .and_then(Option::as_ref)
            .ok_or_else(|| format!("外部声明 {entry} 缺少唯一的调用布局"))?;
        if args.len() != signature.params.len() {
            return Err(format!("{entry} 参数个数不符"));
        }
        Ok(args
            .iter()
            .zip(&signature.params)
            .map(|(v, ty)| unpack(&self.ids, v, &self.config, ty))
            .collect())
    }

    pub fn request(&self, request: &crate::HostRequest) -> Result<reference::HostRequest, String> {
        Ok(reference::HostRequest {
            call: request.call.clone(),
            args: self.arguments(&request.call, &request.args)?,
        })
    }

    pub fn handler(self: &Arc<Self>, callback: reference::ExternHandler) -> ExternHandler {
        let codec = self.clone();
        Arc::new(move |entry, args| {
            let values = match codec.arguments(entry, args) {
                Ok(values) => values,
                Err(e) => return Some(Err(e)),
            };
            callback(entry, &values).map(|output| {
                let value = output?;
                let ty = &codec.signatures[entry].as_ref().unwrap().result;
                if !fits(&value, ty, &codec.config.layouts) {
                    return Err(format!("{entry} 返回值不合布局 {ty}"));
                }
                Ok(pack(&codec.ids, &value, &codec.config, ty))
            })
        })
    }
}
