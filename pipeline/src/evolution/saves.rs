//! 只交付已经提交的请求。快照的内容在 snapshot() 处固定，按发出工作所属版本编码。
use super::Instance;
use serde::Serialize;

/// commit 和 index 在同一实例中标识一次已提交的存档请求。换版不重新发号。
#[derive(Debug, Serialize)]
pub struct SaveRequest {
    pub version: Option<String>,
    #[serde(rename = "projectRevision", skip_serializing_if = "Option::is_none")]
    pub project_revision: Option<String>,
    pub generation: u64,
    pub commit: u64,
    pub index: usize,
    pub issued: String,
    pub slot: String,
    pub format: &'static str,
    pub snapshot: Option<String>,
    pub error: Option<String>,
}

pub struct SaveBatch<'a> {
    pub version: Option<&'a str>,
    pub project_revision: Option<&'a str>,
    pub generation: u64,
    pub commit: u64,
    pub format: &'static str,
    pub pending_tasks: bool,
}

impl SaveBatch<'_> {
    /// 拒绝原因随请求交给宿主。即使编码失败，也不能反写已经提交的工作。
    pub fn request(
        &self,
        index: usize,
        issued: String,
        slot: String,
        encode: impl FnOnce() -> Result<String, String>,
    ) -> SaveRequest {
        let data = if issued != slot {
            Err(format!("票是发给「{issued}」的，请求写的是「{slot}」"))
        } else if self.pending_tasks {
            Err("存档不含任务栈，请先排空排队或挂起的任务".to_string())
        } else {
            encode()
        };
        let (snapshot, error) = match data {
            Ok(text) => (Some(text), None),
            Err(why) => (None, Some(why)),
        };
        SaveRequest {
            version: self.version.map(str::to_owned),
            project_revision: self.project_revision.map(str::to_owned),
            generation: self.generation,
            commit: self.commit,
            index,
            issued,
            slot,
            format: self.format,
            snapshot,
            error,
        }
    }
}

impl Instance<'_> {
    pub(super) fn bind_saves(&mut self, queued: bool) {
        if self.session.saves.is_empty() {
            return;
        }
        // 框架会话的诊断由其调用者处理，活实例直接交付结构化结果。
        self.session.log.clear();
        let transient = &self.revision.loaded.program.config.transient;
        let batch = SaveBatch {
            version: self.revision.release().map(|r| r.version()),
            project_revision: self.revision.release().and_then(|r| r.project_revision()),
            generation: self.generation,
            commit: self.state_revision,
            format: "reference-values",
            pending_tasks: queued || self.session.task_count() != 0 || self.tasks.busy(),
        };
        for (i, save) in std::mem::take(&mut self.session.saves)
            .into_iter()
            .enumerate()
        {
            self.saves
                .push(batch.request(i, save.issued, save.slot, || {
                    let mut snapshot = save.snapshot.ok_or("存档快照已失效")?;
                    snapshot.world.resources.retain(|name, _| {
                        !name.starts_with("$literal:") && !transient.contains(name)
                    });
                    serde_json::to_string(&snapshot).map_err(|e| e.to_string())
                }));
        }
    }

    pub fn take_saves(&mut self) -> Vec<SaveRequest> {
        std::mem::take(&mut self.saves)
    }
}
