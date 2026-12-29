//! 量具：VM 一侧的动态操作数、调原生的次数、VM 与原生各自独占的墙钟时间。
//!
//! 只在 `count` 特性下计数；不开特性时各函数是空操作，取出的结果全为零。开关是运行时的：
//! [`start`] 之后当前线程开始累计，[`take`] 取走结果并关闭。
//!
//! 时间按"当前由谁执行"切分：进入 VM 的执行循环时切到 VM，调原生入口时切到原生，返回时切回；
//! 原生里再进 VM 也按同样规则切，所以两项都是独占时间，不会把嵌套的一方算两次。

use serde::Serialize;

/// 当前构建是否包含运行计数器。
pub const ENABLED: bool = cfg!(feature = "count");

/// 一次计数的结果。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Stats {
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
}

#[cfg(feature = "count")]
mod imp {
    use super::Stats;
    use std::{cell::RefCell, time::Instant};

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
        by_func: Vec<u64>,
        names: Vec<String>,
        seen: u64,
        last: Option<usize>,
    }

    thread_local! {
        static STATE: RefCell<State> = RefCell::new(State {
            on: false, owner: Owner::Outside, since: Instant::now(), ops: 0, native_calls: 0, native_to_vm: 0, vm_to_native: 0, aot_to_jit: 0, jit_to_aot: 0,
            vm_ns: 0, native_ns: 0, by_func: vec![], names: vec![], seen: 0, last: None,
        });
    }

    pub fn start() {
        STATE.with_borrow_mut(|state| {
            *state = State {
                on: true, owner: Owner::Outside, since: Instant::now(), ops: 0, native_calls: 0, native_to_vm: 0, vm_to_native: 0, aot_to_jit: 0, jit_to_aot: 0,
                vm_ns: 0, native_ns: 0, by_func: vec![], names: vec![], seen: 0, last: None,
            };
        });
    }

    pub fn take() -> Stats {
        STATE.with_borrow_mut(|state| {
            switch_in(state, Owner::Outside);
            state.on = false;
            let regions = state
                .by_func
                .iter()
                .enumerate()
                .filter(|(_, count)| **count != 0)
                .map(|(func, count)| (state.names.get(func).cloned().unwrap_or_else(|| func.to_string()), *count))
                .collect();
            Stats { ops: state.ops, native_calls: state.native_calls, native_to_vm: state.native_to_vm, vm_to_native: state.vm_to_native, vm_ns: state.vm_ns,
                aot_to_jit: state.aot_to_jit, jit_to_aot: state.jit_to_aot,
                native_ns: state.native_ns, regions }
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
            if state.by_func.len() < code.funcs.len() {
                state.by_func.resize(code.funcs.len(), 0);
                state.names = code.funcs.iter().map(|func| func.name.clone()).collect();
            }
            state.last = Some(func);
        })
    }

    /// 离开执行循环时把最后一段记账。
    pub fn flush(count: u64) {
        STATE.with_borrow_mut(|state| {
            if state.on {
                settle(state, count);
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

    pub fn machine_edge(to_jit: bool) {
        STATE.with_borrow_mut(|state| {
            if state.on {
                if to_jit { state.aot_to_jit += 1; } else { state.jit_to_aot += 1; }
            }
        });
    }

    pub fn native_call() {
        STATE.with_borrow_mut(|state| {
            if state.on {
                state.native_calls += 1;
            }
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
    pub fn native_call() {}
}

pub(crate) use imp::{Owner, crossing, flush, native_call, seen, switch};
pub use imp::{machine_edge, start, take};
