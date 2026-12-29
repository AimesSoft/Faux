//! 复制普通值，按执行布局把其中的函数换成实例私有的编号。
//! 编号不在进程内重用。原环境留在注册表中，释放前阻止发布。
use super::{Activity, Error, Hold, Lease, Loaded};
use faux_exec::{
    abi::{Layout, Names, Ty},
    external::{self, Signature},
    model::Projection,
    reference::ExternHandler,
};
use serde_json::{Value, json};
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    fmt::Display,
    ops::ControlFlow,
    sync::{Arc, Mutex},
};

/// 只沿实际值的分支寻找函数。路径留在调用栈上，找到闭包时才格式化。
/// 迁移预检报告同一个根中的所有旧环境。
pub(super) fn visit<State: Copy>(
    layouts: &Names<Layout>,
    ty: &str,
    value: &Value,
    path: &dyn Display,
    state: State,
    descend: &impl Fn(State, &str, Option<&str>) -> Option<State>,
    found: &mut impl FnMut(&dyn Display, &Value) -> ControlFlow<()>,
) -> ControlFlow<()> {
    if ty.starts_with("$fn:") {
        return found(path, value);
    }
    let mut child = |key: &dyn Display, member: Option<&str>, t: &str, item: &Value| {
        let Some(next) = descend(state, ty, member) else {
            return ControlFlow::Continue(());
        };
        visit(
            layouts,
            t,
            item,
            &format_args!("{path}.{key}"),
            next,
            descend,
            found,
        )
    };
    match (&layouts[ty], value) {
        (Layout::Array(t) | Layout::FixedArray(t, _), Value::Array(items)) => {
            for (i, item) in items.iter().enumerate() {
                child(&i, None, t, item)?;
            }
        }
        (Layout::Map(_, t), Value::Object(items)) => {
            for (key, item) in items {
                child(key, None, t, item)?;
            }
        }
        (Layout::Record(fields), Value::Object(items)) => {
            for (key, t) in fields {
                if let Some(item) = items.get(key) {
                    child(key, Some(key), t, item)?;
                }
            }
        }
        (Layout::Sum(tags), Value::Object(items)) => {
            for (key, item) in items {
                if let Some(t) = tags.get(key) {
                    child(key, Some(key), t, item)?;
                }
            }
        }
        _ => (),
    }
    ControlFlow::Continue(())
}

/// 各类宿主引用共享同一编号空间，避免异类引用或其他实例误用。
pub fn reference_id() -> Result<u64, Error> {
    faux_exec::operation::reference_id().map_err(Error::Failed)
}

struct Bound {
    ty: String,
    value: Value,
    _lease: Lease,
}

pub struct Closures {
    activity: Arc<Activity>,
    paths: Arc<Names<Layout>>,
    external: Arc<Names<Option<Signature>>>,
    values: Arc<Mutex<BTreeMap<u64, Bound>>>,
}

impl Closures {
    /// 从函数类型反查容器，递归类型也只处理一次。纯数据参数不需要复制或扫描。
    pub fn new(loaded: &Loaded, activity: Arc<Activity>) -> Self {
        let layouts = &loaded.program.config.layouts;
        let mut pending: Vec<_> = layouts.keys().filter(|ty| ty.starts_with("$fn:")).collect();
        let mut paths = Names::new();
        if !pending.is_empty() {
            let mut parents = BTreeMap::<_, Vec<_>>::new();
            for (name, layout) in layouts {
                match layout {
                    Layout::Array(child) | Layout::FixedArray(child, _) | Layout::Map(_, child) => {
                        parents.entry(child).or_default().push(name);
                    }
                    _ => {
                        for child in layout.member_types() {
                            parents.entry(child).or_default().push(name);
                        }
                    }
                }
            }
            let mut seen = BTreeSet::new();
            while let Some(ty) = pending.pop() {
                if seen.insert(ty) {
                    paths.insert(ty.clone(), layouts[ty].clone());
                    pending.extend(parents.remove(ty).unwrap_or_default());
                }
            }
        }
        let mut external = if paths.is_empty() {
            Names::new()
        } else {
            external::signatures(&loaded.program)
        };
        external.retain(|_, signature| {
            signature.as_ref().is_none_or(|sig| {
                paths.contains_key(&sig.result)
                    || sig.params.iter().any(|ty| paths.contains_key(ty))
            })
        });
        Self {
            activity,
            paths: Arc::new(paths),
            external: Arc::new(external),
            values: Arc::default(),
        }
    }

    pub fn ids(&self) -> Vec<u64> {
        self.values.lock().unwrap().keys().copied().collect()
    }

    /// 准备行为更新时，若只有参数、临时值或事件能携带函数，就不需要复制持久根。
    pub fn storage_can_hold_closures(&self, loaded: &Loaded) -> bool {
        let config = &loaded.program.config;
        !self.paths.is_empty()
            && config
                .resources
                .values()
                .map(|(t, _)| t)
                .chain(config.components.values())
                .any(|t| self.paths.contains_key(t))
    }

    pub fn release(&self, id: u64) -> Result<(), Error> {
        self.values
            .lock()
            .unwrap()
            .remove(&id)
            .map(drop)
            .ok_or(Error::Stale)
    }

    /// 位置跟随迁移后的根重新求布局。函数的封装边界不能当作普通和型拆开。
    pub fn projected<'a, 'p>(
        loaded: &'a Loaded,
        entity: Option<u64>,
        name: &str,
        path: impl IntoIterator<Item = &'p Projection>,
    ) -> Result<&'a str, Error> {
        let mut ty = Self::root_layout(loaded, entity.is_some(), name)
            .ok_or_else(|| Error::Failed(format!("位置不存在 {name}")))?;
        for step in path {
            if ty.starts_with("$fn:") {
                return Err(Error::Failed(format!("不能从 {name} 投影闭包的内部表示")));
            }
            ty = Self::child_layout(loaded, ty, step)
                .ok_or_else(|| Error::Failed(format!("无效的位置 {name}.{step:?}")))?;
        }
        Ok(ty)
    }

    pub(super) fn root_layout<'a>(
        loaded: &'a Loaded,
        installed: bool,
        name: &str,
    ) -> Option<&'a str> {
        let config = &loaded.program.config;
        if installed {
            config.components.get(name).map(String::as_str)
        } else {
            config.resources.get(name).map(|(ty, _)| ty.as_str())
        }
    }

    pub(super) fn child_layout<'a>(
        loaded: &'a Loaded,
        ty: &str,
        step: &Projection,
    ) -> Option<&'a str> {
        match (&loaded.program.config.layouts[ty], step) {
            (Layout::Record(fields), Projection::Field(k)) => fields.get(k),
            (Layout::Sum(tags), Projection::Case(k)) => tags.get(k),
            (Layout::Array(t) | Layout::FixedArray(t, _), Projection::Index(_))
            | (Layout::Map(_, t), Projection::Key(_)) => Some(t),
            _ => None,
        }.map(String::as_str)
    }

    /// 解引用复制的闭包独立于原句柄。租约仍保留复制时的实际安装、投影及子路径。
    pub fn copy_at<'a>(
        &self,
        loaded: &Loaded,
        entity: Option<u64>,
        name: &str,
        path: impl IntoIterator<Item = &'a Projection> + Clone,
        mut value: Value,
    ) -> Result<Value, Error> {
        let ty = Self::projected(loaded, entity, name, path.clone()).map_err(|_| Error::Stale)?;
        if self.paths.contains_key(ty) {
            let mut location = String::new();
            Activity::append_location(&mut location, entity, name, path);
            self.encode(&location, ty, &mut value)?;
        }
        Ok(value)
    }

    fn walk(
        &self,
        ty: &str,
        value: &mut Value,
        path: &dyn Display,
        f: &mut impl FnMut(&str, &mut Value, &dyn Display) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let Some(layout) = self.paths.get(ty) else {
            return Ok(());
        };
        if ty.starts_with("$fn:") {
            return f(ty, value, path);
        }
        // 缺失字段、额外分支和标量类型仍由执行器按原签名检查。
        match (layout, value) {
            (Layout::Array(t) | Layout::FixedArray(t, _), Value::Array(values)) => {
                for (i, v) in values.iter_mut().enumerate() {
                    self.walk(t, v, &format_args!("{path}[{i}]"), f)?;
                }
            }
            (Layout::Map(_, t), Value::Object(values)) => {
                for (k, v) in values {
                    self.walk(t, v, &format_args!("{path}[{k:?}]"), f)?;
                }
            }
            (Layout::Record(fields), Value::Object(values)) => {
                for (k, t) in fields.iter() {
                    if let Some(v) = values.get_mut(k) {
                        self.walk(t, v, &format_args!("{path}.{k}"), f)?;
                    }
                }
            }
            (Layout::Sum(cases), Value::Object(values)) => {
                for (k, v) in values {
                    if let Some(t) = cases.get(k) {
                        self.walk(t, v, &format_args!("{path}.{k}"), f)?;
                    }
                }
            }
            _ => (),
        }
        Ok(())
    }

    pub fn decode(&self, ty: &str, value: &mut Value) -> Result<(), Error> {
        self.walk(ty, value, &"", &mut |ty, v, _| {
            let id = v
                .as_object()
                .filter(|o| o.len() == 1)
                .and_then(|o| o.get("$closure"))
                .and_then(Value::as_u64)
                .ok_or_else(|| Error::Failed("函数参数需要本实例的闭包编号".into()))?;
            let values = self.values.lock().unwrap();
            let bound = values.get(&id).ok_or(Error::Stale)?;
            if bound.ty != ty {
                return Err(Error::Failed(format!("闭包 {id} 的签名不匹配")));
            }
            *v = bound.value.clone();
            Ok(())
        })
    }

    pub fn arguments<'a>(
        &self,
        loaded: &Loaded,
        name: &str,
        args: &'a [Value],
    ) -> Result<Cow<'a, [Value]>, Error> {
        let mut decoded = Cow::Borrowed(args);
        if !self.paths.is_empty()
            && !args.is_empty()
            && let Some(region) = loaded.program.regions.get(name)
        {
            for (i, (_, param)) in region
                .header
                .signature
                .params
                .iter()
                .take(args.len())
                .enumerate()
            {
                if let Ty::Value(ty) = param
                    && self.paths.contains_key(ty)
                {
                    self.decode(ty, &mut decoded.to_mut()[i])?;
                }
            }
        }
        Ok(decoded)
    }

    pub fn encode(&self, origin: &str, ty: &str, value: &mut Value) -> Result<(), Error> {
        self.issue(&origin, ty, value, &mut |_| {})
    }

    /// 复制状态给宿主时封装函数值。返回的编号与工作结果使用同一释放约定。
    pub fn export_snapshot(
        &self,
        loaded: &Loaded,
        resources: Names<Value>,
        entities: BTreeMap<u64, Names<Value>>,
    ) -> Result<Value, Error> {
        Self::snapshot(loaded, resources, entities, |name, ty, value| {
            self.encode(name, ty, value)
        })
    }

    /// 预演结束就丢弃隔离状态，既不交付捕获环境也不登记宿主租约。
    pub fn preview_snapshot(
        loaded: &Loaded,
        resources: Names<Value>,
        entities: BTreeMap<u64, Names<Value>>,
    ) -> Result<Value, Error> {
        let codec = Self::new(loaded, Arc::default());
        Self::snapshot(loaded, resources, entities, |name, ty, value| {
            codec.walk(ty, value, &name, &mut |_, v, _| {
                *v = json!({"$closure":null});
                Ok(())
            })
        })
    }

    fn snapshot(
        loaded: &Loaded,
        mut resources: Names<Value>,
        mut entities: BTreeMap<u64, Names<Value>>,
        mut encode: impl FnMut(&str, &str, &mut Value) -> Result<(), Error>,
    ) -> Result<Value, Error> {
        let config = &loaded.program.config;
        for (name, value) in &mut resources {
            encode(name, &config.resources[name].0, value)?;
        }
        for (id, installed) in &mut entities {
            for (name, value) in installed {
                encode(&format!("{id}.{name}"), &config.components[name], value)?;
            }
        }
        Ok(json!({"resources":resources,"entities":entities}))
    }

    fn issue(
        &self,
        origin: &dyn Display,
        ty: &str,
        value: &mut Value,
        track: &mut impl FnMut(u64),
    ) -> Result<(), Error> {
        self.walk(ty, value, origin, &mut |ty, v, path| {
            let id = reference_id()?;
            let name = v
                .as_object()
                .and_then(|o| o.keys().next())
                .map_or("?", String::as_str);
            let lease = self
                .activity
                .hold(Hold::Closure, format!("{path} → {id} → {name}"));
            let bound = Bound {
                ty: ty.to_owned(),
                value: v.take(),
                _lease: lease,
            };
            self.values.lock().unwrap().insert(id, bound);
            *v = json!({"$closure":id});
            track(id);
            Ok(())
        })
    }

    pub fn external(&self, name: &str) -> bool {
        self.external.contains_key(name)
    }

    pub fn request(&self, name: &str, args: &mut [Value]) -> Result<Vec<u64>, Error> {
        let Some(signature) = self.external.get(name) else {
            return Ok(vec![]);
        };
        let signature = signature
            .as_ref()
            .ok_or_else(|| Error::Failed(format!("外部声明 {name} 缺少唯一的调用布局")))?;
        self.issue_arguments(name, &signature.params, args)
    }

    /// 出箱记录自带执行点布局。同一外调名可以在不同工作中携带不同类型的闭包。
    pub fn queued(
        &self,
        request: &mut faux_exec::reference::HostRequest,
    ) -> Result<Vec<u64>, Error> {
        if !self.external(&request.call) {
            return Ok(vec![]);
        }
        self.issue_arguments(&request.call, &request.params, &mut request.args)
    }

    fn issue_arguments(
        &self,
        name: &str,
        params: &[String],
        args: &mut [Value],
    ) -> Result<Vec<u64>, Error> {
        if params.len() != args.len() {
            return Err(Error::Failed(format!("外部声明 {name} 参数个数不符")));
        }
        let mut ids = Vec::new();
        for (index, (ty, arg)) in params.iter().zip(args).enumerate() {
            self.issue(&format_args!("{name} 参数[{index}]"), ty, arg, &mut |id| {
                ids.push(id)
            })?;
        }
        Ok(ids)
    }

    /// 只按名称接入的旧接口仍要求唯一布局。
    pub fn callback(&self, handler: ExternHandler) -> ExternHandler {
        if self.external.is_empty() {
            return handler;
        }
        let typed = self.typed_callback(handler.clone());
        let signatures = self.external.clone();
        Arc::new(move |name, args| {
            match signatures.get(name) {
                None => handler(name, args),
                Some(None) => Some(Err(format!("外部声明 {name} 缺少唯一的调用布局"))),
                Some(Some(signature)) => typed(external::Call {
                    name,
                    params: &signature.params,
                    result: &signature.result,
                }, args),
            }
        })
    }

    /// 回调参数交给宿主后，寿命独立于调用栈。没有处理器接纳的请求等提交后再登记。
    pub fn typed_callback(&self, handler: ExternHandler) -> external::TypedHandler<Value> {
        self.wrap_callback(external::by_name(handler))
    }

    /// 登记回调拿到的闭包号，同时把当前调用点的具体签名交给宿主。
    pub fn wrap_callback(
        &self,
        handler: external::TypedHandler<Value>,
    ) -> external::TypedHandler<Value> {
        if self.paths.is_empty() {
            return handler;
        }
        let scope = Self {
            activity: self.activity.clone(),
            paths: self.paths.clone(),
            external: self.external.clone(),
            values: self.values.clone(),
        };
        Arc::new(move |site, args| {
            let name = site.name;
            if !scope.external(name) {
                return handler(site, args);
            }
            let mut args = args.to_vec();
            let ids = match scope.issue_arguments(name, site.params, &mut args) {
                Ok(ids) => ids,
                Err(error) => return Some(Err(error.to_string())),
            };
            let Some(result) = handler(site, &args) else {
                for id in ids {
                    let _ = scope.release(id);
                }
                return None;
            };
            Some(result.and_then(|mut value| {
                scope.decode(site.result, &mut value).map_err(|e| e.to_string())?;
                Ok(value)
            }))
        })
    }

    /// 工作提交后立即登记实际返回值，必须早于该工作申请的换版。
    pub fn returned(&self, loaded: &Loaded, entry: &str, result: &mut Value) -> Result<(), Error> {
        if !self.paths.is_empty() {
            let ty = &loaded.program.regions[entry].header.signature.result;
            self.encode(entry, ty, result)?;
        }
        Ok(())
    }
}
