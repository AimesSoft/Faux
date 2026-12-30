//! 以优化形的帧和位点为键，回到织入前的声明或通知以及实际调用位置。
use super::*;
use faux_exec::ir::Site;
use faux_mid::{
    build,
    inline::{self, Options},
    ir::InlineFrame,
};

impl Release {
    /// 只分析当前发布物的全速内联结果，帧号不跨版本或跨函数复用。
    pub fn inline_map(&self, region: &str) -> Check<Value> {
        let loaded = self.analysis_program()?;
        let module = build::module(&loaded.program)?;
        let lowered = inline::run(&module, Options::full())?;
        let function = lowered
            .module
            .functions
            .get(region)
            .ok_or_else(|| format!("优化形没有此区域：{region}"))?;
        let members = fields::member_names(&self.fields());
        let source = |site: &Site| self.frame_source(&loaded, &members, site);
        let mut frames = Vec::new();
        for (i, frame) in function.frames.iter().enumerate() {
            let caller = frame
                .caller
                .as_ref()
                .map(|call| json!({"frame":call.frame.0,"source":source(&call.site)}));
            let sites = function
                .blocks
                .iter()
                .flat_map(|block| {
                    block
                        .body
                        .iter()
                        .filter_map(|inst| inst.at.as_ref())
                        .chain(block.end.at.as_ref())
                })
                .filter(|at| at.frame.0 as usize == i)
                .map(|at| &at.site)
                .collect::<BTreeSet<_>>()
                .into_iter()
                .map(source)
                .collect::<Vec<_>>();
            frames.push(json!({"index":i,"region":frame.region,"caller":caller,"layer":frame.layer,"sites":sites}));
        }
        let mut report = json!({"version":self.version(),"region":region,"flavor":"full","frames":frames});
        self.stamp(&mut report);
        Ok(report)
    }

    /// 活版本只使用选定实现记录的帧。sites 给出对应语义区域的位点，
    /// 不声称它们都保留为独立机器指令或在某一次调用中执行过。
    pub fn selected_frames(
        &self,
        loaded: &Loaded,
        region: &str,
        backend: &str,
        execution: &str,
        expanded: Option<&[InlineFrame]>,
    ) -> Check<Value> {
        let entry = loaded
            .program
            .regions
            .get(region)
            .ok_or_else(|| format!("执行形没有此区域：{region}"))?;
        let root = [InlineFrame {
            region: region.into(),
            caller: None,
            layer: false,
            owner: entry.header.owner.clone(),
        }];
        let frames = expanded.unwrap_or(&root);
        let mut result = json!({"version":self.version(),"executionId":execution,"region":region,
            "flavor":"selected","backend":backend,"siteScope":"semanticRegion"});
        self.stamp(&mut result);
        if frames.is_empty() || backend == "unknown" {
            result["unknown"] = json!(if frames.is_empty() {
                "missingFrameTable"
            } else {
                "unboundEntry"
            });
            result["frames"] = Value::Null;
            return Ok(result);
        }
        let members = fields::member_names(&self.fields());
        let mut rows = Vec::with_capacity(frames.len());
        for (index, frame) in frames.iter().enumerate() {
            let body = loaded
                .program
                .regions
                .get(&frame.region)
                .ok_or_else(|| format!("展开帧没有对应区域：{}", frame.region))?;
            let caller = frame.caller.as_ref().map(
                |call| json!({"frame":call.frame.0,"source":self.frame_source(loaded, &members, &call.site)}),
            );
            let sites = body
                .steps
                .iter()
                .map(|step| &step.site)
                .collect::<BTreeSet<_>>()
                .into_iter()
                .map(|site| self.frame_source(loaded, &members, site))
                .collect::<Vec<_>>();
            rows.push(json!({"index":index,"region":frame.region,"caller":caller,
                "layer":frame.layer,"owner":frame.owner,"sites":sites}));
        }
        result["frames"] = Value::Array(rows);
        Ok(result)
    }

    fn frame_source(&self, loaded: &Loaded, members: &BTreeMap<String, String>, site: &Site) -> Value {
        let Ok((owner, raw, path)) = serde_json::from_str::<(String, String, Value)>(&site.node)
        else {
            return json!({"site":site,"unknown":"synthetic"});
        };
        let anchor = crate::source_key(&raw);
        let location = loaded.lookup_source(&owner, anchor);
        let mut layers = vec![];
        for id in &self.order {
            let patch = self.patches().find(|p| &p.id == id).unwrap();
            if key(&patch.target.decl) == owner
                && (patch.target.key == anchor || patch.target.key == "$entry")
            {
                layers.push(json!({"id":key(id),"advice":patch.advice,"target":patch.target}));
            }
        }
        let clause = self
            .patches()
            .find(|p| key(&p.id) == owner)
            .map(|p| json!({"target":p.target,"advice":p.advice,
                "editableTarget":fields::editable_target(&p.target, members)}));
        let owner = members.get(&owner).unwrap_or(&owner);
        let mut item = json!({"site":site,"owner":owner,"key":anchor,"path":path,
                "origin":self.origins.get(owner),"location":location,"layers":layers,"clause":clause});
        if let Some(location) = self.project_site(owner, anchor) {
            item["projectSource"] = location;
        }
        item
    }
}
