//! 由嵌入宿主选择存档目录和履行方式。快照仍用原有 v1 格式。
use super::Instance;
use faux_pipeline::evolution::{SaveBatch, SaveRequest};

impl Instance {
    pub(super) fn bind_saves(&mut self, queued: bool) {
        let session = &mut self.bound.session;
        let saves = session
            .deferred_saves
            .as_mut()
            .expect("活实例使用宿主存档出箱");
        if saves.is_empty() {
            return;
        }
        let saves = std::mem::take(saves);
        let batch = SaveBatch {
            version: Some(self.bound.executable.release().version()),
            project_revision: self.bound.executable.release().project_revision(),
            generation: self.generation,
            commit: self.revision,
            format: "fauxsave-v1",
            pending_tasks: queued || session.task_count() != 0 || self.tasks.busy(),
        };
        for (i, (issued, slot, snapshot)) in saves.into_iter().enumerate() {
            self.saves.push(batch.request(i, issued, slot, || {
                let snapshot = snapshot.ok_or("存档快照已失效")?;
                faux_vm::save::require_drained(snapshot.dropped_tasks)?;
                let text = serde_json::to_string(&snapshot).map_err(|e| e.to_string())?;
                faux_exec::document::save_depth(text.as_bytes(), "存档")?;
                Ok(text)
            }));
        }
    }

    pub fn take_saves(&mut self) -> Vec<SaveRequest> {
        std::mem::take(&mut self.saves)
    }
}
