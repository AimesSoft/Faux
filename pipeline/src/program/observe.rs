//! 可选的现场采样，比较真实工作前后已提交的位置。不会重放外部操作。
//! 以提交的工作为归因单位，同值写入、临时写入和更深的调用者仍然未知。
use super::{LiveProgram, Release};
use faux_exec::{abi::Layout, ir::Config};
use serde_json::Value;
use serde_json::json;
use std::collections::BTreeMap;

const MAX_SEGMENTS: usize = 256;
const MAX_LOCATIONS: usize = 1024;
type Path = Vec<String>;
type Values = BTreeMap<Path, Value>;

#[derive(Default, Clone)]
pub(super) struct Monitor {
    window: Option<Window>,
    pending: Option<Watch>,
}

#[derive(Clone)]
struct Watch {
    field: String,
    limit: usize,
}

#[derive(Clone)]
struct Window {
    watch: Watch,
    start: u64,
    previous: Values,
    truncated: bool,
    report: Value,
    samples: Vec<Value>,
}

impl Monitor {
    pub(super) fn request(
        &mut self,
        program: &Release,
        field: &str,
        limit: usize,
    ) -> Result<Value, String> {
        if limit > MAX_SEGMENTS {
            return Err(format!("一次最多观察 {MAX_SEGMENTS} 次提交"));
        }
        if limit > 0 && program.inspect(field)?.get("writers").is_none() {
            return Err(format!("需要字段名称：{field}"));
        }
        self.pending = Some(Watch {
            field: field.into(),
            limit,
        });
        Ok(json!({"status":"Pending","version":program.version(),"field":field,"limit":limit}))
    }

    pub(super) fn annotate(&self, field: &str, mut report: Value) -> Value {
        if let Some(window) = &self.window
            && window.watch.field == field
            && report["version"] == window.report["version"]
        {
            let mut observed = window.report.clone();
            observed["segments"] = json!(window.samples);
            observed["truncated"] = json!(window.truncated);
            observed["endRevision"] = json!(window.start + window.samples.len() as u64);
            observed["complete"] = json!(window.watch.limit == window.samples.len());
            report["writers"]["observed"] = observed;
            if let Some(unknown) = report["writers"]["unknown"].as_array_mut() {
                unknown.push(json!({"kind":"commitBoundary","omits":["intermediateWrites","sameValueWrites","innerWriter"]}));
                if window.truncated {
                    unknown.push(json!({"kind":"locationLimit","max":MAX_LOCATIONS}));
                }
            }
        }
        report
    }

    fn activate(&mut self, instance: &impl LiveProgram, watch: Watch) {
        self.window = (watch.limit > 0).then(|| {
            let (previous, truncated) = capture(instance, &watch.field);
            let (execution_id, profile) = instance.execution();
            let report = json!({"source":"live","scope":"committedChanges","field":watch.field,
                "version":instance.program().map(Release::version),"generation":instance.generation(),
                "executionId":execution_id,"profile":profile,
                "startRevision":instance.state_revision(),"limit":watch.limit});
            Window {
                watch,
                start: instance.state_revision(),
                previous,
                truncated,
                report,
                samples: vec![],
            }
        });
    }

    pub(super) fn finish(
        &mut self,
        instance: &impl LiveProgram,
        committed: bool,
        suspended: bool,
        root: Option<(&str, &[Value])>,
    ) {
        let pending = self.pending.take();
        if !committed {
            return;
        }
        if let Some(window) = &mut self.window
            && window.samples.len() < window.watch.limit
        {
            let (next, truncated) = capture(instance, &window.watch.field);
            let mut writes = vec![];
            for (path, before) in &window.previous {
                match next.get(path) {
                    Some(after) if after != before => {
                        writes.push(json!({"path":path,"before":before,"after":after}))
                    }
                    None if !truncated => writes.push(json!({"path":path,"before":before})),
                    _ => {}
                }
            }
            if !window.truncated {
                for (path, after) in &next {
                    if !window.previous.contains_key(path) {
                        writes.push(json!({"path":path,"after":after}));
                    }
                }
            }
            let mut sample =
                json!({"revision":instance.state_revision(),"suspended":suspended,"writes":writes});
            if let Some((entry, args)) = root {
                let backend = instance.backend(entry);
                sample["entry"] = json!(entry);
                sample["entryBackend"] = json!(backend);
                sample["args"] = json!(args);
            } else {
                sample["drain"] = json!(true);
            }
            window.samples.push(sample);
            window.truncated |= truncated;
            window.previous = if window.samples.len() == window.watch.limit {
                Values::new()
            } else {
                next
            };
        }
        if let Some(watch) = pending {
            self.activate(instance, watch);
        }
    }
}

/// 覆盖接下来的 limit 次成功提交。limit 为 0 时立即清除记录。
pub fn observe_field(
    instance: &impl LiveProgram,
    field: &str,
    limit: usize,
) -> Result<Value, String> {
    let mut mail = instance.inbox().mail();
    let mut started =
        mail.monitor
            .request(instance.program().ok_or("没有完整发布物")?, field, limit)?;
    let watch = mail.monitor.pending.take().unwrap();
    mail.monitor.activate(instance, watch);
    started["status"] = json!(if limit == 0 { "Cleared" } else { "Observing" });
    Ok(started)
}

/// 与当前工作中的 std.program.inspect_definition 共用同一份现场记录。
pub fn inspect(instance: &impl LiveProgram, id: &str) -> Result<Value, String> {
    let report = instance.program().ok_or("没有完整发布物")?.inspect(id)?;
    Ok(instance.inbox().mail().monitor.annotate(id, report))
}

// 路径以资源名或实体出生号和组件名开始，再按布局进入记录、容器和变体负载。
// 超出上限时只对两边均能确认存在的位置报告更新，避免把截断误当删除。
fn capture(instance: &impl LiveProgram, field: &str) -> (Values, bool) {
    struct Scan<'a> {
        cfg: &'a Config,
        field: &'a str,
        values: Values,
        truncated: bool,
    }
    impl Scan<'_> {
        fn member(&mut self, path: &Path, owner: &str, name: &str, value: &Value) {
            if self
                .field
                .strip_prefix(owner)
                .and_then(|tail| tail.strip_prefix('.'))
                == Some(name)
            {
                if self.values.len() == MAX_LOCATIONS {
                    self.truncated = true;
                } else {
                    self.values.insert(path.clone(), value.clone());
                }
            }
        }

        fn visit(&mut self, path: &mut Path, ty: &str, value: &Value) {
            if self.truncated {
                return;
            }
            match self.cfg.layouts.get(ty) {
                Some(Layout::Record(fields)) => {
                    // 无负载枚举按标签序号存放，观察仍用成员名及 unit 负载。
                    if let Some(tags) = fields.variants() {
                        if let Some(tag) = value["$tag"].as_u64().and_then(|i| tags.get(i as usize))
                        {
                            path.push(tag.clone());
                            self.member(path, ty, tag, &json!({}));
                            path.pop();
                        }
                        return;
                    }
                    for (name, item) in fields.iter() {
                        if let Some(child) = value.get(name) {
                            path.push(name.clone());
                            self.member(path, ty, name, child);
                            self.visit(path, item, child);
                            path.pop();
                        }
                    }
                }
                Some(Layout::Array(item) | Layout::FixedArray(item, _)) => {
                    if let Some(items) = value.as_array() {
                        for (index, child) in items.iter().enumerate() {
                            if self.truncated {
                                break;
                            }
                            path.push(index.to_string());
                            self.visit(path, item, child);
                            path.pop();
                        }
                    }
                }
                Some(Layout::Map(_, item)) => {
                    if let Some(items) = value.as_object() {
                        for (key, child) in items {
                            if self.truncated {
                                break;
                            }
                            path.push(key.clone());
                            self.visit(path, item, child);
                            path.pop();
                        }
                    }
                }
                Some(Layout::Sum(arms)) if !ty.starts_with("$fn:") => {
                    if let Some(items) = value.as_object() {
                        for (key, child) in items {
                            if let Some(item) = arms.get(key) {
                                path.push(key.clone());
                                self.member(path, ty, key, child);
                                self.visit(path, item, child);
                                path.pop();
                            }
                        }
                    }
                }
                _ => (),
            }
        }
    }
    let cfg = instance.config();
    let mut scan = Scan {
        cfg,
        field,
        values: Values::new(),
        truncated: false,
    };
    let (resources, entities) = instance.roots();
    for (id, value) in resources {
        if let Some((ty, _)) = cfg.resources.get(&id) {
            scan.visit(&mut vec!["resources".into(), id], ty, &value);
        }
    }
    for (born, components) in entities {
        for (id, value) in components {
            if let Some(ty) = cfg.components.get(&id) {
                scan.visit(
                    &mut vec!["entities".into(), born.to_string(), id],
                    ty,
                    &value,
                );
            }
        }
    }
    (scan.values, scan.truncated)
}
