use crate::{
    abi::Names,
    ir::{Program, Region},
    reference::{Operand, Task},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// 执行形版本。任何改变 `region_schema` 摘要的内容（操作、失败边、槽类型）都要升版。
pub const LOWERING_VERSION: &str = "faux-pipeline.15";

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

#[derive(Clone, Serialize, Deserialize)]
pub struct Saved {
    task: Task,
    schemas: Names<String>,
}

pub fn roundtrip(task: &Task, program: &Program) -> Result<Task, String> {
    Saved::decode(&Saved::capture(task, program)?.encode()?)?.restore(program)
}

impl Saved {
    pub fn encode(&self) -> Result<Vec<u8>, String> {
        serde_json::to_vec(self).map_err(|err| format!("序列化挂起任务失败：{err}"))
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, String> {
        serde_json::from_slice(bytes).map_err(|err| format!("读取挂起任务失败：{err}"))
    }

    pub fn max_activation(&self) -> u64 {
        self.task
            .segments
            .iter()
            .map(|segment| segment.activation)
            .max()
            .unwrap_or(0)
    }

    pub fn capture(task: &Task, program: &Program) -> Result<Self, String> {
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
            task: canonical_task(task.clone()),
            schemas,
        })
    }

    /// 从已经核对的规范任务和会话区域摘要构造续体。
    pub fn from_task(task: Task, schemas: &Names<String>) -> Result<Self, String> {
        if task.schema != "exec.1" {
            return Err("续体格式不符".into());
        }
        let mut selected = Names::new();
        for frame in &task.segments {
            let schema = schemas
                .get(&frame.region)
                .ok_or("续体的区域不存在")?;
            selected.insert(frame.region.clone(), schema.clone());
        }
        Ok(Self {
            task: canonical_task(task),
            schemas: selected,
        })
    }

    pub fn restore(self, program: &Program) -> Result<Task, String> {
        let current = Self::capture(&self.task, program)?;
        if current.schemas != self.schemas {
            return Err("恢复格式与当前函数执行形不符".into());
        }
        Ok(self.task)
    }

    /// 按当前会话与区域摘要恢复；未出现在任务栈上的区域变化不影响续体。
    pub fn restore_with(self, session: &str, schemas: &Names<String>) -> Result<Task, String> {
        if self.task.session != session {
            return Err("续体不属于当前会话".into());
        }
        let current = Self::from_task(self.task.clone(), schemas)?;
        if current.schemas != self.schemas {
            return Err("恢复格式与当前函数执行形不符".into());
        }
        Ok(self.task)
    }
}

fn canonical_task(mut task: Task) -> Task {
    for segment in &mut task.segments {
        for operand in segment.window.values_mut().chain(segment.slots.values_mut()) {
            match operand {
                Operand::Place(place) => canonical_place(place),
                Operand::ArrayCursor { place, .. } => canonical_place(place),
                _ => {}
            }
        }
    }
    task
}

fn canonical_place(place: &mut crate::model::Place) {
    for (step, stamp) in &mut place.path {
        if matches!(step, crate::model::Projection::Field(_)) {
            *stamp = 0;
        }
    }
}
