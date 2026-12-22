//! 逐函数的分析互不依赖，规模够大时分给几条线程做；结果按原次序收回，与逐个做完全相同。

use crate::ir::Module;
use std::sync::{
    Mutex,
    atomic::{AtomicUsize, Ordering},
};

/// 指令总数不到它就不开线程。
const WORTHWHILE: usize = 2000;

pub(crate) fn map<I: Sync, T: Send>(
    module: &Module,
    items: &[I],
    work: impl Fn(&I) -> T + Sync,
) -> Vec<T> {
    let size: usize = module
        .functions
        .values()
        .flat_map(|function| &function.blocks)
        .map(|block| block.body.len())
        .sum();
    // 浏览器里不能开线程。
    let threads = if cfg!(target_family = "wasm") || size < WORTHWHILE {
        1
    } else {
        std::thread::available_parallelism().map_or(1, |count| count.get()).min(items.len())
    };
    if threads <= 1 {
        return items.iter().map(work).collect();
    }
    let next = AtomicUsize::new(0);
    let results: Vec<Mutex<Option<T>>> = items.iter().map(|_| Mutex::new(None)).collect();
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                while let Some(item) = {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    items.get(index).map(|item| (index, item))
                } {
                    let result = work(item.1);
                    *results[item.0].lock().unwrap() = Some(result);
                }
            });
        }
    });
    results
        .into_iter()
        .map(|result| result.into_inner().unwrap().unwrap())
        .collect()
}
