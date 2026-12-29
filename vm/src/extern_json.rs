//! 在宿主的 JSON 执行布局和快速后端的值之间转换同步回调。
//! 对名字及参数、结果出现歧义的声明，不能仅凭名字选择一种 ABI。
use crate::{
    ExternHandler,
    runtime::{pack, unpack},
};
use faux_exec::{
    abi::Names,
    check::fits,
    external::{Signature, overloads},
    ir::{Config, Program},
    reference,
};
use faux_runtime::RuntimeIds;
use serde_json::Value;
use std::sync::Arc;

pub struct JsonExtern {
    signatures: Names<Vec<Signature>>,
    ids: RuntimeIds,
    config: Config,
}

impl JsonExtern {
    /// 须提供同一次装载产生的执行形和运行时编号。
    pub fn new(program: &Program, ids: &RuntimeIds) -> Self {
        Self {
            signatures: overloads(program),
            ids: ids.clone(),
            config: program.config.clone(),
        }
    }

    fn arguments(
        &self,
        entry: &str,
        args: &[faux_runtime::Value],
        params: Option<&[String]>,
    ) -> Result<(Vec<Value>, &Signature), String> {
        let signature = self
            .signatures
            .get(entry)
            .and_then(|signatures| match params {
                Some(params) => signatures.iter().find(|sig| sig.params == params),
                None => match &signatures[..] {
                    [single] => Some(single),
                    _ => None,
                },
            })
            .ok_or_else(|| format!("外部声明 {entry} 缺少唯一的调用布局"))?;
        if args.len() != signature.params.len() {
            return Err(format!("{entry} 参数个数不符"));
        }
        Ok((
            args.iter()
                .zip(&signature.params)
                .map(|(v, ty)| unpack(&self.ids, v, &self.config, ty))
                .collect(),
            signature,
        ))
    }

    pub fn request(&self, request: &crate::HostRequest) -> Result<reference::HostRequest, String> {
        // 老请求可能只携带参数值。这种情况下仍须有唯一的签名。
        let params = (request.args.is_empty() || !request.params.is_empty())
            .then_some(request.params.as_ref());
        let (args, signature) = self.arguments(&request.call, &request.args, params)?;
        Ok(reference::HostRequest {
            call: request.call.clone(),
            args,
            params: if params.is_some() {
                request.params.clone()
            } else {
                signature.params.clone().into()
            },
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
            let (values, signature) = match codec.arguments(entry, args, None) {
                Ok(values) => values,
                Err(e) => {
                    on_error(&e);
                    return Some(Err(e));
                }
            };
            callback(entry, &values).map(|output| {
                let value = output?;
                let ty = &signature.result;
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
