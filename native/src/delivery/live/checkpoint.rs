//! 在已排空的边界保存实例数据。机器码和签名库由发布物恢复，旧任务的栈不在此格式内。
use super::{Error, Executable, Instance, program::Mail};
use faux_vm::save::SaveData;
use serde::{Deserialize, Serialize};
use std::{path::Path, rc::Rc};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Checkpoint {
    execution_id: String,
    // 旧的无工程检查点只有执行身份，该身份已经包含程序版本与预算配置。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    version: Option<String>,
    #[serde(
        default,
        rename = "projectRevision",
        skip_serializing_if = "Option::is_none"
    )]
    project_revision: Option<String>,
    generation: u64,
    #[serde(default)]
    revision: u64,
    #[serde(default)]
    last_io: i64,
    world: SaveData,
    mail: Mail,
    #[serde(default)]
    tasks: faux_pipeline::evolution::TaskSnapshot,
}

impl Checkpoint {
    pub fn decode(bytes: &[u8]) -> Result<Self, Error> {
        faux_exec::document::decode_save(bytes, "检查点").map_err(Error::Failed)
    }

    /// 嵌入式宿主与命令行文件共用检查点格式和嵌套上限。
    pub fn encode(&self) -> Result<String, Error> {
        let text = serde_json::to_string(self).map_err(|e| Error::Failed(e.to_string()))?;
        faux_exec::document::save_depth(text.as_bytes(), "检查点").map_err(Error::Failed)?;
        Ok(text)
    }

    pub fn write(&self, path: &Path) -> Result<(), Error> {
        crate::bundle::atomic_write(path, self.encode()?.as_bytes()).map_err(Error::Failed)
    }
}

impl Instance {
    /// 等待宿主先处理已提交的输出。续体、定时动作及外部引用都要在旧实例上排空。
    pub fn checkpoint(&self) -> Result<Checkpoint, Error> {
        let mut blockers = self.blockers();
        let session = &self.bound.session;
        if !session.host_requests.is_empty() || !session.output.is_empty() {
            blockers.push("还有未取走的宿主请求或输出".into());
        }
        if !self.saves.is_empty() {
            blockers.push("还有未取走的存档请求".into());
        }
        if session.scheduler.session().has_committed_events() {
            blockers.push("已发布事件仍在可见窗口内".into());
        }
        if !blockers.is_empty() {
            return Err(Error::Blocked(blockers));
        }
        let world = session.export_save().map_err(Error::Failed)?;
        let release = self.current_release();
        let project = release.project_revision();
        Ok(Checkpoint {
            execution_id: self.executable().report().execution_id.clone(),
            version: project.map(|_| release.version().to_owned()),
            project_revision: project.map(str::to_owned),
            generation: self.generation,
            revision: self.revision,
            last_io: self.io.as_ref().map_or(0, |io| io.last_id()),
            world,
            mail: self.mail.checkpoint()?,
            tasks: self.tasks.snapshot()?,
        })
    }

    /// 重新启动同一执行配置。旧进程的句柄、回调和采用计划不属于此实例。
    pub fn restore(executable: Rc<Executable>, saved: Checkpoint) -> Result<Self, Error> {
        let release = executable.release();
        if executable.report().execution_id != saved.execution_id
            || saved.project_revision.as_deref() != release.project_revision()
            || match saved.version.as_deref() {
                Some(version) => version != release.version(),
                None => release.project_revision().is_some(),
            }
        {
            return Err(Error::Stale);
        }
        if saved.world.dropped_tasks != 0 || !saved.world.timers.is_empty() {
            return Err(Error::Failed("检查点必须来自已排空的实例".into()));
        }
        if saved.last_io < 0 {
            return Err(Error::Failed("检查点 I/O 操作号无效".into()));
        }
        let mut instance = Self::shared_at(executable, saved.last_io)?;
        // 旧检查点可能仅保存枚举的 $tag。已核对执行身份，可以用本版声明恢复旧分支名。
        let unit_enums = instance.loaded().unit_enums();
        instance.bound.session.set_save_meta(faux_vm::save::SaveMeta {
            unit_enums,
            ..Default::default()
        });
        let report = instance
            .bound
            .session
            .import_save(&saved.world)
            .map_err(Error::Failed)?;
        instance.bound.session.set_save_meta(Default::default());
        if !report.warnings.is_empty() {
            return Err(Error::Failed(report.warnings.join("、")));
        }
        instance.generation = saved.generation;
        instance.revision = saved.revision;
        instance.mail.restore(saved.mail)?;
        instance.tasks.restore(saved.tasks)?;
        Ok(instance)
    }
}
