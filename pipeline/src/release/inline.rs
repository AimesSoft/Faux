//! 以优化形的帧和位点为键，回到织入前的声明或通知以及实际调用位置。
use super::*;
use faux_exec::ir::Site;
use faux_mid::{
    build,
    inline::{self, Options},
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
        let mut origins = BTreeMap::new();
        for (i, module) in self.modules().iter().enumerate() {
            let identity = self.source_identity(i)?;
            for (ordinal, id) in module
                .decls
                .iter()
                .map(|d| &d.id)
                .chain(module.patches.iter().map(|p| &p.id))
                .enumerate()
            {
                origins.insert(key(id),json!({"change":identity,"ordinal":ordinal,"module":module.pkg,"path":self.syntax()[i].0}));
            }
        }
        let source = |site: &Site| {
            let Ok((owner, raw, path)) =
                serde_json::from_str::<(String, String, Value)>(&site.node)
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
                .map(|p| json!({"target":p.target,"advice":p.advice}));
            json!({"site":site,"owner":owner,"key":anchor,"path":path,
                "origin":origins.get(&owner),"location":location,"layers":layers,"clause":clause})
        };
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
        Ok(json!({"version":self.version(),"region":region,"flavor":"full","frames":frames}))
    }
}
