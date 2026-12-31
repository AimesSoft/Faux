//! 失效前提绑定到基础镜像，不能只比较上一次采用与本次采用。
//! 每条路径从前提涉及的定义出发。原有 changes 仍单列实际的织入及后端事实记录。
use super::{Fact, Loaded, Names, Release, Report};
use faux_pipeline::premises::definition;

// 前提涉及的定义，写作它在基础版中的地址。
fn source(base: &Release, loaded: &Loaded, fact: &Fact) -> String {
    match fact {
        Fact::Region(id) | Fact::Shape(id) | Fact::Recursive(id) => definition(&loaded.program, id),
        Fact::Direct(entry) | Fact::Callee(entry) => definition(&loaded.program, &entry.region),
        Fact::Field(id, field) | Fact::Offset(id, field) => base.member_key(id, field),
        Fact::Layers(id) => id.split('/').next().unwrap().into(),
        Fact::Body(id)
        | Fact::Effects(id)
        | Fact::Constant(id)
        | Fact::Registry(id)
        | Fact::Variants(id)
        | Fact::Layout(id)
        | Fact::Whole(id)
        | Fact::Closed(id)
        | Fact::Abi(id)
        | Fact::Handler(id) => id.clone(),
    }
}

impl Report {
    pub(super) fn trace_revisions(
        &mut self,
        base: &Release,
        next: &Release,
        loaded: &Loaded,
    ) -> Result<(), String> {
        if self.version == self.baseline {
            return Ok(());
        }
        // 只新增或撤下独立声明时也要报告修订，无需为此索引两版的所有依赖。
        if self.rejected.is_empty() {
            self.revisions = base.changed_revisions(next)?;
            return Ok(());
        }
        let diff = base.revision_diff(next)?;
        let mut paths = Names::new();
        for rejection in &mut self.rejected {
            // 修订和依赖按当前版的地址列出，同名的方法和字段可能换过地址。
            let id = base.reported_address(next, source(base, loaded, &rejection.fact));
            let related = paths.entry(id.clone()).or_insert_with(|| diff.paths(&id));
            if !related.is_empty() {
                rejection.revision_source = Some(id);
            }
        }
        paths.retain(|_, paths| !paths.is_empty());
        self.revision_paths = paths;
        self.revisions = diff.revisions;
        Ok(())
    }
}
