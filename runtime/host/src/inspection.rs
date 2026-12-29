//! 调试引用只保留创建时的定义和执行计划。不能凭它接单或读取当时的业务状态。
use super::{Backend, Error, Release, Value, json};
use std::sync::Arc;

pub(super) enum Pin {
    Reference(Arc<faux_pipeline::evolution::Pin>),
    #[cfg(feature = "native")]
    Native(std::rc::Rc<faux_native::delivery::Pin>),
}

impl Pin {
    pub fn new(instance: &mut Backend, origin: String) -> Self {
        match instance {
            Backend::Reference(i, _) => Self::Reference(i.pin(origin)),
            #[cfg(feature = "native")]
            Backend::Native(i, _) => Self::Native(i.pin(origin)),
        }
    }

    fn program(&self) -> &Release {
        match self {
            Self::Reference(pin) => pin.revision.release().expect("宿主持有完整发布物"),
            #[cfg(feature = "native")]
            Self::Native(pin) => pin.executable().release(),
        }
    }

    pub fn status(&self, id: u64) -> Value {
        let (generation, origin) = match self {
            Self::Reference(pin) => (pin.generation, &pin.origin),
            #[cfg(feature = "native")]
            Self::Native(pin) => (pin.generation, &pin.origin),
        };
        super::with_revision(
            self.program(),
            json!({"id":id, "origin":origin, "version":self.program().version(), "generation":generation}),
        )
    }

    pub fn report(&self) -> Value {
        match self {
            Self::Reference(pin) => pin.revision.report(),
            #[cfg(feature = "native")]
            Self::Native(pin) => json!(pin.executable().report()),
        }
    }

    pub fn frames(&self, region: &str) -> Result<Value, Error> {
        match self {
            Self::Reference(pin) => pin.revision.frames(region),
            #[cfg(feature = "native")]
            Self::Native(pin) => pin.executable().frames(region),
        }
        .map_err(Error::Failed)
    }

    pub fn inspect(&self, name: &str) -> Result<Value, Error> {
        match self {
            Self::Reference(_) => self.program().inspect(name),
            #[cfg(feature = "native")]
            Self::Native(pin) => pin.executable().inspect(name),
        }
        .map_err(Error::Failed)
    }
}
