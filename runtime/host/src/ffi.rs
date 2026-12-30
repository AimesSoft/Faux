//! 输入借用至当前函数返回，输出交给调用方且只能由同一函数表释放。
//! 回调同步执行，借用的上下文和写入器不进入等待队列。
use super::worker::Format;
use super::{Command, Error, Host, Release};
#[cfg(feature = "native")]
use faux_native::delivery::{Checkpoint, Executable, Profile};
use serde_json::{Value, json};
use std::{
    ffi::c_void,
    panic::{AssertUnwindSafe, catch_unwind},
    ptr, slice,
    sync::{Mutex, TryLockError},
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
    pub resume_package:
        Option<unsafe extern "C" fn(Span, u32, Span, *mut *mut Handle, *mut Buffer) -> u32>,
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
    #[cfg(feature = "native")]
    resume_package: if faux_native::delivery::DYNAMIC_LOADING {
        Some(resume_package)
    } else {
        None
    },
    #[cfg(not(feature = "native"))]
    resume_package: None,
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

// 输入不合法和实例不匹配都使用 v1 的 FAUX_INVALID。只在这里区分原因，
// 避免把 JSON、指针或配置错误误报成另一个实例的计划。
#[derive(Debug)]
pub(super) enum Failure {
    Input(&'static str, String),
    Runtime(Error, Value),
}

impl From<Error> for Failure {
    fn from(error: Error) -> Self {
        let diagnostic = error.diagnostic();
        Self::Runtime(error, diagnostic)
    }
}

unsafe fn input<'a>(bytes: Span) -> Result<&'a [u8], Failure> {
    if bytes.data.is_null() || bytes.len > isize::MAX as usize {
        return Err(Failure::Input("span", "无效的输入缓冲区".into()));
    }
    Ok(unsafe { slice::from_raw_parts(bytes.data, bytes.len) })
}

unsafe fn respond(out: *mut Buffer, f: impl FnOnce() -> Result<Value, Failure>) -> u32 {
    if out.is_null() {
        return 1;
    }
    let (code, result) = match catch_unwind(AssertUnwindSafe(f)) {
        Ok(Ok(v)) => (0, v),
        Ok(Err(Failure::Runtime(e, diagnostic))) => (status(&e), diagnostic),
        Ok(Err(Failure::Input(input, error))) => (
            status(&Error::Invalid),
            json!({"status":"Invalid","input":input,"error":error}),
        ),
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
                return Err(Failure::Input("instance", "缺少实例输出指针".into()));
            }
            target.write(ptr::null_mut());
            let text = str::from_utf8(input(release)?)
                .map_err(|e| Failure::Input("release", e.to_string()))?;
            let release = Release::decode(text).map_err(Error::Conflict)?;
            start(target, move || Host::open(release))
        })
    }
}

unsafe fn start(
    target: *mut *mut Handle,
    init: impl FnOnce() -> Result<Host, Error> + Send + 'static,
) -> Result<Value, Failure> {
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
    unsafe { package(path, profile, None, target, out) }
}

#[cfg(feature = "native")]
unsafe extern "C" fn resume_package(
    path: Span,
    profile: u32,
    saved: Span,
    target: *mut *mut Handle,
    out: *mut Buffer,
) -> u32 {
    unsafe { package(path, profile, Some(saved), target, out) }
}

#[cfg(feature = "native")]
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Saved {
    current: String,
    state: String,
}

#[cfg(feature = "native")]
impl Saved {
    fn decode(self) -> Result<(Release, Checkpoint), Error> {
        let release = Release::decode(&self.current).map_err(Error::Conflict)?;
        Ok((release, Checkpoint::decode(self.state.as_bytes())?))
    }
}

#[cfg(feature = "native")]
unsafe fn package(
    path: Span,
    profile: u32,
    saved: Option<Span>,
    target: *mut *mut Handle,
    out: *mut Buffer,
) -> u32 {
    unsafe {
        respond(out, || {
            if target.is_null() {
                return Err(Failure::Input("instance", "缺少实例输出指针".into()));
            }
            target.write(ptr::null_mut());
            let profile = match profile {
                0 => Profile::default(),
                1 => Profile::Jit,
                2 => Profile::Interpreter,
                _ => {
                    return Err(Failure::Input(
                        "profile",
                        format!("无效的交付配置 {profile}"),
                    ));
                }
            };
            let path = str::from_utf8(input(path)?)
                .map_err(|e| Failure::Input("directory", e.to_string()))?
                .to_owned();
            let saved = saved
                .map(|span| {
                    serde_json::from_slice::<Saved>(input(span)?)
                        .map_err(|e| Failure::Input("checkpoint", e.to_string()))
                })
                .transpose()?;
            start(target, move || {
                let (current, state) = saved.map(Saved::decode).transpose()?.unzip();
                let executable =
                    Executable::load_revision(std::path::Path::new(&path), profile, current)
                        .map_err(Error::Unavailable)?;
                match state {
                    Some(state) => Host::restore(executable, state),
                    None => Host::native(executable),
                }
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
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct LinkedCheckpoint<'a> {
    #[serde(borrow)]
    base: &'a serde_json::value::RawValue,
    resume: Saved,
}

#[cfg(feature = "native")]
unsafe extern "C" fn open_linked(
    release: Span,
    catalog: Span,
    resolve: Option<Resolver>,
    target: *mut *mut Handle,
    out: *mut Buffer,
) -> u32 {
    use faux_native::{bundle::StaticBundle, program::run::Library};
    unsafe {
        respond(out, || {
            if target.is_null() {
                return Err(Failure::Input("instance", "缺少实例输出指针".into()));
            }
            target.write(ptr::null_mut());
            let resolver =
                resolve.ok_or_else(|| Failure::Input("resolver", "缺少静态符号查询函数".into()))?;
            let text = str::from_utf8(input(release)?)
                .map_err(|e| Failure::Input("release", e.to_string()))?;
            let bytes = input(catalog)?.to_vec();
            let mut current = None;
            let mut state = None;
            let resolves = |name: &str| {
                !resolver(Span {
                    data: name.as_ptr(),
                    len: name.len(),
                })
                .is_null()
            };
            let decode_base = |text: &str, reopening: bool| {
                let base = Release::decode(text).map_err(Error::Conflict)?;
                // v1 的早期符号表未声明首次打开时的检查，只允许它们按原约定直开。
                if (reopening || resolves("faux_linked_identity_v1"))
                    && !resolves(&linked_identity(&base, &bytes))
                {
                    return Err(Error::Unavailable(
                        "基础发布物与静态目录或符号表不同源".into(),
                    ));
                }
                Ok(base)
            };
            let release = if let Ok(records) = serde_json::from_str::<LinkedRevision>(text) {
                let base = decode_base(records.base.get(), true)?;
                current = Some(Release::decode(records.current.get()).map_err(Error::Conflict)?);
                base
            } else if let Ok(records) = serde_json::from_str::<LinkedCheckpoint>(text) {
                let base = decode_base(records.base.get(), true)?;
                let (next, checkpoint) = records.resume.decode()?;
                current = Some(next);
                state = Some(checkpoint);
                base
            } else {
                decode_base(text, false)?
            };
            // 两份源码可以共用机器码。重开时仍须使用调用者给出的确切工程，
            // 包括仅改变注释、重新定位或显式脱离工程的版本。
            let (release, current) = match current {
                Some(program) if program.version() == release.version() => (program, None),
                other => (release, other),
            };
            let catalog: StaticBundle = serde_json::from_slice(&bytes)
                .map_err(|e| Failure::Input("catalog", e.to_string()))?;
            let mut symbols = Vec::new();
            for name in catalog.symbols() {
                let addr = resolver(Span {
                    data: name.as_ptr(),
                    len: name.len(),
                });
                if addr.is_null() {
                    return Err(Error::Unavailable(format!("缺少静态入口 {name}")).into());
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
                match state {
                    Some(state) => Host::restore(executable, state),
                    None => Host::native(executable),
                }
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

unsafe fn callback(
    handler: Callback,
    context: *mut c_void,
    request: &[u8],
) -> Result<Value, String> {
    let bytes = Span {
        data: request.as_ptr(),
        len: request.len(),
    };
    let mut result = None::<Value>;
    let status = unsafe { handler(context, bytes, write, ptr::from_mut(&mut result).cast()) };
    if status != 0 {
        return Err(format!("external status {status}"));
    }
    result.ok_or_else(|| "external callback omitted result".to_owned())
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
            let host = host
                .as_ref()
                .ok_or_else(|| Failure::Input("instance", "缺少实例指针".into()))?;
            let command: Command = faux_pipeline::release::decode_document(input(request)?)
                .map_err(|e| Failure::Input("command", e))?;
            let mut guard = host.try_lock().map_err(|e| match e {
                TryLockError::WouldBlock => Error::Blocked(vec!["另一次工作尚在执行".into()]),
                TryLockError::Poisoned(_) => Error::Failed("宿主不可用".into()),
            })?;
            let format = handler.map(|_| if TYPED { Format::Typed } else { Format::Plain });
            // 两种操作都属于当前实例，但只有 submit 使用完成队列。
            let operation = match &command {
                Command::Poll { id } => Some((*id, "begin", "complete")),
                Command::Complete { id, .. } => Some((*id, "submit", "poll")),
                _ => None,
            };
            guard
                .dispatch(command, format, |request| {
                    let handler = handler.ok_or("external callback unavailable")?;
                    callback(handler, context, request)
                })
                .map_err(|error| match (error, operation) {
                    (Failure::Runtime(Error::Invalid, _), Some((id, source, action))) => {
                        Failure::Input(
                            "operation",
                            format!("操作 {id} 来自 {source}，请用 {action} 交付结果"),
                        )
                    }
                    (error, _) => error,
                })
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

#[cfg(test)]
#[test]
fn callback_writer_accepts_one_complete_document_with_the_command_depth_limit() {
    let mut result = None::<Value>;
    let send = |result: &mut Option<Value>, input: &str| {
        let bytes = Span {
            data: input.as_ptr(),
            len: input.len(),
        };
        unsafe { write(ptr::from_mut(result).cast(), bytes) }
    };
    let nested = |n| format!("{}1{}", "[".repeat(n), "]".repeat(n));
    for malformed in [nested(257), "1 2".into(), "{".into()] {
        assert_ne!(send(&mut result, &malformed), 0);
        assert!(result.is_none());
    }
    for n in [127, 128, 256] {
        let input = nested(n);
        assert_eq!(send(&mut result, &input), 0);
        assert_ne!(send(&mut result, "2"), 0);
        assert_eq!(result.take().unwrap().to_string(), input);
    }
}
