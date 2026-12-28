//! Only the worker enables this allocation ceiling. In the player this is
//! the normal system allocator with a single relaxed load.
use std::{
    alloc::{GlobalAlloc, Layout, System},
    sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
};
struct Budget;
const CEILING: usize = 192 * 1024 * 1024;
static ACTIVE: AtomicBool = AtomicBool::new(false);
static LIVE: AtomicUsize = AtomicUsize::new(0);
pub fn trim_cache() -> bool {
    LIVE.load(Relaxed) > 48 * 1024 * 1024
}
pub fn enable() {
    ACTIVE.store(true, Relaxed);
}
fn charge(size: usize) -> bool {
    if !ACTIVE.load(Relaxed) {
        return true;
    }
    let mut old = LIVE.load(Relaxed);
    loop {
        let Some(next) = old.checked_add(size).filter(|&n| n <= CEILING) else {
            return false;
        };
        match LIVE.compare_exchange_weak(old, next, Relaxed, Relaxed) {
            Ok(_) => return true,
            Err(n) => old = n,
        }
    }
}
fn release(size: usize) {
    if ACTIVE.load(Relaxed) {
        let mut old = LIVE.load(Relaxed);
        while let Err(n) =
            LIVE.compare_exchange_weak(old, old.saturating_sub(size), Relaxed, Relaxed)
        {
            old = n;
        }
    }
}
#[global_allocator]
static ALLOCATOR: Budget = Budget;
// SAFETY: layouts and pointer ownership are forwarded unchanged to System.
// Denied allocations always follow the GlobalAlloc null result convention.
unsafe impl GlobalAlloc for Budget {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if !charge(layout.size()) {
            return std::ptr::null_mut();
        }
        let p = unsafe { System.alloc(layout) };
        if p.is_null() {
            release(layout.size())
        }
        p
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        if !charge(layout.size()) {
            return std::ptr::null_mut();
        }
        let p = unsafe { System.alloc_zeroed(layout) };
        if p.is_null() {
            release(layout.size())
        }
        p
    }
    unsafe fn realloc(&self, p: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        let extra = size.saturating_sub(layout.size());
        if !charge(extra) {
            return std::ptr::null_mut();
        }
        let new = unsafe { System.realloc(p, layout, size) };
        if new.is_null() {
            release(extra)
        } else {
            release(layout.size().saturating_sub(size))
        }
        new
    }
    unsafe fn dealloc(&self, p: *mut u8, layout: Layout) {
        unsafe { System.dealloc(p, layout) }
        release(layout.size())
    }
}
