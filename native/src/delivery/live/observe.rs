//! 可选的现场采样，比较真实工作前后已提交的位置。不会重放外部操作。
//! 以提交的工作为归因单位，同值写入、临时写入和更深的调用者仍然未知。
use super::{Instance, Release, Value};
use faux_exec::{abi::Layout, ir::Config};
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

    fn activate(&mut self, instance: &Instance, watch: Watch) {
        self.window = (watch.limit > 0).then(|| {
            let (previous, truncated) = capture(instance, &watch.field);
            let plan = instance.executable().report();
            let report = json!({"source":"live","scope":"committedChanges","field":watch.field,
                "version":instance.current_release().version(),"generation":instance.generation,
                "executionId":plan.execution_id,"profile":plan.profile,
                "startRevision":instance.revision,"limit":watch.limit});
            Window {
                watch,
                start: instance.revision,
                previous,
                truncated,
                report,
                samples: vec![],
            }
        });
    }

    pub(super) fn finish(
        &mut self,
        instance: &Instance,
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
                json!({"revision":instance.revision,"suspended":suspended,"writes":writes});
            if let Some((entry, args)) = root {
                let plan = instance.executable().report();
                let backend = if plan.aot.contains(entry) {
                    "aot"
                } else if plan.compiled.contains(entry) || plan.reused_jit.contains(entry) {
                    "jit"
                } else if plan.bytecode.contains_key(entry) {
                    "interpreter"
                } else {
                    "unknown"
                };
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

impl Instance {
    /// 覆盖接下来的 limit 次成功提交。limit 为 0 时立即清除记录。
    pub fn observe_field(&self, field: &str, limit: usize) -> Result<Value, String> {
        let mut mail = self.mail.lock().unwrap();
        let mut started = mail.monitor.request(self.current_release(), field, limit)?;
        let watch = mail.monitor.pending.take().unwrap();
        mail.monitor.activate(self, watch);
        started["status"] = json!(if limit == 0 { "Cleared" } else { "Observing" });
        Ok(started)
    }

    /// 与当前工作中的 std.program.inspect_definition 共用同一份现场记录。
    pub fn inspect(&self, id: &str) -> Result<Value, String> {
        let report = self.current_release().inspect(id)?;
        Ok(self.mail.lock().unwrap().monitor.annotate(id, report))
    }
}

// 路径以资源名或实体出生号和组件名开始，再按布局进入记录、容器和变体负载。
// 超出上限时只对两边均能确认存在的位置报告更新，避免把截断误当删除。
fn capture(instance: &Instance, field: &str) -> (Values, bool) {
    struct Scan<'a> {
        cfg: &'a Config,
        field: &'a str,
        values: Values,
        truncated: bool,
    }
    impl Scan<'_> {
        fn visit(&mut self, path: &mut Path, ty: &str, value: &Value) {
            if self.truncated {
                return;
            }
            match self.cfg.layouts.get(ty) {
                Some(Layout::Record(fields)) => {
                    for (name, item) in fields.iter() {
                        if let Some(child) = value.get(name) {
                            path.push(name.clone());
                            if self
                                .field
                                .strip_prefix(ty)
                                .and_then(|tail| tail.strip_prefix('.'))
                                == Some(name)
                            {
                                if self.values.len() == MAX_LOCATIONS {
                                    self.truncated = true;
                                    path.pop();
                                    return;
                                }
                                self.values.insert(path.clone(), child.clone());
                            }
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
                Some(Layout::Sum(arms)) => {
                    if let Some(items) = value.as_object() {
                        for (key, child) in items {
                            if let Some(item) = arms.get(key) {
                                path.push(key.clone());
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
    let cfg = &instance.loaded().program.config;
    let mut scan = Scan {
        cfg,
        field,
        values: Values::new(),
        truncated: false,
    };
    let snapshot = instance.snapshot();
    for (id, value) in snapshot.resources {
        if let Some((ty, _)) = cfg.resources.get(&id) {
            scan.visit(&mut vec!["resources".into(), id], ty, &value);
        }
    }
    for (born, components) in snapshot.entities {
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
