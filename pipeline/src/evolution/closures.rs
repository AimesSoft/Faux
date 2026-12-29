//! 复制普通值，按执行布局把其中的函数换成实例私有的编号。
//! 编号不在进程内重用。原环境留在注册表中，释放前阻止发布。
use super::{Activity, Error, Hold, Lease, Loaded};
use faux_exec::{
    abi::{Layout, Names, Ty},
    model::Projection,
};
use serde_json::{Value, json};
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

/// 各类宿主引用共享同一编号空间，避免异类引用或其他实例误用。
pub fn reference_id() -> Result<u64, Error> {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.try_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
        .map_err(|_| Error::Failed("宿主引用号耗尽".into()))
}

struct Bound {
    ty: String,
    value: Value,
    _lease: Lease,
}

pub struct Closures {
    activity: Arc<Activity>,
    paths: Names<Layout>,
    values: Mutex<BTreeMap<u64, Bound>>,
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
        Self {
            activity,
            paths,
            values: Mutex::default(),
        }
    }

    pub fn ids(&self) -> Vec<u64> {
        self.values.lock().unwrap().keys().copied().collect()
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
        let config = &loaded.program.config;
        let mut ty = if entity.is_some() {
            config.components.get(name)
        } else {
            config.resources.get(name).map(|(ty, _)| ty)
        }
        .ok_or_else(|| Error::Failed(format!("位置不存在 {name}")))?;
        for step in path {
            if ty.starts_with("$fn:") {
                return Err(Error::Failed(format!("不能从 {name} 投影闭包的内部表示")));
            }
            ty = match (&config.layouts[ty], step) {
                (Layout::Record(fields), Projection::Field(k)) => fields.get(k),
                (Layout::Sum(tags), Projection::Case(k)) => tags.get(k),
                (Layout::Array(t) | Layout::FixedArray(t, _), Projection::Index(_))
                | (Layout::Map(_, t), Projection::Key(_)) => Some(t),
                _ => None,
            }
            .ok_or_else(|| Error::Failed(format!("无效的位置 {name}.{step:?}")))?;
        }
        Ok(ty)
    }

    fn walk(
        &self,
        ty: &str,
        value: &mut Value,
        f: &mut impl FnMut(&str, &mut Value) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let Some(layout) = self.paths.get(ty) else {
            return Ok(());
        };
        if ty.starts_with("$fn:") {
            return f(ty, value);
        }
        // 缺失字段、额外分支和标量类型仍由执行器按原签名检查。
        match (layout, value) {
            (Layout::Array(t) | Layout::FixedArray(t, _), Value::Array(values)) => {
                for v in values {
                    self.walk(t, v, f)?;
                }
            }
            (Layout::Map(_, t), Value::Object(values)) => {
                for v in values.values_mut() {
                    self.walk(t, v, f)?;
                }
            }
            (Layout::Record(fields), Value::Object(values)) => {
                for (k, t) in fields.iter() {
                    if let Some(v) = values.get_mut(k) {
                        self.walk(t, v, f)?;
                    }
                }
            }
            (Layout::Sum(cases), Value::Object(values)) => {
                for (k, v) in values {
                    if let Some(t) = cases.get(k) {
                        self.walk(t, v, f)?;
                    }
                }
            }
            _ => (),
        }
        Ok(())
    }

    pub fn decode(&self, ty: &str, value: &mut Value) -> Result<(), Error> {
        self.walk(ty, value, &mut |ty, v| {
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
        self.walk(ty, value, &mut |ty, v| {
            let id = reference_id()?;
            let name = v
                .as_object()
                .and_then(|o| o.keys().next())
                .map_or("?", String::as_str);
            let lease = self
                .activity
                .hold(Hold::Closure, format!("{origin} → {id} → {name}"));
            let bound = Bound {
                ty: ty.to_owned(),
                value: v.take(),
                _lease: lease,
            };
            self.values.lock().unwrap().insert(id, bound);
            *v = json!({"$closure":id});
            Ok(())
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
