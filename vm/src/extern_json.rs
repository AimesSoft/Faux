//! 在宿主的 JSON 执行布局和快速后端的值之间转换同步回调。
//! 对名字及参数、结果出现歧义的声明，不能仅凭名字选择一种 ABI。
use crate::{
    ExternHandler,
    runtime::{pack, unpack},
};
use faux_exec::{
    abi::Names,
    check::fits,
    external::{Signature, signatures},
    ir::{Config, Program},
    reference,
};
use faux_runtime::RuntimeIds;
use serde_json::Value;
use std::sync::Arc;

pub struct JsonExtern {
    signatures: Names<Option<Signature>>,
    ids: RuntimeIds,
    config: Config,
}

impl JsonExtern {
    /// 须提供同一次装载产生的执行形和运行时编号。
    pub fn new(program: &Program, ids: &RuntimeIds) -> Self {
        Self {
            signatures: signatures(program),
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
        self.handler_with_layout_error(callback, |_| {})
    }

    /// 转换失败和宿主实际返回的故障须分开报告。重放时前者表示记录无法匹配。
    pub fn handler_with_layout_error(
        self: &Arc<Self>,
        callback: reference::ExternHandler,
        on_error: impl Fn(&str) + Send + Sync + 'static,
    ) -> ExternHandler {
        let codec = self.clone();
        Arc::new(move |entry, args| {
            let values = match codec.arguments(entry, args) {
                Ok(values) => values,
                Err(e) => {
                    on_error(&e);
                    return Some(Err(e));
                }
            };
            callback(entry, &values).map(|output| {
                let value = output?;
                let ty = &codec.signatures[entry].as_ref().unwrap().result;
                if !fits(&value, ty, &codec.config.layouts) {
                    let reason = format!("{entry} 返回值不合布局 {ty}");
                    on_error(&reason);
                    return Err(reason);
                }
                Ok(pack(&codec.ids, &value, &codec.config, ty))
            })
        })
    }
}
