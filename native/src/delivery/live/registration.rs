//! 新消息按接纳时的版本进入。注册项不占用旧版的工作或借用名额。
use super::{Error, Instance, Value};
use faux_pipeline::evolution::Registration;

impl Instance {
    pub fn register_entry(&self, name: &str) -> Result<Registration, Error> {
        Registration::new(
            self.owner.clone(),
            self.generation,
            self.loaded(),
            Some(self.current_release()),
            name,
        )
    }

    pub fn deliver(&mut self, entry: &Registration, args: &[Value]) -> Result<Value, Error> {
        self.admit()?;
        let (name, args) = entry.resolve(
            &self.owner,
            self.generation,
            self.loaded(),
            Some(self.current_release()),
            args,
        )?;
        self.execute(name, &args, None, false, None)?
            .ok_or_else(|| Error::Failed("同步入口挂起".into()))
    }
}
