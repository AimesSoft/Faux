//! 两种执行器共用宿主的请求格式。选中后仅在本执行器上进入和采用。
use super::{Change, Error, Instance, Migration, Release, Revision, TypedHandler, Value};
use faux::core::Kind;
use faux_exec::{model::Projection, operation::Operation, reference::HostRequest};
use faux_pipeline::{Loaded, evolution::Continuation, link::key};
#[cfg(feature = "native")]
use {
    faux_native::delivery::{Executable, Instance as Native},
    faux_vm::extern_json::JsonExtern,
};

use faux_pipeline::evolution::{Closures, Hold, Lease, Registration};
use faux_runtime::host::io_service::Service;
use std::sync::Arc;

pub(super) enum Entry {
    Synchronous,
    Work,
}

pub(super) enum Handle {
    Reference(faux_pipeline::evolution::Handle),
    #[cfg(feature = "native")]
    Native(faux_native::delivery::Handle),
}

pub(super) enum Callback {
    Reference(Continuation),
    #[cfg(feature = "native")]
    Native(faux_native::delivery::Continuation),
}

impl Callback {
    pub fn resume(self, backend: &mut Backend, values: &[Value]) -> Result<Value, Error> {
        match (self, backend) {
            (Self::Reference(callback), Backend::Reference(i, _)) => {
                callback.resume(i.as_mut(), values)
            }
            #[cfg(feature = "native")]
            (Self::Native(callback), Backend::Native(i, _)) => callback.resume(i.as_mut(), values),
            #[cfg(feature = "native")]
            _ => Err(Error::Invalid),
        }
    }
}

pub(super) enum Backend {
    Reference(Box<Instance<'static>>, Arc<Service<Lease>>),
    #[cfg(feature = "native")]
    Native(Box<Native>, Arc<JsonExtern>),
}

impl Backend {
    pub fn root_index(&self) -> Value {
        match self {
            Self::Reference(i, _) => i.root_index(),
            #[cfg(feature = "native")]
            Self::Native(i, _) => i.root_index(),
        }
    }

    pub fn snapshot(&self) -> Result<Value, Error> {
        match self {
            Self::Reference(i, _) => i.json_snapshot(),
            #[cfg(feature = "native")]
            Self::Native(i, _) => i.json_snapshot(),
        }
    }

    pub fn closures(&self) -> &Closures {
        match self {
            Self::Reference(i, _) => i.closures(),
            #[cfg(feature = "native")]
            Self::Native(i, _) => i.closures(),
        }
    }

    pub fn reference(mut instance: Instance<'static>) -> Self {
        let io = Arc::new(Service::new(0, instance.resource_holder()));
        let receipts = io.clone();
        instance.set_segment_handler(move |committed| receipts.finish_segment(committed));
        let mut backend = Self::Reference(Box::new(instance), io);
        backend.set_extern_handler(None);
        backend
    }

    pub fn track(
        &mut self,
        entity: Option<u64>,
        name: &str,
        path: &[Projection],
    ) -> Result<Handle, Error> {
        match self {
            Self::Reference(i, _) => match entity {
                Some(id) => i.component_handle(id, name, path),
                None => i.handle(name, path),
            }
            .map(Handle::Reference),
            #[cfg(feature = "native")]
            Self::Native(i, _) => match entity {
                Some(id) => i.component_handle(id, name, path),
                None => i.handle(name, path),
            }
            .map(Handle::Native),
        }
    }

    pub fn read(&mut self, handle: &Handle) -> Result<Value, Error> {
        match (self, handle) {
            (Self::Reference(i, _), Handle::Reference(h)) => i.resolve(h),
            #[cfg(feature = "native")]
            (Self::Native(i, _), Handle::Native(h)) => i.resolve(h),
            #[cfg(feature = "native")]
            _ => Err(Error::Invalid),
        }
    }

    pub fn borrow(&mut self, handle: &Handle, origin: String) -> Result<Lease, Error> {
        match (self, handle) {
            (Self::Reference(i, _), Handle::Reference(h)) => i.borrow_handle(h, origin),
            #[cfg(feature = "native")]
            (Self::Native(i, _), Handle::Native(h)) => i.borrow_handle(h, origin),
            #[cfg(feature = "native")]
            _ => Err(Error::Invalid),
        }
    }

    pub fn hold_resource(&self, origin: String) -> Lease {
        match self {
            Self::Reference(i, _) => i.hold(Hold::Resource, origin),
            #[cfg(feature = "native")]
            Self::Native(i, _) => i.hold(Hold::Resource, origin),
        }
    }

    pub fn bind(&mut self, entry: &str) -> Result<Operation<Callback>, Error> {
        match self {
            Self::Reference(i, _) => i.begin(entry)?.submit_with(entry, Callback::Reference),
            #[cfg(feature = "native")]
            Self::Native(i, _) => i.begin(entry)?.submit_with(entry, Callback::Native),
        }
    }

    pub fn register_entry(&self, name: &str) -> Result<Registration, Error> {
        match self {
            Self::Reference(i, _) => i.register_entry(name),
            #[cfg(feature = "native")]
            Self::Native(i, _) => i.register_entry(name),
        }
    }

    pub fn deliver(&mut self, entry: &Registration, args: &[Value]) -> Result<Value, Error> {
        match self {
            Self::Reference(i, _) => i.deliver(entry, args),
            #[cfg(feature = "native")]
            Self::Native(i, _) => i.deliver(entry, args),
        }
    }

    pub fn entries(&self, release: &Release) -> std::collections::BTreeMap<String, Entry> {
        let program = &self.loaded().program;
        let suspending = faux_exec::live::suspending(program);
        release
            .modules()
            .iter()
            .flat_map(|m| &m.decls)
            .filter_map(|d| {
                let name = key(&d.id);
                self.loaded().value_entry(&name, true)?;
                let kind = if d.kind == Kind::Function && !suspending.contains(&name) {
                    Entry::Synchronous
                } else {
                    Entry::Work
                };
                Some((name, kind))
            })
            .collect()
    }

    pub fn synchronize(&mut self, release: &mut Release) {
        match self {
            Self::Reference(i, _) => {
                *release = i.current_release().expect("宿主持有完整发布物").clone();
                // 重建当前版本的外调绑定。派发本次命令的临时回调此时已撤下。
                self.set_extern_handler(None);
            }
            #[cfg(feature = "native")]
            Self::Native(i, codec) => {
                *release = i.current_release().clone();
                *codec = Arc::new(JsonExtern::new(&i.loaded().program, i.runtime_ids()));
            }
        }
    }

    pub fn frames(&self, region: &str) -> Result<Value, Error> {
        match self {
            Self::Reference(i, _) => i.frames(region),
            #[cfg(feature = "native")]
            Self::Native(i, _) => i.executable().frames(region),
        }
        .map_err(Error::Failed)
    }

    pub fn inspect(&self, name: &str) -> Result<Value, Error> {
        match self {
            Self::Reference(i, _) => i.inspect(name),
            #[cfg(feature = "native")]
            Self::Native(i, _) => i.inspect(name),
        }
        .map_err(Error::Failed)
    }

    pub fn work(&mut self, entry: &str, args: &[Value]) -> Result<Option<Value>, Error> {
        match self {
            Self::Reference(i, _) => i.work(entry, args),
            #[cfg(feature = "native")]
            Self::Native(i, _) => i.work(entry, args),
        }
    }

    pub fn loaded(&self) -> &Loaded {
        match self {
            Self::Reference(i, _) => i.revision().loaded(),
            #[cfg(feature = "native")]
            Self::Native(i, _) => i.loaded(),
        }
    }

    pub fn generation(&self) -> u64 {
        match self {
            Self::Reference(i, _) => i.generation(),
            #[cfg(feature = "native")]
            Self::Native(i, _) => i.generation(),
        }
    }

    pub fn report(&self) -> Value {
        match self {
            Self::Reference(i, _) => i.report(),
            #[cfg(feature = "native")]
            Self::Native(i, _) => serde_json::json!(i.executable().report()),
        }
    }

    pub fn blockers(&self) -> Vec<String> {
        match self {
            Self::Reference(i, _) => i.blockers(),
            #[cfg(feature = "native")]
            Self::Native(i, _) => i.blockers(),
        }
    }

    pub fn stored_blockers(&self) -> Vec<String> {
        let migration = Migration::default();
        match self {
            Self::Reference(i, _) => i.stored_blockers(&migration),
            #[cfg(feature = "native")]
            Self::Native(i, _) => i.stored_blockers(&migration),
        }
    }

    pub fn drain_once(&mut self) -> Result<(), Error> {
        match self {
            Self::Reference(i, _) => i.drain_once(),
            #[cfg(feature = "native")]
            Self::Native(i, _) => i.advance().map(drop),
        }
    }

    pub fn set_extern_handler(&mut self, handler: Option<TypedHandler<Value>>) {
        let handler = handler.map(|host| self.closures().wrap_callback(host));
        match self {
            Self::Reference(i, io) => {
                let io = io.clone();
                let methods = faux_pipeline::program::io_methods(i.revision().loaded());
                i.set_typed_handler(Some(Arc::new(move |site, args| {
                    if methods.contains(site.name) {
                        return io.invoke_in_segment(site.name, args);
                    }
                    handler.as_ref().and_then(|host| host(site, args))
                })));
            }
            #[cfg(feature = "native")]
            Self::Native(i, codec) => i.set_typed_handler(handler.map(|h| codec.typed_handler(h))),
        }
    }

    pub fn take_saves(&mut self) -> Vec<faux_pipeline::evolution::SaveRequest> {
        match self {
            Self::Reference(i, _) => i.take_saves(),
            #[cfg(feature = "native")]
            Self::Native(i, _) => i.take_saves(),
        }
    }

    pub fn take_output(&mut self) -> Vec<String> {
        match self {
            Self::Reference(i, _) => i.take_output(),
            #[cfg(feature = "native")]
            Self::Native(i, _) => i.take_output(),
        }
    }

    pub fn take_requests(&mut self) -> Result<Vec<HostRequest>, Error> {
        match self {
            Self::Reference(i, _) => Ok(i.take_host_requests()),
            #[cfg(feature = "native")]
            Self::Native(i, _) => i.take_json_requests(),
        }
    }

    pub fn adopt(
        &mut self,
        old: &Release,
        change: &Change,
        next: &Release,
        migration: Migration,
    ) -> Result<(), Error> {
        match self {
            Self::Reference(i, _) => {
                let revision = Revision::from_release(next)?;
                let plan = i.prepare_change(old, change, &revision, migration)?;
                i.adopt(&plan)
            }
            #[cfg(feature = "native")]
            Self::Native(i, _) => {
                let plan = i.prepare(next.clone(), migration)?;
                i.adopt(plan)
            }
        }
    }
}

impl super::Host {
    pub(super) fn checkpoint(&self) -> Result<Value, Error> {
        match &self.instance {
            Backend::Reference(..) => Err(Error::Unavailable("检查点需要原生交付实例".into())),
            #[cfg(feature = "native")]
            Backend::Native(instance, _) => {
                // 宿主已将提交的效果从实例移出，也必须等到调用者领取后才允许保存。
                if !self.output.is_empty() || !self.requests.is_empty() {
                    let mut blockers = instance.blockers();
                    blockers.push("还有未取走的宿主请求或输出".into());
                    return Err(Error::Blocked(blockers));
                }
                let state = instance.checkpoint()?.encode()?;
                let current = self.release.encode().map_err(Error::Failed)?;
                Ok(serde_json::json!({"current":current,"state":state}))
            }
        }
    }
}

#[cfg(feature = "native")]
impl super::Host {
    pub fn native(executable: Executable) -> Result<Self, Error> {
        Self::from_native(Native::new(executable)?)
    }

    pub fn restore(
        executable: Executable,
        saved: faux_native::delivery::Checkpoint,
    ) -> Result<Self, Error> {
        Self::from_native(Native::restore(std::rc::Rc::new(executable), saved)?)
    }

    fn from_native(instance: Native) -> Result<Self, Error> {
        let release = instance.current_release().clone();
        let codec = JsonExtern::new(&instance.loaded().program, instance.runtime_ids());
        Ok(Self::new(
            release,
            Backend::Native(Box::new(instance), Arc::new(codec)),
        ))
    }
}
