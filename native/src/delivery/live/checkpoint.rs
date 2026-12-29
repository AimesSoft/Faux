//! 在已排空的边界保存实例数据。机器码和签名库由发布物恢复，旧任务的栈不在此格式内。
use super::{Error, Executable, Instance, program::Mail};
use faux_vm::save::SaveData;
use serde::{Deserialize, Serialize};
use std::{path::Path, rc::Rc};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Checkpoint {
    execution_id: String,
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
    // v1 的每层记录包含 Record、内容、fields 和字段对四层 JSON，
    // 另有检查点、世界、实体及组件等外层包装。读写使用同一格式边界。
    fn depth(bytes: &[u8]) -> Result<usize, Error> {
        const LIMIT: usize = 4 * 256 + 16;
        let depth = faux_pipeline::release::json_depth(bytes);
        if depth > LIMIT {
            return Err(Error::Failed(format!("检查点嵌套超过 {LIMIT} 层")));
        }
        Ok(depth)
    }

    /// 直接解码检查点的原始字节，避免先转为通用 JSON 值丢失结构或遇到默认深度限制。
    pub fn decode(bytes: &[u8]) -> Result<Self, Error> {
        let depth = Self::depth(bytes)?;
        if depth < 128 {
            return serde_json::from_slice(bytes).map_err(|e| Error::Failed(e.to_string()));
        }
        // 大型记录的 serde 访问器会为每个字段对递归。不要依赖宿主线程的栈大小。
        std::thread::scope(|scope| {
            std::thread::Builder::new()
                .name("faux-checkpoint".into())
                .stack_size(depth * 16 * 1024)
                .spawn_scoped(scope, || {
                    let mut decoder = serde_json::Deserializer::from_slice(bytes);
                    decoder.disable_recursion_limit();
                    let data = Self::deserialize(&mut decoder)?;
                    decoder.end()?;
                    Ok::<_, serde_json::Error>(data)
                })
                .map_err(|e| Error::Failed(e.to_string()))?
                .join()
                .map_err(|_| Error::Failed("检查点解码异常退出".into()))?
                .map_err(|e| Error::Failed(e.to_string()))
        })
    }

    /// 嵌入式宿主与命令行文件共用检查点格式和嵌套上限。
    pub fn encode(&self) -> Result<String, Error> {
        let text = serde_json::to_string(self).map_err(|e| Error::Failed(e.to_string()))?;
        Self::depth(text.as_bytes())?;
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
        Ok(Checkpoint {
            execution_id: self.executable().report().execution_id.clone(),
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
        if executable.report().execution_id != saved.execution_id {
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
