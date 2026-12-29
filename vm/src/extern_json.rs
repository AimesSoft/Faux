//! 在宿主的 JSON 执行布局和快速后端的值之间转换同步回调。
//! 对名字及参数、结果出现歧义的声明，不能仅凭名字选择一种 ABI。
use crate::{
    ExternHandler,
    runtime::{pack, unpack},
};
use faux_exec::{
    abi::Names,
    check::fits,
    external::{Signature, TypedHandler, overloads},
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
        result: Option<&str>,
    ) -> Result<(Vec<Value>, &Signature), String> {
        let signature = self
            .signatures
            .get(entry)
            .and_then(|signatures| match (params, result) {
                (Some(params), Some(result)) => signatures
                    .iter()
                    .find(|sig| sig.params == params && sig.result == result),
                (Some(params), None) => {
                    let mut matches = signatures.iter().filter(|sig| sig.params == params);
                    let signature = matches.next()?;
                    matches.next().is_none().then_some(signature)
                }
                (None, result) => match &signatures[..] {
                    [single] if result.is_none_or(|ty| single.result == ty) => Some(single),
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
        let result = (!request.result.is_empty()).then_some(request.result.as_ref());
        let (args, signature) = self.arguments(&request.call, &request.args, params, result)?;
        Ok(reference::HostRequest {
            call: request.call.clone(),
            args,
            params: if params.is_some() {
                request.params.clone()
            } else {
                signature.params.clone().into()
            },
            result: signature.result.clone(),
        })
    }

    fn result(&self, entry: &str, ty: &str, value: Value) -> Result<faux_runtime::Value, String> {
        if !fits(&value, ty, &self.config.layouts) {
            return Err(format!("{entry} 返回值不合布局 {ty}"));
        }
        Ok(pack(&self.ids, &value, &self.config, ty))
    }

    /// 同步调用从入口桥借用参数与结果布局。按调用点解码后，宿主仍只收普通 JSON。
    pub fn typed_handler(
        self: &Arc<Self>,
        callback: TypedHandler<Value>,
    ) -> TypedHandler<faux_runtime::Value> {
        self.typed_handler_with_layout_error(callback, |_| {})
    }

    pub fn typed_handler_with_layout_error(
        self: &Arc<Self>,
        callback: TypedHandler<Value>,
        on_error: impl Fn(&str) + Send + Sync + 'static,
    ) -> TypedHandler<faux_runtime::Value> {
        let codec = self.clone();
        Arc::new(move |site, args| {
            let (values, _) =
                match codec.arguments(site.name, args, Some(site.params), Some(site.result)) {
                    Ok(values) => values,
                    Err(error) => {
                        on_error(&error);
                        return Some(Err(error));
                    }
                };
            callback(site, &values).map(|output| {
                codec
                    .result(site.name, site.result, output?)
                    .inspect_err(|reason| on_error(reason))
            })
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
            let (values, signature) = match codec.arguments(entry, args, None, None) {
                Ok(values) => values,
                Err(e) => {
                    on_error(&e);
                    return Some(Err(e));
                }
            };
            callback(entry, &values).map(|output| {
                codec
                    .result(entry, &signature.result, output?)
                    .inspect_err(|reason| on_error(reason))
            })
        })
    }
}
