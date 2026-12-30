//! 静态地址表。正常局直接返回原始入口；计时后的重放局在同一 ABI 下记下实际走过的入口。

use faux_native::program::run::Bridge;
use std::{cell::RefCell, collections::BTreeSet, ffi::c_void};

thread_local! {
    static ENTERED: RefCell<BTreeSet<&'static str>> = const { RefCell::new(BTreeSet::new()) };
}

macro_rules! address {
    (bridge, $name:ident, $trace:expr) => {
        address!($name, $trace, context: *mut c_void, meter: *mut u64, site: *mut u64,
            callback: Bridge, result: *mut u64, args: *const u64, activation: *const u64, metered: u64)
    };
    (hosted, $name:ident, $trace:expr) => {
        address!($name, $trace, context: *const faux_native::bundle::RegionContextV2, data: *mut c_void)
    };
    (helper, $name:ident, $trace:expr) => {{
        unsafe extern "C" { fn $name(context: *const faux_native::bundle::RegionContext, data: *mut c_void) -> u32; }
        $name as *mut c_void
    }};
    ($name:ident, $trace:expr, $($arg:ident: $ty:ty),+) => {{
        unsafe extern "C" { fn $name($($arg: $ty),+) -> u32; }
        unsafe extern "C" fn traced($($arg: $ty),+) -> u32 {
            ENTERED.with_borrow_mut(|set| set.insert(stringify!($name)));
            unsafe { $name($($arg),+) }
        }
        if $trace { traced as *mut c_void } else { $name as *mut c_void }
    }};
}

include!(concat!(env!("FAUX_STATIC"), "/symbols.rs"));

pub fn resolve(name: &str) -> Option<*mut c_void> {
    symbol(name, false)
}
pub fn trace(name: &str) -> Option<*mut c_void> {
    symbol(name, true)
}

#[cfg(any(not(feature = "gpu"), target_os = "macos", target_abi = "sim"))]
pub fn take(image: &faux_native::program::Image) -> BTreeSet<String> {
    let seen = ENTERED.take();
    image
        .symbols
        .iter()
        .filter(|(_, id)| seen.contains(format!("region{id}").as_str()))
        .map(|(name, _)| name.clone())
        .chain(
            image
                .hosted_symbols()
                .filter(|(symbol, _)| seen.contains(symbol))
                .map(|(_, name)| name.to_owned()),
        )
        .collect()
}
