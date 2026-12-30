//! 可选的现场采样，比较真实工作前后已提交的位置。不会重放外部操作。
//! 以提交的工作为归因单位，同值写入、临时写入和更深的调用者仍然未知。
use super::{LiveProgram, Release};
use faux_exec::{abi::Layout, ir::Config};
use serde_json::Value;
use serde_json::json;
use std::collections::BTreeMap;

const MAX_SEGMENTS: usize = 256;
const MAX_LOCATIONS: usize = 1024;
// 普通表值保留原路径。键使用对象片段，避免和文本键或同型表值碰撞。
#[derive(Clone, Eq, Ord, PartialEq, PartialOrd, serde::Serialize)]
#[serde(untagged)]
enum Step {
    Value(String),
    Key { key: String },
}

type Path = Vec<Step>;

fn change(path: &Path, before: Option<&Value>, after: Option<&Value>) -> Value {
    let mut record = json!({"path":path});
    if let Some(value) = before {
        record["before"] = value.clone();
    }
    if let Some(value) = after {
        record["after"] = value.clone();
    }
    if in_key(path) {
        record["kind"] = json!("membership");
    }
    record
}

fn in_key(path: &Path) -> bool {
    path.iter().any(|part| matches!(part, Step::Key { .. }))
}

#[derive(Clone, Default)]
struct Capture {
    values: BTreeMap<Path, Value>,
    truncated: bool,
    unknown_keys: bool,
}

impl Capture {
    fn can_confirm_absence(&self, path: &Path) -> bool {
        !self.truncated && !(self.unknown_keys && in_key(path))
    }
}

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
    previous: Capture,
    truncated: bool,
    unknown_keys: bool,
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
        let mut reply =
            json!({"status":"Pending","version":program.version(),"field":field,"limit":limit});
        program.stamp(&mut reply);
        Ok(reply)
    }

    pub(super) fn annotate(&self, field: &str, mut report: Value) -> Value {
        if let Some(window) = &self.window
            && window.watch.field == field
            && report["version"] == window.report["version"]
            && report["projectRevision"] == window.report["projectRevision"]
        {
            let mut observed = window.report.clone();
            observed["segments"] = json!(window.samples);
            observed["truncated"] = json!(window.truncated);
            observed["endRevision"] = json!(window.start + window.samples.len() as u64);
            observed["complete"] = json!(window.watch.limit == window.samples.len());
            report["writers"]["observed"] = observed;
            if let Some(unknown) = report["writers"]["unknown"].as_array_mut() {
                unknown.push(json!({"kind":"commitBoundary","omits":["intermediateWrites","sameValueWrites","innerWriter"]}));
                if window.unknown_keys {
                    unknown.push(json!({"kind":"unobservedMembership","source":"live"}));
                }
                if window.truncated {
                    unknown.push(json!({"kind":"locationLimit","max":MAX_LOCATIONS}));
                }
            }
        }
        report
    }

    fn activate(&mut self, instance: &impl LiveProgram, watch: Watch) {
        self.window = (watch.limit > 0).then(|| {
            let previous = capture(instance, &watch.field);
            let (execution_id, profile) = instance.execution();
            let mut report = json!({"source":"live","scope":"committedChanges","field":watch.field,
                "version":instance.program().map(Release::version),"generation":instance.generation(),
                "executionId":execution_id,"profile":profile,
                "startRevision":instance.state_revision(),"limit":watch.limit});
            if let Some(release) = instance.program() {
                release.stamp(&mut report);
            }
            Window {
                watch,
                start: instance.state_revision(),
                truncated: previous.truncated,
                unknown_keys: previous.unknown_keys,
                previous,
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
            let next = capture(instance, &window.watch.field);
            let last = &window.previous;
            let mut writes = vec![];
            for (path, before) in &last.values {
                match next.values.get(path) {
                    Some(after) if after != before => {
                        writes.push(change(path, Some(before), Some(after)))
                    }
                    None if next.can_confirm_absence(path) => {
                        writes.push(change(path, Some(before), None))
                    }
                    _ => {}
                }
            }
            for (path, after) in &next.values {
                if last.can_confirm_absence(path) && !last.values.contains_key(path) {
                    writes.push(change(path, None, Some(after)));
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
            // 判断缺失只看相邻两次采样，窗口汇总仍记住发生过的截断。
            if last.truncated || next.truncated {
                sample["truncated"] = json!(true);
            }
            window.samples.push(sample);
            window.truncated |= next.truncated;
            window.unknown_keys |= next.unknown_keys;
            window.previous = if window.samples.len() == window.watch.limit {
                Capture::default()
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
fn capture(instance: &impl LiveProgram, field: &str) -> Capture {
    struct Scan<'a> {
        cfg: &'a Config,
        field: &'a str,
        captured: Capture,
    }
    impl Scan<'_> {
        fn member(&mut self, path: &Path, owner: &str, name: &str, value: &Value) {
            if self
                .field
                .strip_prefix(owner)
                .and_then(|tail| tail.strip_prefix('.'))
                .map(|tail| tail.strip_prefix("#member.").unwrap_or(tail))
                == Some(name)
            {
                if self.captured.values.len() == MAX_LOCATIONS {
                    self.captured.truncated = true;
                } else {
                    self.captured.values.insert(path.clone(), value.clone());
                }
            }
        }

        fn visit(&mut self, path: &mut Path, ty: &str, value: &Value) {
            if self.captured.truncated {
                return;
            }
            match self.cfg.layouts.get(ty) {
                Some(Layout::Record(fields)) => {
                    // 无负载枚举按标签序号存放，观察仍用成员名及 unit 负载。
                    if let Some(tags) = fields.variants() {
                        if let Some(tag) = value["$tag"].as_u64().and_then(|i| tags.get(i as usize))
                        {
                            path.push(Step::Value(tag.clone()));
                            self.member(path, ty, tag, &json!({}));
                            path.pop();
                        }
                        return;
                    }
                    for (name, item) in fields.iter() {
                        if let Some(child) = value.get(name) {
                            path.push(Step::Value(name.clone()));
                            self.member(path, ty, name, child);
                            self.visit(path, item, child);
                            path.pop();
                        }
                    }
                }
                Some(Layout::Array(item) | Layout::FixedArray(item, _)) => {
                    if let Some(items) = value.as_array() {
                        for (index, child) in items.iter().enumerate() {
                            if self.captured.truncated {
                                break;
                            }
                            path.push(Step::Value(index.to_string()));
                            self.visit(path, item, child);
                            path.pop();
                        }
                    }
                }
                Some(Layout::Map(index, item)) => {
                    if let Some(items) = value.as_object() {
                        for (key, child) in items {
                            if self.captured.truncated {
                                break;
                            }
                            if let Some(decoded) = self.cfg.keys().parse(index, key) {
                                path.push(Step::Key { key: key.clone() });
                                self.visit(path, index, &decoded);
                                path.pop();
                            } else {
                                self.captured.unknown_keys = true;
                            }
                            path.push(Step::Value(key.clone()));
                            self.visit(path, item, child);
                            path.pop();
                        }
                    }
                }
                Some(Layout::Sum(arms)) if !ty.starts_with("$fn:") => {
                    if let Some(items) = value.as_object() {
                        for (key, child) in items {
                            if let Some(item) = arms.get(key) {
                                path.push(Step::Value(key.clone()));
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
        captured: Capture::default(),
    };
    let (resources, entities) = instance.roots();
    for (id, value) in resources {
        if let Some((ty, _)) = cfg.resources.get(&id) {
            scan.visit(
                &mut vec![Step::Value("resources".into()), Step::Value(id)],
                ty,
                &value,
            );
        }
    }
    for (born, components) in entities {
        for (id, value) in components {
            if let Some(ty) = cfg.components.get(&id) {
                scan.visit(
                    &mut vec![
                        Step::Value("entities".into()),
                        Step::Value(born.to_string()),
                        Step::Value(id),
                    ],
                    ty,
                    &value,
                );
            }
        }
    }
    scan.captured
}
