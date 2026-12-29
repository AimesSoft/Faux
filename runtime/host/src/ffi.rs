//! 输入借用至当前函数返回，输出交给调用方且只能由同一函数表释放。
//! 回调同步执行，借用的上下文和写入器不进入等待队列。
use super::{Command, Error, Host, Release};
use faux_exec::reference::ExternHandler;
use serde_json::{Value, json};
use std::{
    ffi::c_void,
    panic::{AssertUnwindSafe, catch_unwind},
    ptr, slice,
    sync::{Arc, Mutex, TryLockError},
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Span {
    pub data: *const u8,
    pub len: usize,
}
#[repr(C)]
pub struct Buffer {
    pub data: *mut u8,
    pub len: usize,
}

type Writer = unsafe extern "C" fn(*mut c_void, Span) -> u32;
type Callback = unsafe extern "C" fn(*mut c_void, Span, Writer, *mut c_void) -> u32;
type Handle = Mutex<Host>;

#[repr(C)]
pub struct Api {
    pub version: u32,
    pub size: usize,
    pub open: unsafe extern "C" fn(Span, *mut *mut Handle, *mut Buffer) -> u32,
    pub call: unsafe extern "C" fn(
        *const Handle,
        Span,
        Option<Callback>,
        *mut c_void,
        *mut Buffer,
    ) -> u32,
    pub close: unsafe extern "C" fn(*mut Handle),
    pub release: unsafe extern "C" fn(Buffer),
}

static API: Api = Api {
    version: 1,
    size: size_of::<Api>(),
    open,
    call,
    close,
    release,
};

#[unsafe(no_mangle)]
pub extern "C" fn faux_host_api(version: u32) -> *const Api {
    if version == API.version {
        &API
    } else {
        ptr::null()
    }
}

fn status(err: &Error) -> u32 {
    match err {
        Error::Invalid => 1,
        Error::Stale => 2,
        Error::Blocked(_) => 3,
        Error::Conflict(_) => 4,
        Error::Unavailable(_) => 5,
        Error::Fault(_) => 6,
        Error::Cancelled => 7,
        Error::Failed(_) => 8,
    }
}

unsafe fn input<'a>(bytes: Span) -> Result<&'a [u8], Error> {
    if bytes.data.is_null() || bytes.len > isize::MAX as usize {
        return Err(Error::Invalid);
    }
    Ok(unsafe { slice::from_raw_parts(bytes.data, bytes.len) })
}

unsafe fn respond(out: *mut Buffer, f: impl FnOnce() -> Result<Value, Error>) -> u32 {
    if out.is_null() {
        return 1;
    }
    let (code, result) = match catch_unwind(AssertUnwindSafe(f)) {
        Ok(Ok(v)) => (0, v),
        Ok(Err(e)) => (status(&e), json!({"error":e.to_string()})),
        Err(_) => (9, json!({"error":"host panicked"})),
    };
    let bytes = result.to_string().into_bytes().into_boxed_slice();
    let len = bytes.len();
    unsafe {
        out.write(Buffer {
            data: Box::into_raw(bytes).cast(),
            len,
        });
    }
    code
}

unsafe extern "C" fn open(release: Span, target: *mut *mut Handle, out: *mut Buffer) -> u32 {
    unsafe {
        respond(out, || {
            if target.is_null() {
                return Err(Error::Invalid);
            }
            target.write(ptr::null_mut());
            let text = str::from_utf8(input(release)?).map_err(|_| Error::Invalid)?;
            let release = Release::decode(text).map_err(Error::Conflict)?;
            let host = Host::open(release)?;
            let info = host.status();
            target.write(Box::into_raw(Box::new(Mutex::new(host))));
            Ok(info)
        })
    }
}

unsafe extern "C" fn write(destination: *mut c_void, value: Span) -> u32 {
    if destination.is_null() {
        return 1;
    }
    let output = unsafe { &mut *destination.cast::<Option<Value>>() };
    if output.is_some() {
        return 1;
    }
    let Ok(bytes) = (unsafe { input(value) }) else {
        return 1;
    };
    let Ok(value) = serde_json::from_slice(bytes) else {
        return 1;
    };
    *output = Some(value);
    0
}

unsafe fn callback(handler: Callback, context: *mut c_void) -> ExternHandler {
    let address = context as usize;
    Arc::new(move |entry, args| {
        let request = json!({"entry":entry,"args":args}).to_string();
        let bytes = Span {
            data: request.as_ptr(),
            len: request.len(),
        };
        let mut result = None::<Value>;
        let status = unsafe {
            handler(
                address as *mut c_void,
                bytes,
                write,
                ptr::from_mut(&mut result).cast(),
            )
        };
        if status != 0 {
            return Some(Err(format!("external status {status}")));
        }
        Some(result.ok_or_else(|| "external callback omitted result".to_owned()))
    })
}

unsafe extern "C" fn call(
    host: *const Handle,
    request: Span,
    handler: Option<Callback>,
    context: *mut c_void,
    out: *mut Buffer,
) -> u32 {
    unsafe {
        respond(out, || {
            let host = host.as_ref().ok_or(Error::Invalid)?;
            let command: Command =
                serde_json::from_slice(input(request)?).map_err(|_| Error::Invalid)?;
            let mut guard = host.try_lock().map_err(|e| match e {
                TryLockError::WouldBlock => Error::Blocked(vec!["另一次工作尚在执行".into()]),
                TryLockError::Poisoned(_) => Error::Failed("宿主不可用".into()),
            })?;
            guard.dispatch(command, handler.map(|f| callback(f, context)))
        })
    }
}

unsafe extern "C" fn close(host: *mut Handle) {
    if !host.is_null() {
        drop(unsafe { Box::from_raw(host) });
    }
}

unsafe extern "C" fn release(bytes: Buffer) {
    if !bytes.data.is_null() {
        drop(unsafe { Box::from_raw(ptr::slice_from_raw_parts_mut(bytes.data, bytes.len)) });
    }
}
