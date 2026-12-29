//! 量具：VM 一侧的动态操作数、调原生的次数、VM 与原生各自独占的墙钟时间。
//!
//! 只在 `count` 特性下计数；不开特性时各函数是空操作，取出的结果全为零。开关是运行时的：
//! [`start`] 之后当前线程开始累计，[`take`] 取走结果并关闭。
//!
//! 时间按"当前由谁执行"切分：进入 VM 的执行循环时切到 VM，调原生入口时切到原生，返回时切回；
//! 原生里再进 VM 也按同样规则切，所以两项都是独占时间，不会把嵌套的一方算两次。

use serde::Serialize;

mod bridge;
#[cfg(feature = "count")]
pub(crate) use bridge::{Guard, PendingSpans, enter_value};
pub use bridge::{Bridge, BridgeKey, BridgeStats, Direction, measure_requests};

/// 当前构建是否包含运行计数器。
pub const ENABLED: bool = cfg!(feature = "count");

/// 进入已物化的 JIT 区域。挂起后的重新进入单列，不增加跨界调用数。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct JitVisits {
    pub calls: u64,
    pub resumes: u64,
}

/// 会话在解析机器码符号后绑定，未启用计数的构建不保存名字。
pub struct JitEntry {
    #[cfg(feature = "count")]
    name: Option<Box<str>>,
}

impl JitEntry {
    pub fn link(_name: &str, _jit: bool) -> Self {
        Self {
            #[cfg(feature = "count")]
            name: _jit.then(|| _name.into()),
        }
    }

    #[inline]
    pub fn visit(&self, _resume: bool) {
        #[cfg(feature = "count")]
        if let Some(name) = &self.name {
            imp::visit(name, _resume);
        }
    }
}

/// 一次计数的结果。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Stats {
    /// 调用点的同步传输。总数仍以实际进入后端的计数为准。
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub bridges: Vec<BridgeStats>,
    /// VM 分派的操作数（与 `Driver` 的分派计数同口径）。
    pub ops: u64,
    /// VM 调进原生入口（含恢复原生续体）的次数。
    pub native_calls: u64,
    /// 已发生的普通调用或 next，排除宿主根、任务入口、恢复和同后端调用。
    pub native_to_vm: u64,
    pub vm_to_native: u64,
    /// 机器码之间的实际跨实现调用，不含根或恢复。
    pub aot_to_jit: u64,
    pub jit_to_aot: u64,
    /// VM 独占的墙钟时间。
    pub vm_ns: u64,
    /// 原生独占的墙钟时间。
    pub native_ns: u64,
    /// 按区域分的操作数，只列非零项。
    pub regions: std::collections::BTreeMap<String, u64>,
    /// 包含宿主根、同后端调用与继续执行。只列真正进入机器码的区域。
    pub jit_regions: std::collections::BTreeMap<String, JitVisits>,
}

#[cfg(feature = "count")]
mod imp {
    use super::Stats;
    use std::{cell::RefCell, collections::BTreeMap, time::Instant};

    #[derive(Clone, Copy, PartialEq, Eq)]
    pub enum Owner {
        Outside,
        Vm,
        Native,
    }

    struct State {
        on: bool,
        owner: Owner,
        since: Instant,
        ops: u64,
        native_calls: u64,
        native_to_vm: u64,
        vm_to_native: u64,
        aot_to_jit: u64,
        jit_to_aot: u64,
        vm_ns: u64,
        native_ns: u64,
        jit_regions: BTreeMap<String, super::JitVisits>,
        by_func: Vec<u64>,
        names: Vec<String>,
        previous: BTreeMap<String, u64>,
        seen: u64,
        last: Option<usize>,
    }

    thread_local! {
        static STATE: RefCell<State> = RefCell::new(State {
            on: false, owner: Owner::Outside, since: Instant::now(), ops: 0, native_calls: 0, native_to_vm: 0, vm_to_native: 0, aot_to_jit: 0, jit_to_aot: 0,
            vm_ns: 0, native_ns: 0, jit_regions: BTreeMap::new(), by_func: vec![], names: vec![], previous: BTreeMap::new(), seen: 0, last: None,
        });
    }

    pub fn start() {
        super::bridge::start();
        STATE.with_borrow_mut(|state| {
            *state = State {
                on: true, owner: Owner::Outside, since: Instant::now(), ops: 0, native_calls: 0, native_to_vm: 0, vm_to_native: 0, aot_to_jit: 0, jit_to_aot: 0,
                vm_ns: 0, native_ns: 0, jit_regions: BTreeMap::new(), by_func: vec![], names: vec![], previous: BTreeMap::new(), seen: 0, last: None,
            };
        });
    }

    pub fn take() -> Stats {
        STATE.with_borrow_mut(|state| {
            switch_in(state, Owner::Outside);
            state.on = false;
            let mut regions = std::mem::take(&mut state.previous);
            for (name, count) in state.names.iter().zip(&state.by_func) {
                if *count != 0 {
                    *regions.entry(name.clone()).or_default() += count;
                }
            }
            Stats { bridges: super::bridge::finish(), ops: state.ops, native_calls: state.native_calls, native_to_vm: state.native_to_vm, vm_to_native: state.vm_to_native, vm_ns: state.vm_ns,
                aot_to_jit: state.aot_to_jit, jit_to_aot: state.jit_to_aot,
                native_ns: state.native_ns, regions, jit_regions: std::mem::take(&mut state.jit_regions) }
        })
    }

    fn switch_in(state: &mut State, owner: Owner) -> Owner {
        let now = Instant::now();
        let elapsed = now.duration_since(state.since).as_nanos() as u64;
        match state.owner {
            Owner::Vm => state.vm_ns += elapsed,
            Owner::Native => state.native_ns += elapsed,
            Owner::Outside => {}
        }
        state.since = now;
        std::mem::replace(&mut state.owner, owner)
    }

    pub fn switch(owner: Owner) -> Owner {
        STATE.with_borrow_mut(|state| if state.on { switch_in(state, owner) } else { owner })
    }

    /// 执行循环每轮开头报一次：上次报到现在分派的操作记到上次报的区域，再记下这次的区域。
    pub fn seen(code: &crate::Code, func: usize, count: u64) {
        STATE.with_borrow_mut(|state| {
            if !state.on {
                return;
            }
            settle(state, count);
            if state.last != Some(func) {
                if state.by_func.len() < code.funcs.len() {
                    state.by_func.resize(code.funcs.len(), 0);
                    state.names.resize_with(code.funcs.len(), String::new);
                }
                // 下一次工作可能换了程序，同一函数号不一定还是原区域。
                let name = &code.funcs[func].name;
                if state.names[func] != *name {
                    let prior = std::mem::replace(&mut state.names[func], name.clone());
                    let count = std::mem::take(&mut state.by_func[func]);
                    if count != 0 { *state.previous.entry(prior).or_default() += count; }
                }
            }
            state.last = Some(func);
        })
    }

    /// 离开执行循环时把最后一段记账。
    pub fn flush(count: u64) {
        STATE.with_borrow_mut(|state| {
            if state.on {
                settle(state, count);
                // 下一次进入可能属于另一个驱动器，不能跨会话相减分派计数。
                state.last = None;
            }
        })
    }

    fn settle(state: &mut State, count: u64) {
        let delta = count.wrapping_sub(state.seen);
        state.seen = count;
        if let Some(func) = state.last {
            state.ops += delta;
            state.by_func[func] += delta;
        }
    }

    pub fn crossing(to_native: bool) {
        STATE.with_borrow_mut(|state| {
            if state.on {
                if to_native { state.vm_to_native += 1; } else { state.native_to_vm += 1; }
            }
        });
    }

    pub(super) fn visit(name: &str, resume: bool) {
        STATE.with_borrow_mut(|state| {
            if !state.on { return; }
            let visits = match state.jit_regions.get_mut(name) {
                Some(counts) => counts,
                None => state.jit_regions.entry(name.into()).or_default(),
            };
            if resume { visits.resumes += 1; } else { visits.calls += 1; }
        });
    }

    pub fn machine_edge(to_jit: bool) {
        STATE.with_borrow_mut(|state| {
            if state.on {
                if to_jit { state.aot_to_jit += 1; } else { state.jit_to_aot += 1; }
            }
        });
    }

    /// 在交给原生入口前结清调用者的指令。原生代码可通过宿主进入另一个驱动器。
    pub fn enter_native(count: u64) -> Owner {
        STATE.with_borrow_mut(|state| {
            if !state.on { return Owner::Native; }
            settle(state, count);
            state.last = None;
            state.native_calls += 1;
            switch_in(state, Owner::Native)
        })
    }
}

#[cfg(not(feature = "count"))]
mod imp {
    use super::Stats;

    #[derive(Clone, Copy, PartialEq, Eq)]
    pub enum Owner {
        Vm,
        Native,
    }
    pub fn start() {}
    pub fn take() -> Stats {
        Stats::default()
    }
    #[inline(always)]
    pub fn switch(owner: Owner) -> Owner {
        owner
    }
    #[inline(always)]
    pub fn seen(_: &crate::Code, _: usize, _: u64) {}
    #[inline(always)]
    pub fn flush(_: u64) {}
    #[inline(always)]
    pub fn crossing(_: bool) {}
    #[inline(always)]
    pub fn machine_edge(_: bool) {}
    #[inline(always)]
    pub fn enter_native(_: u64) -> Owner { Owner::Native }
}

pub(crate) use imp::{Owner, crossing, enter_native, flush, seen, switch};
pub use imp::{machine_edge, start, take};

#[cfg(all(feature = "count", test))]
#[test]
fn counters_in_different_sessions_and_revisions_have_independent_baselines() {
    let mut code = crate::compile_text(include_str!("../loads/query.exec")).unwrap();
    let name = code.funcs[0].name.clone();
    start();
    seen(&code, 0, 300);
    flush(304);
    seen(&code, 0, 0);
    flush(7);
    code.funcs[0].name = "updated".into();
    seen(&code, 0, 5);
    flush(6);
    let stats = take();
    assert_eq!(stats.ops, 12);
    assert_eq!(stats.regions[&name], 11);
    assert_eq!(stats.regions["updated"], 1);
}
