//! 链接时固定调用位置与传输约定。记录同步进入至返回、故障或第一次挂起的区间。
//! 分配另跑一次，用上轮的表预留全部行，量具本身不在被测区间内建表。
use faux_exec::ir::Site;
use serde::Serialize;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    NativeToVm,
    VmToNative,
    AotToJit,
    JitToAot,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct BridgeKey {
    pub caller: String,
    pub site: Option<Site>,
    /// 从当前内联帧向外一直到物理入口。
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub inlined_at: Vec<Site>,
    pub target: String,
    pub direction: Direction,
    /// 只计物理调用窗口。逻辑值传递不把值个数当成字数。
    pub words: Option<(usize, usize)>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct BridgeStats {
    pub key: BridgeKey,
    pub calls: u64,
    /// 包括被调者，扣除其中嵌套的其他已记录区间。未测时为空。
    pub requests: Option<u64>,
}

pub struct Bridge {
    #[cfg(feature = "count")]
    key: Box<BridgeKey>,
}

impl Bridge {
    pub fn link(
        _caller: &str,
        _site: Option<&Site>,
        _target: &str,
        _direction: Direction,
        _words: Option<(usize, usize)>,
    ) -> Self {
        Self {
            #[cfg(feature = "count")]
            key: Box::new(BridgeKey {
                inlined_at: vec![],
                caller: _caller.into(),
                site: _site.cloned(),
                target: _target.into(),
                direction: _direction,
                words: _words,
            }),
        }
    }

    /// 执行形的 Call 和 Next 依次检查互斥、扣费、进入。中端的 Invoke
    /// 已经指向第三步，只有从原始执行形或未拆分的 Enter 链接时需要偏移。
    pub fn link_call(
        caller: &str,
        site: &Site,
        target: &str,
        direction: Direction,
        words: Option<(usize, usize)>,
    ) -> Self {
        let bridge = Self::link(caller, Some(site), target, direction, words);
        #[cfg(feature = "count")]
        let bridge = {
            let mut bridge = bridge;
            bridge.key.site.as_mut().unwrap().ordinal += 2;
            bridge
        };
        bridge
    }

    pub fn inlined_at(&mut self, _site: &Site) {
        #[cfg(feature = "count")]
        self.key.inlined_at.push(_site.clone());
    }

    #[inline]
    pub fn enter(&self) -> Guard {
        #[cfg(feature = "count")]
        {
            imp::enter(&self.key)
        }
        #[cfg(not(feature = "count"))]
        {
            Guard::default()
        }
    }
}

#[cfg(feature = "count")]
mod imp {
    use super::{BridgeKey, BridgeStats};
    use std::{cell::RefCell, marker::PhantomData, rc::Rc};

    #[derive(Default)]
    struct Sample {
        rows: Vec<BridgeStats>,
        read: Option<fn() -> u64>,
        accounted: u64,
        unmatched: bool,
    }

    thread_local! {
        static SAMPLE: RefCell<Option<Sample>> = const { RefCell::new(None) };
    }

    pub(crate) fn start() {
        SAMPLE.with_borrow_mut(|slot| *slot = Some(Sample::default()));
    }

    pub(crate) fn finish() -> Vec<BridgeStats> {
        SAMPLE.with_borrow_mut(|slot| slot.take().map(|sample| sample.rows).unwrap_or_default())
    }

    // 不启动其他计数，避免把 VM 和 JIT 的首次记账分配归到被调用函数。
    pub fn measure_requests(
        expected: &[BridgeStats],
        read: fn() -> u64,
        work: impl FnOnce(),
    ) -> Result<Vec<BridgeStats>, String> {
        let mut rows = expected.to_vec();
        for row in &mut rows {
            row.calls = 0;
            row.requests = Some(0);
        }
        SAMPLE.with_borrow_mut(|slot| {
            if slot.is_some() {
                return Err("请先结束上一次计数");
            }
            *slot = Some(Sample {
                rows,
                read: Some(read),
                ..Sample::default()
            });
            Ok(())
        })?;
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                finish();
            }
        }
        let _reset = Reset;
        work();
        let sample = SAMPLE
            .with_borrow_mut(Option::take)
            .ok_or("分配测量被打断")?;
        if sample.unmatched
            || sample.rows.len() != expected.len()
            || sample
                .rows
                .iter()
                .zip(expected)
                .any(|(a, b)| a.key != b.key || a.calls != b.calls)
        {
            return Err("分配测量与调用计数的路径不同".into());
        }
        Ok(sample.rows)
    }

    #[derive(Default)]
    #[must_use]
    pub struct Guard {
        window: Option<(usize, u64, u64)>,
        _local: PhantomData<Rc<()>>,
    }

    /// 调用原生后若原生再交出子帧，分配计数须等到它返回。首次真正
    /// 挂起或故障则按调用相反顺序结算所有窗口，不保存到下段的续体里。
    #[derive(Default)]
    pub(crate) struct PendingSpans(Vec<(usize, Option<Guard>, Option<Guard>)>);

    impl PendingSpans {
        pub(crate) fn save(&mut self, depth: usize, parent: Option<Guard>, child: Option<Guard>) {
            let active = |span: &Guard| span.window.is_some();
            if child.as_ref().is_some_and(active) || parent.as_ref().is_some_and(active) {
                // 同一层可能既由解释端进入，又转调另一个后端。先关闭内层。
                self.0.push((depth, child, parent));
            }
        }

        pub(crate) fn resume(&mut self, depth: usize) -> Option<Guard> {
            if self.0.last()?.0 != depth { return None; }
            let (_, child, parent) = self.0.pop().unwrap();
            drop(child);
            parent
        }
    }

    impl Drop for PendingSpans {
        fn drop(&mut self) {
            while self.0.pop().is_some() {}
        }
    }

    pub(super) fn enter(key: &BridgeKey) -> Guard {
        record(|row| row == key, || key.clone())
    }

    // 普通值入口在运行时才能确定父帧。不为每次进入分配临时键。
    pub(crate) fn enter_value(
        caller: &str,
        site: Option<&faux_exec::ir::Site>,
        unsplit: bool,
        target: &str,
    ) -> Guard {
        let direction = super::Direction::VmToNative;
        let position = site.map(|s| (&s.node, s.ordinal + 2 * u32::from(unsplit)));
        record(
            |k| {
                k.direction == direction
                    && k.site.as_ref().map(|s| (&s.node, s.ordinal)) == position
                    && k.caller == caller
                    && k.target == target
                    && k.words.is_none()
                    && k.inlined_at.is_empty()
            },
            || BridgeKey {
                caller: caller.into(),
                site: position.map(|(node, ordinal)| faux_exec::ir::Site { node: node.clone(), ordinal }),
                inlined_at: vec![],
                target: target.into(),
                direction,
                words: None,
            },
        )
    }

    fn record(matches: impl Fn(&BridgeKey) -> bool, key: impl FnOnce() -> BridgeKey) -> Guard {
        SAMPLE.with_borrow_mut(|slot| {
            let Some(sample) = slot else {
                return Guard::default();
            };
            let at = match sample.rows.iter().position(|row| matches(&row.key)) {
                Some(index) => index,
                None if sample.read.is_none() => {
                    sample.rows.push(BridgeStats {
                        key: key(),
                        calls: 0,
                        requests: None,
                    });
                    sample.rows.len() - 1
                }
                None => {
                    sample.unmatched = true;
                    return Guard::default();
                }
            };
            sample.rows[at].calls += 1;
            Guard {
                window: sample.read.map(|read| (at, read(), sample.accounted)),
                _local: PhantomData,
            }
        })
    }

    impl Drop for Guard {
        fn drop(&mut self) {
            let Some((at, begin, before)) = self.window else {
                return;
            };
            SAMPLE.with_borrow_mut(|slot| {
                let Some(sample) = slot else { return };
                let Some(read) = sample.read else { return };
                let nested = sample.accounted - before;
                let exclusive = read().wrapping_sub(begin).saturating_sub(nested);
                sample.accounted += exclusive;
                *sample.rows[at].requests.as_mut().unwrap() += exclusive;
            });
        }
    }
}

#[cfg(feature = "count")]
pub(crate) use imp::{PendingSpans, enter_value};
#[cfg(feature = "count")]
pub use imp::{Guard, measure_requests};
#[cfg(feature = "count")]
pub(super) use imp::{finish, start};
#[cfg(not(feature = "count"))]
#[derive(Default)]
pub struct Guard;
#[cfg(not(feature = "count"))]
pub fn measure_requests(
    _: &[BridgeStats],
    _: fn() -> u64,
    _: impl FnOnce(),
) -> Result<Vec<BridgeStats>, String> {
    Err("需要启用 count".into())
}

#[cfg(all(test, feature = "count"))]
mod tests {
    use super::*;
    use crate::count;
    use std::cell::Cell;
    thread_local! { static CALLS: Cell<u64> = const { Cell::new(0) }; }

    #[test]
    fn charge_nested_requests_once_and_reject_non_matching_samples() {
        let a = Bridge::link("parent", None, "inner", Direction::NativeToVm, Some((2, 1)));
        let b = Bridge::link("inner", None, "child", Direction::VmToNative, None);
        let run = || {
            let _outer = a.enter();
            CALLS.set(CALLS.get() + 2);
            for _ in 0..3 {
                let _inner = b.enter();
                CALLS.set(CALLS.get() + 5);
            }
            CALLS.set(CALLS.get() + 1);
        };
        count::start();
        run();
        let stats = count::take();
        let rows = &stats.bridges;
        assert_eq!((rows[0].calls, rows[1].calls), (1, 3));
        assert!(rows.iter().all(|s| s.requests.is_none()));
        assert!(measure_requests(rows, || CALLS.get(), || {}).is_err());
        assert!(measure_requests(&rows[..1], || CALLS.get(), run).is_err());
        let measured = measure_requests(rows, || CALLS.get(), run).unwrap();
        assert_eq!(
            (measured[0].requests, measured[1].requests),
            (Some(3), Some(15))
        );
        assert!(count::take().bridges.is_empty());
    }
}
