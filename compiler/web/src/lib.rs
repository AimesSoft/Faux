mod handler;

use std::cell::RefCell;

thread_local! {
    static REPLY: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

/// 页面先要一块内存放请求。
#[unsafe(no_mangle)]
pub extern "C" fn faux_alloc(len: usize) -> *mut u8 {
    let mut buffer = Vec::<u8>::with_capacity(len);
    let pointer = buffer.as_mut_ptr();
    std::mem::forget(buffer);
    pointer
}

/// 处理一条请求。回复的地址由返回值给出，长度用 `faux_reply_len` 取；下一次请求之前有效。
///
/// # Safety
/// `pointer` 必须是 `faux_alloc(len)` 给的那一块，并且已经写满 `len` 个字节。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn faux_request(pointer: *mut u8, len: usize) -> *const u8 {
    let bytes = unsafe { Vec::from_raw_parts(pointer, len, len) };
    let reply = handler::handle(&String::from_utf8_lossy(&bytes));
    REPLY.with_borrow_mut(|buffer| {
        *buffer = reply.into_bytes();
        buffer.as_ptr()
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn faux_reply_len() -> usize {
    REPLY.with_borrow(|buffer| buffer.len())
}
