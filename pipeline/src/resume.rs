use crate::link::Check;
use faux_exec::{
    abi::Names,
    ir::{Program, Region},
    reference::Task,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// 执行形版本。任何改变 `region_schema` 摘要的内容（操作、失败边、槽类型）都要升版。
pub const LOWERING_VERSION: &str = "faux-pipeline.14";
pub fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
pub fn region_schema(region: &Region) -> String {
    let steps: Vec<_> = region
        .steps
        .iter()
        .map(|step| (&step.site, step.failure, &step.op))
        .collect();
    digest(&serde_json::to_vec(&(LOWERING_VERSION, &region.header, steps)).unwrap())
}
#[derive(Serialize, Deserialize)]
pub struct Saved {
    task: Task,
    schemas: Names<String>,
}

pub fn roundtrip(task: &Task, program: &Program) -> Check<Task> {
    Saved::decode(&Saved::capture(task, program)?.encode()?)?.restore(program)
}
impl Saved {
    pub fn encode(&self) -> Check<Vec<u8>> {
        serde_json::to_vec(self).map_err(|err| format!("序列化挂起任务失败：{err}"))
    }

    pub fn decode(bytes: &[u8]) -> Check<Self> {
        serde_json::from_slice(bytes).map_err(|err| format!("读取挂起任务失败：{err}"))
    }

    pub fn capture(task: &Task, program: &Program) -> Check<Self> {
        if task.session != program.config.session {
            return Err("续体不属于当前会话".into());
        }
        let mut schemas = Names::new();
        for frame in &task.segments {
            let region = program
                .regions
                .get(&frame.region)
                .ok_or("续体的区域不存在")?;
            if !region.steps.iter().any(|step| step.site == frame.point) {
                return Err("逻辑恢复点不存在".into());
            }
            schemas.insert(frame.region.clone(), region_schema(region));
        }
        Ok(Self {
            task: task.clone(),
            schemas,
        })
    }
    pub fn restore(self, program: &Program) -> Check<Task> {
        let current = Self::capture(&self.task, program)?;
        if current.schemas != self.schemas {
            return Err("恢复格式与当前函数执行形不符".into());
        }
        Ok(self.task)
    }
}
