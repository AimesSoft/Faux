//! 普通包提交结构化子任务。每个运行段单独提交，子孙完成后才可领取。
//! 队列只持有按值复制的实参和实例工作，绝不把机器栈或运行时地址交给另一任务。
use super::{Error, Work};
use crate::Loaded;
use faux_exec::{abi::Ty, reference::ExternHandler};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, VecDeque},
    sync::{Arc, Mutex, Weak},
};

#[derive(Clone, Serialize, Deserialize)]
enum Outcome {
    Done(String),
    Failed(String),
    Cancelled,
}

impl Outcome {
    fn value(&self, id: i64) -> Value {
        match self {
            Self::Done(x) => json!({"Done":x}),
            Self::Failed(e) => json!({"Failed":e}),
            Self::Cancelled => json!({"Cancelled":id}),
        }
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskSnapshot {
    last: i64,
    results: BTreeMap<i64, Outcome>,
}

struct Call {
    entry: String,
    args: Vec<Value>,
}

/// 同一根工作提交的直接子任务、孙任务共享一个完成条件。观察方不能延长任务寿命。
#[derive(Clone, Default)]
pub struct Children(Weak<()>);

impl Children {
    pub fn pending(&self) -> bool {
        self.0.strong_count() != 0
    }
}

struct Node<V> {
    group: Arc<()>,
    parent: Option<i64>,
    work: Work<V>,
    call: Option<Call>,
    cleanup: Vec<Call>,
    cleaning: Option<Work<V>>,
    children: usize,
    outcome: Option<Outcome>,
    discard_result: bool,
}

impl<V> Node<V> {
    // 子项先于父项完成，清理也可能再次失败。保留第一个故障，取消优先于正常返回。
    fn record(&mut self, result: Outcome) {
        if matches!(self.outcome, None | Some(Outcome::Done(_)))
            || matches!(self.outcome, Some(Outcome::Cancelled))
                && matches!(result, Outcome::Failed(_))
        {
            self.outcome = Some(result);
        }
    }
}

enum Action {
    Start(i64, Call, Arc<()>),
    OnCancel(i64, Call),
    Cancel(i64),
    Take(i64),
}

struct State<V> {
    saved: TaskSnapshot,
    active: Option<i64>,
    segment: Option<Arc<()>>,
    nodes: BTreeMap<i64, Node<V>>,
    ready: VecDeque<i64>,
    queue_turn: bool,
    actions: Vec<Action>,
    // 只有整步成功才能用新队列的归属替换旧队列。子项可跨越父项的多次挂起。
    suspended: BTreeMap<usize, Arc<()>>,
    staged: BTreeMap<usize, Arc<()>>,
    first: usize,
}

pub struct Tasks<V>(Arc<Mutex<State<V>>>);

impl<V> Clone for Tasks<V> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<V> Default for Tasks<V> {
    fn default() -> Self {
        Self(Arc::new(Mutex::new(State {
            saved: TaskSnapshot::default(),
            active: None,
            segment: None,
            nodes: BTreeMap::new(),
            ready: VecDeque::new(),
            queue_turn: false,
            actions: vec![],
            suspended: BTreeMap::new(),
            staged: BTreeMap::new(),
            first: 0,
        })))
    }
}

fn check(loaded: &Loaded, entry: &str, text: &str) -> Result<Call, String> {
    let region = loaded.message_entry(entry)?;
    let args: Vec<Value> = crate::release::decode_document(text.as_bytes())?;
    let params = &region.header.signature.params;
    if args.len() != params.len() || params.iter().zip(&args).any(|((_,ty),v)|
        !matches!(ty, Ty::Value(t) if faux_exec::check::fits(v,t,&loaded.program.config.layouts))) {
        return Err(format!("子任务 {entry} 需要与签名匹配的按值参数"));
    }
    Ok(Call {
        entry: entry.to_owned(),
        args,
    })
}

impl<V: AsRef<Loaded> + Clone + Send + Sync + 'static> Tasks<V> {
    pub fn bind(&self, loaded: Arc<Loaded>) -> Option<ExternHandler> {
        let methods = crate::program::task_methods(&loaded);
        if methods.is_empty() {
            return None;
        }
        let tasks = self.clone();
        Some(Arc::new(move |entry, args| {
            if !methods.contains(entry) {
                return None;
            }
            let name = entry.strip_prefix("std.tasks::")?;
            let mut state = tasks.0.lock().unwrap();
            let value = match (name, args) {
                ("start_child", [Value::String(entry), Value::String(text)]) => {
                    match check(&loaded, entry, text) {
                        Ok(call) => {
                            let Some(id) = state.saved.last.checked_add(1) else {
                                return Some(Ok(json!({"Error":"子任务编号耗尽"})));
                            };
                            state.saved.last = id;
                            let group = state.segment.get_or_insert_with(|| Arc::new(())).clone();
                            state.actions.push(Action::Start(id, call, group));
                            json!({"Ok":id})
                        }
                        Err(e) => json!({"Error":e}),
                    }
                }
                ("on_cancel", [Value::String(entry), Value::String(text)]) => {
                    // 只允许本子任务登记。不能把捕获的环境、挂起栈或未验证的参数
                    // 延长到清理期，也不能由正在清理的任务再次给自己登记。
                    if let Some(id) = state.active
                        && state.nodes[&id].cleaning.is_none()
                        && loaded.value_entry(entry, false).is_some()
                        && loaded.check_synchronous(entry).is_ok()
                        && let Ok(call) = check(&loaded, entry, text)
                    {
                        state.actions.push(Action::OnCancel(id, call));
                        json!(true)
                    } else {
                        json!(false)
                    }
                }
                ("cancel_child", [id]) => {
                    let id = id.as_i64()?;
                    let mut cursor = state.active;
                    while let Some(active) = cursor {
                        if active == id {
                            return Some(Ok(json!(false)));
                        }
                        cursor = state.nodes[&active].parent;
                    }
                    let can_cancel = state.pending(id)
                        && !state
                            .actions
                            .iter()
                            .any(|a| matches!(a,Action::Cancel(n) if *n==id))
                        && !state
                            .nodes
                            .get(&id)
                            .is_some_and(|job| job.cleaning.is_some() || job.work.cancelled());
                    if can_cancel {
                        state.actions.push(Action::Cancel(id));
                    }
                    json!(can_cancel)
                }
                ("forget_child", [id]) => {
                    let id = id.as_i64()?;
                    let available = state.observable(id);
                    if available {
                        state.actions.push(Action::Take(id));
                    }
                    json!(available)
                }
                ("poll_child", [id]) => {
                    let id = id.as_i64()?;
                    if !state.observable(id) {
                        json!({"Unknown":id})
                    } else if let Some(result) = state.saved.results.get(&id) {
                        let value = result.value(id);
                        state.actions.push(Action::Take(id));
                        value
                    } else {
                        json!({"Pending":id})
                    }
                }
                _ => return None,
            };
            Some(Ok(value))
        }))
    }

    /// 宿主在同一旧工作中重入。调度器进入的子任务已有所属子树，沿用该归属。
    pub fn enter(&self, work: &Work<V>) {
        self.0
            .lock()
            .unwrap()
            .segment
            .get_or_insert_with(|| work.group());
    }

    /// 一个调度步可同时推进多个旧工作，各段启动的子树独立结束。
    pub fn segment_children(&self, old: Option<usize>, next: Option<usize>) -> Children {
        let mut state = self.0.lock().unwrap();
        let current = state.segment.take();
        let group = old
            .and_then(|index| state.suspended.get(&index).cloned())
            .or(current)
            .or_else(|| next.map(|_| Arc::new(())));
        let first = state.first;
        state.first = state.actions.len();
        let Some(group) = group else {
            return Children::default();
        };
        for action in &mut state.actions[first..] {
            if let Action::Start(_, _, origin) = action {
                *origin = group.clone();
            }
        }
        if let Some(index) = next {
            state.staged.insert(index, group.clone());
        }
        Children(Arc::downgrade(&group))
    }

    pub fn commit_step(&self, success: bool, parent: impl FnOnce() -> Work<V>) {
        {
            let mut state = self.0.lock().unwrap();
            state.first = 0;
            let staged = std::mem::take(&mut state.staged);
            if success {
                state.suspended = staged;
            }
        }
        self.commit(success, None, parent);
    }

    /// 工作失败时丢弃提交、取消和领取，已分配的标识不再使用。
    pub fn commit(
        &self,
        success: bool,
        queue: Option<usize>,
        parent: impl FnOnce() -> Work<V>,
    ) -> Children {
        let mut state = self.0.lock().unwrap();
        let actions = std::mem::take(&mut state.actions);
        let mut group = state.segment.take();
        if !success {
            return Children::default();
        }
        if let Some(index) = queue {
            state
                .suspended
                .insert(index, group.get_or_insert_with(|| Arc::new(())).clone());
        }
        let root = std::cell::LazyCell::new(parent);
        for action in actions {
            match action {
                Action::Start(id, call, group) => {
                    let Ok(work) = root.child(&format!("{} #{id}", call.entry)) else {
                        state.saved.results.insert(id, Outcome::Cancelled);
                        continue;
                    };
                    let parent = state.active;
                    if let Some(p) = parent {
                        state.nodes.get_mut(&p).unwrap().children += 1;
                    }
                    state.nodes.insert(
                        id,
                        Node {
                            group,
                            parent,
                            work,
                            call: Some(call),
                            cleanup: Vec::new(),
                            cleaning: None,
                            children: 0,
                            outcome: None,
                            discard_result: false,
                        },
                    );
                    state.ready.push_back(id);
                }
                Action::OnCancel(id, call) => {
                    state.nodes.get_mut(&id).unwrap().cleanup.push(call);
                }
                Action::Cancel(id) => {
                    if let Some(node) = state.nodes.get(&id) {
                        node.work.cancel();
                    }
                }
                Action::Take(id) => {
                    state.saved.results.remove(&id);
                    if let Some(node) = state.nodes.get_mut(&id) {
                        // 父项可能已返回，正在等子孙。释放其返回值，仍向上传播故障和取消。
                        node.discard_result = true;
                        if let Some(Outcome::Done(value)) = &mut node.outcome {
                            *value = String::new();
                        }
                    }
                }
            }
        }
        Children(group.as_ref().map(Arc::downgrade).unwrap_or_default())
    }

    pub fn busy(&self) -> bool {
        !self.0.lock().unwrap().nodes.is_empty()
    }

    /// 一次运行一段。新提交的子项排在本段续体前面，和普通队列轮流推进。
    /// 恢复栈归执行器持有，不能当成新的宿主调用从头执行。
    pub fn advance(
        &self,
        queued: bool,
        run: impl FnOnce(i64, Work<V>, &str, &[Value]) -> Result<Option<Value>, Error>,
    ) -> bool {
        let (id, work, call) = {
            let mut state = self.0.lock().unwrap();
            if std::mem::take(&mut state.queue_turn) && queued {
                return false;
            }
            let Some(id) = state.ready.pop_front() else {
                return false;
            };
            let node = state.nodes.get_mut(&id).unwrap();
            let call = node.call.take().unwrap();
            let work = node.cleaning.as_ref().unwrap_or(&node.work).clone();
            state.segment = Some(node.group.clone());
            state.active = Some(id);
            (id, work, call)
        };
        let result = run(id, work, &call.entry, &call.args);
        let mut state = self.0.lock().unwrap();
        state.active = None;
        state.segment = None;
        let node = state.nodes.get_mut(&id).unwrap();
        match result {
            Ok(None) => {
                node.call = Some(call);
                state.ready.push_back(id);
                state.queue_turn = true;
                return true;
            }
            Ok(Some(value)) if node.outcome.is_none() => {
                node.outcome = Some(Outcome::Done(if node.discard_result {
                    String::new()
                } else {
                    value.to_string()
                }));
            }
            Ok(Some(_)) => {}
            Err(Error::Cancelled) => node.record(Outcome::Cancelled),
            Err(error) => node.record(Outcome::Failed(error.to_string())),
        }
        let mut current = Some(id);
        while let Some(id) = current {
            let node = state.nodes.get_mut(&id).unwrap();
            if node.children != 0 || node.call.is_some() {
                break;
            }
            let cancelled = node.work.cancelled();
            if cancelled {
                node.record(Outcome::Cancelled);
            }
            // 已经取消的任务没有可恢复的旧栈了。每个清理入口单独执行一次，
            // 即使其中一个失败也继续收尾。保留失败供父项和领取方观察。
            if (cancelled
                || node.cleaning.is_some()
                || matches!(node.outcome, Some(Outcome::Cancelled)))
                && let Some(cleanup) = node.cleanup.pop()
            {
                node.cleaning = Some(node.work.cleanup(&cleanup.entry));
                node.call = Some(cleanup);
                state.ready.push_back(id);
                break;
            }
            let node = state.nodes.remove(&id).unwrap();
            current = node.parent;
            let result = node.outcome.unwrap();
            if let Some(p) = current {
                let parent = state.nodes.get_mut(&p).unwrap();
                parent.children -= 1;
                if !matches!(result, Outcome::Done(_)) {
                    parent.record(result.clone());
                }
            }
            if !node.discard_result {
                state.saved.results.insert(id, result);
            }
        }
        state.queue_turn = !state.ready.is_empty();
        true
    }

    pub fn snapshot(&self) -> Result<TaskSnapshot, Error> {
        let s = self.0.lock().unwrap();
        if !s.nodes.is_empty() || !s.actions.is_empty() || !s.suspended.is_empty() {
            return Err(Error::Blocked(vec!["子任务尚未排空".into()]));
        }
        Ok(s.saved.clone())
    }

    pub fn restore(&self, data: TaskSnapshot) -> Result<(), Error> {
        if data.last < 0 || data.results.keys().any(|id| *id < 1 || *id > data.last) {
            return Err(Error::Failed("子任务检查点序号无效".into()));
        }
        self.0.lock().unwrap().saved = data;
        Ok(())
    }
}

impl<V> State<V> {
    // 同段内先启动后放弃也有效。取消和清理按任务寿命判断，独立于领取权。
    fn observable(&self, id: i64) -> bool {
        !self
            .actions
            .iter()
            .any(|a| matches!(a, Action::Take(n) if *n == id))
            && !self.nodes.get(&id).is_some_and(|job| job.discard_result)
            && (self.saved.results.contains_key(&id) || self.pending(id))
    }

    fn pending(&self, id: i64) -> bool {
        self.nodes.contains_key(&id)
            || self
                .actions
                .iter()
                .any(|a| matches!(a,Action::Start(n, ..) if *n==id))
    }
}
