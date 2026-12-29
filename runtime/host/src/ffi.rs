//! 输入借用至当前函数返回，输出交给调用方且只能由同一函数表释放。
//! 回调同步执行，借用的上下文和写入器不进入等待队列。
use super::{Command, Error, Host, Release};
use faux_exec::external::TypedHandler;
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
type Handle = Mutex<super::worker::Worker>;
type Resolver = unsafe extern "C" fn(Span) -> *mut c_void;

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
    pub open_package: Option<unsafe extern "C" fn(Span, u32, *mut *mut Handle, *mut Buffer) -> u32>,
    pub open_linked: Option<
        unsafe extern "C" fn(Span, Span, Option<Resolver>, *mut *mut Handle, *mut Buffer) -> u32,
    >,
    pub call_typed: unsafe extern "C" fn(
        *const Handle,
        Span,
        Option<Callback>,
        *mut c_void,
        *mut Buffer,
    ) -> u32,
}

static API: Api = Api {
    version: 1,
    size: size_of::<Api>(),
    open,
    call: dispatch::<false>,
    close,
    release,
    #[cfg(feature = "native")]
    open_package: if faux_native::delivery::DYNAMIC_LOADING {
        Some(open_package)
    } else {
        None
    },
    #[cfg(not(feature = "native"))]
    open_package: None,
    #[cfg(feature = "native")]
    open_linked: Some(open_linked),
    #[cfg(not(feature = "native"))]
    open_linked: None,
    call_typed: dispatch::<true>,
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
        Ok(Err(e)) => (status(&e), e.diagnostic()),
        Err(_) => (9, json!({"status":"Panic","error":"host panicked"})),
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
            start(target, move || Host::open(release))
        })
    }
}

unsafe fn start(
    target: *mut *mut Handle,
    init: impl FnOnce() -> Result<Host, Error> + Send + 'static,
) -> Result<Value, Error> {
    let (worker, info) = super::worker::Worker::spawn(init)?;
    unsafe {
        target.write(Box::into_raw(Box::new(Mutex::new(worker))));
    }
    Ok(info)
}

#[cfg(feature = "native")]
unsafe extern "C" fn open_package(
    path: Span,
    profile: u32,
    target: *mut *mut Handle,
    out: *mut Buffer,
) -> u32 {
    use faux_native::delivery::{Executable, Profile};
    unsafe {
        respond(out, || {
            if target.is_null() {
                return Err(Error::Invalid);
            }
            target.write(ptr::null_mut());
            let profile = match profile {
                0 => Profile::default(),
                1 => Profile::Jit,
                2 => Profile::Interpreter,
                _ => return Err(Error::Invalid),
            };
            let path = str::from_utf8(input(path)?)
                .map_err(|_| Error::Invalid)?
                .to_owned();
            start(target, move || {
                let executable = Executable::load(std::path::Path::new(&path), profile)
                    .map_err(Error::Unavailable)?;
                Host::native(executable)
            })
        })
    }
}

#[cfg(feature = "native")]
/// 静态重开时核对发布物和目录来自同一份宿主构建。地址表仍须由宿主提供并信任。
pub fn linked_identity(base: &Release, catalog: &[u8]) -> String {
    format!(
        "faux_linked_{}_{}",
        base.version(),
        faux_pipeline::resume::digest(catalog)
    )
}

#[cfg(feature = "native")]
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct LinkedRevision<'a> {
    // 各归档使用各自的解码上限。借用原始片段也能保留重复字段诊断。
    #[serde(borrow)]
    base: &'a serde_json::value::RawValue,
    #[serde(borrow)]
    current: &'a serde_json::value::RawValue,
}

#[cfg(feature = "native")]
unsafe extern "C" fn open_linked(
    release: Span,
    catalog: Span,
    resolve: Option<Resolver>,
    target: *mut *mut Handle,
    out: *mut Buffer,
) -> u32 {
    use faux_native::{bundle::StaticBundle, delivery::Executable, program::run::Library};
    unsafe {
        respond(out, || {
            if target.is_null() {
                return Err(Error::Invalid);
            }
            target.write(ptr::null_mut());
            let resolver = resolve.ok_or(Error::Invalid)?;
            let text = str::from_utf8(input(release)?).map_err(|_| Error::Invalid)?;
            let bytes = input(catalog)?.to_vec();
            let (release, current) = match serde_json::from_str::<LinkedRevision>(text) {
                Ok(records) => {
                    let base = Release::decode(records.base.get()).map_err(Error::Conflict)?;
                    let id = linked_identity(&base, &bytes);
                    if resolver(Span {
                        data: id.as_ptr(),
                        len: id.len(),
                    })
                    .is_null()
                    {
                        return Err(Error::Unavailable(
                            "基础发布物与静态目录或符号表不同源".into(),
                        ));
                    }
                    let program =
                        Release::decode(records.current.get()).map_err(Error::Conflict)?;
                    let current = (program.version() != base.version()).then_some(program);
                    (base, current)
                }
                Err(_) => (Release::decode(text).map_err(Error::Conflict)?, None),
            };
            let catalog: StaticBundle =
                serde_json::from_slice(&bytes).map_err(|_| Error::Invalid)?;
            let mut symbols = Vec::new();
            for name in catalog.symbols() {
                let addr = resolver(Span {
                    data: name.as_ptr(),
                    len: name.len(),
                });
                if addr.is_null() {
                    return Err(Error::Unavailable(format!("缺少静态入口 {name}")));
                }
                symbols.push((name, addr as usize));
            }
            start(target, move || {
                // StaticBundle 包含本地 Rc 缓存，在实例所有者线程上解码。
                let catalog = serde_json::from_slice(&bytes).map_err(|_| Error::Invalid)?;
                let library = Library::linked_table(
                    symbols
                        .into_iter()
                        .map(|(k, v)| (k, v as *mut c_void))
                        .collect(),
                );
                let executable =
                    Executable::linked_program(release, Default::default(), catalog, library)
                        .map_err(Error::Unavailable)?;
                let executable = match current {
                    Some(program) => executable.prepare(program).map_err(Error::Conflict)?,
                    None => executable,
                };
                Host::native(executable)
            })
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
    let Ok(value) = faux_pipeline::release::decode_document(bytes) else {
        return 1;
    };
    *output = Some(value);
    0
}

unsafe fn callback<const TYPED: bool>(handler: Callback, context: *mut c_void) -> TypedHandler<Value> {
    let address = context as usize;
    Arc::new(move |site, args| {
        let mut request = json!({"entry":site.name,"args":args});
        if TYPED {
            request["layout"] = json!({"params":site.params,"result":site.result});
        }
        let request = request.to_string();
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

unsafe extern "C" fn dispatch<const TYPED: bool>(
    host: *const Handle,
    request: Span,
    handler: Option<Callback>,
    context: *mut c_void,
    out: *mut Buffer,
) -> u32 {
    unsafe {
        respond(out, || {
            let host = host.as_ref().ok_or(Error::Invalid)?;
            let command: Command = faux_pipeline::release::decode_document(input(request)?)
                .map_err(|_| Error::Invalid)?;
            let mut guard = host.try_lock().map_err(|e| match e {
                TryLockError::WouldBlock => Error::Blocked(vec!["另一次工作尚在执行".into()]),
                TryLockError::Poisoned(_) => Error::Failed("宿主不可用".into()),
            })?;
            guard.dispatch(command, handler.map(|f| callback::<TYPED>(f, context)))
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
