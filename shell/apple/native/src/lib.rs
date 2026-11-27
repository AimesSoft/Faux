#[path = "../../../../compiler/web/src/handler.rs"]
mod handler;

use std::ffi::{CStr, CString, c_char};

/// # Safety
/// 请求必须是有效的 UTF-8 C 字符串。一次会话的请求须来自同一线程。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn faux_apple_request(request: *const c_char) -> *mut c_char {
    let request = unsafe { CStr::from_ptr(request) }.to_str().unwrap();
    CString::new(handler::handle(request)).unwrap().into_raw()
}

/// # Safety
/// 回复须由本库返回，且尚未释放。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn faux_apple_free(reply: *mut c_char) {
    drop(unsafe { CString::from_raw(reply) });
}
