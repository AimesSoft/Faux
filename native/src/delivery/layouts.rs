//! 从语义区域各自的布局依据出发，按当前入口真正展开的帧归组。
//! 另外列出区域代码自身要求装载器核对的平铺布局。
use super::{Loaded, Names, Report};
use serde_json::{Value, json};

impl Report {
    pub(super) fn annotate_layouts(&self, loaded: &Loaded, mut info: Value) -> Value {
        let (Some(uses), Some(layout)) =
            (info["implementations"].as_array(), info["owner"].as_str())
        else {
            return info;
        };
        let mut own = Names::<Vec<&Value>>::new();
        for item in uses {
            // full 含离线全速形的内联依赖。这里只取本体，再按实际展开归入入口。
            if item["flavor"] == "open"
                && let Some(name) = item["region"].as_str()
            {
                own.entry(name.to_owned()).or_default().push(item);
            }
        }
        let mut entries = vec![];
        let mut unknown = vec![];
        for (key, binding) in &loaded.backend_plan().unwrap().entries {
            let name = &key.region;
            let mut sources = vec![];
            let mut record = |frame: usize, id: &str| {
                if let Some(facts) = own.get(id) {
                    sources.push(json!({"frame":frame,"region":id,"premises":facts}));
                }
            };
            match self.frames.get(name) {
                None => record(0, name),
                Some(frames) if frames.is_empty() => {
                    record(0, name);
                    unknown.push(json!({"entry":name,"reason":"missingFrameTable"}));
                }
                Some(frames) => {
                    for (index, frame) in frames.iter().enumerate() {
                        record(index, &frame.region);
                    }
                }
            }
            let hosted_shape = self
                .hosted_layouts
                .get(name)
                .is_some_and(|layouts| layouts.contains(layout));
            if !sources.is_empty() || hosted_shape {
                entries.push(
                    json!({"region":name,"entry":key,"backend":self.backend(name),"binding":binding,
                    "implementationVersion":self.implementation_version(name),
                    "frames":sources,"hostedShape":hosted_shape}),
                );
            }
        }
        if !info["unavailable"].is_null() {
            unknown.push(json!({"reason":info["unavailable"]}));
        }
        info["selectedImplementations"] = json!({"executionId":self.execution_id,
            "scope":"framePremises","entries":entries,"unknown":unknown});
        info
    }
}
