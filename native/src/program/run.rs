use super::*;
mod interpreted;
mod inputs;
mod mixed;
mod scheduler;
mod scalar;
pub(super) use scalar::leaf_adapter;
pub(crate) use mixed::encode_word;
mod value_vm;
#[cfg(test)]
mod hosted_tests;
use faux_exec::{
    abi::{Names, QueryAccess},
    model::Fault,
    reference::{Event, ExecutionFault},
};
use faux_exec::key::Keys;
use faux_runtime as rt;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::{
    borrow::Cow,
    cell::{Cell, RefCell},
    collections::{HashMap, VecDeque},
    ffi::c_void,
    path::Path,
    ptr,
    rc::Rc,
};
pub use inputs::PreparedInputs;
pub use value_vm::ValueVmCode;
pub use mixed::MixedTable;
pub(crate) use mixed::bridge_failures;
pub use scheduler::MixedScheduler;

#[repr(C)]
struct Bytes {
    data: *mut u8,
    len: usize,
}
#[repr(C)]
struct NativeRoot {
    born: u64,
    install: u64,
    id: u32,
    kind: u32,
}
unsafe extern "C" {
    fn n3_v1_new() -> *mut c_void;
    fn n3_v1_free(world: *mut c_void);
    fn n3_v1_begin(world: *mut c_void);
    fn n3_v1_finish(world: *mut c_void, rollback: u32);
    fn n3_v1_command(world: *mut c_void, data: *const u8, len: usize, result: *mut Bytes) -> u32;
    fn n3_v1_bytes_free(bytes: Bytes);
    fn n3_v1_open(world: *mut c_void, query: *const c_void) -> *mut c_void;
    fn n3_v1_next(world: *const c_void, cursor: *mut c_void, born: *mut u64) -> u32;
    fn n3_v1_words(
        world: *mut c_void,
        root: NativeRoot,
        has_side: u32,
        side: u32,
        out: *mut *mut u64,
    ) -> u32;
    fn n3_v1_array(
        world: *mut c_void,
        root: NativeRoot,
        has_side: u32,
        side: u32,
        out: *mut *mut u64,
        len: *mut usize,
    ) -> u32;
}

#[cfg(not(faux_static_runtime))]
use std::ffi::CString;

#[cfg(all(unix, not(faux_static_runtime)))]
unsafe extern "C" {
    fn dlopen(file: *const std::ffi::c_char, mode: std::ffi::c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const std::ffi::c_char) -> *mut c_void;
    fn dlerror() -> *const std::ffi::c_char;
    fn dlclose(handle: *mut c_void) -> std::ffi::c_int;
}

#[cfg(all(windows, not(faux_static_runtime)))]
#[link(name = "kernel32")]
unsafe extern "system" {
    fn LoadLibraryW(path: *const u16) -> *mut c_void;
    fn GetProcAddress(handle: *mut c_void, name: *const std::ffi::c_char) -> *mut c_void;
    fn FreeLibrary(handle: *mut c_void) -> i32;
}

struct World(*mut c_void);
fn world_fault(fault: rt::Fault) -> u32 {
    match fault {
        rt::Fault::InvalidLocation => 5,
        rt::Fault::AlreadyInstalled => 6,
        rt::Fault::ResumeMismatch => unreachable!("非恢复操作返回版本错误"),
    }
}
impl World {
    fn fast(&self) -> &rt::Fast {
        unsafe { &*self.0.cast::<rt::Fast>() }
    }
    fn fast_mut(&mut self) -> &mut rt::Fast {
        unsafe { &mut *self.0.cast::<rt::Fast>() }
    }
    fn new() -> Self {
        Self(unsafe { n3_v1_new() })
    }
    fn begin(&mut self) {
        unsafe { n3_v1_begin(self.0) }
    }
    fn finish(&mut self, rollback: bool) {
        unsafe { n3_v1_finish(self.0, rollback.into()) }
    }
    fn command<T: DeserializeOwned>(&self, command: Value) -> Result<T, u32> {
        let request = serde_json::to_vec(&command).unwrap();
        let mut result = std::mem::MaybeUninit::uninit();
        let status =
            unsafe { n3_v1_command(self.0, request.as_ptr(), request.len(), result.as_mut_ptr()) };
        match status {
            0 => unsafe {
                let bytes = result.assume_init();
                let value =
                    serde_json::from_slice(std::slice::from_raw_parts(bytes.data, bytes.len));
                n3_v1_bytes_free(bytes);
                Ok(value.expect("运行时 C 接口结果不合约定"))
            },
            1 => Err(5),
            2 => Err(6),
            _ => panic!("运行时 C 接口错误：{status}，{command}"),
        }
    }
    fn effect(&self, command: Value) -> Result<(), u32> {
        self.command::<Value>(command).map(drop)
    }
    fn open(&self, query: &rt::Query) -> rt::Cursor {
        let cursor = unsafe { n3_v1_open(self.0, ptr::from_ref(query).cast()) };
        *unsafe { Box::from_raw(cursor.cast::<rt::Cursor>()) }
    }
    fn next(&self, cursor: &mut rt::Cursor) -> Option<u64> {
        let mut born = 0;
        match unsafe { n3_v1_next(self.0, ptr::from_mut(cursor).cast(), &mut born) } {
            0 => Some(born),
            5 => None,
            status => unreachable!("查询游标返回未知状态：{status}"),
        }
    }
    fn row(&self, query: &rt::Query, born: u64) -> Result<rt::Row, u32> {
        let component = |id| self.fast().component(born, id).map_err(world_fault);
        let root_place = |root| rt::Place { root, path: vec![] };
        let required = query
            .required
            .iter()
            .map(|&id| component(id).map(root_place))
            .collect::<Result<_, _>>()?;
        let optional = query
            .optional
            .iter()
            .map(|&id| match component(id) {
                Ok(root) => self.command(json!({"Read":root_place(root)})).map(Some),
                Err(5) => Ok(None),
                Err(error) => Err(error),
            })
            .collect::<Result<_, _>>()?;
        Ok(rt::Row {
            born,
            required,
            optional,
        })
    }
}
impl Drop for World {
    fn drop(&mut self) {
        unsafe { n3_v1_free(self.0) }
    }
}

pub struct Library(Symbols);

enum Symbols {
    Overlay(Rc<Library>, Names<std::sync::Arc<crate::jit::Machine>>),
    #[cfg(not(faux_static_runtime))]
    Dynamic(*mut c_void),
    Linked(fn(&str) -> Option<*mut c_void>),
    Table(Names<*mut c_void>),
}

impl Library {
    pub(crate) fn overlay(base: Rc<Self>, machines: Names<std::sync::Arc<crate::jit::Machine>>) -> Rc<Self> {
        if machines.is_empty() { base } else { Rc::new(Self(Symbols::Overlay(base, machines))) }
    }

    fn jit_sites(&self, index: usize) -> Option<std::sync::Arc<[Site]>> {
        let Symbols::Overlay(_, entries) = &self.0 else { return None };
        entries.get(&format!("region{index}")).map(|machine| machine.sites.clone())
    }

    /// 静态链接的镜像只从构建时生成的地址表取入口，不查进程的动态符号。
    ///
    /// # Safety
    /// 地址表须与镜像同源，所有入口的 ABI 必须匹配，且在整个进程内有效。
    pub unsafe fn linked(resolve: fn(&str) -> Option<*mut c_void>) -> Self {
        Self(Symbols::Linked(resolve))
    }

    /// 保存宿主提供的静态入口表。多个应用的符号名可以相同。
    ///
    /// # Safety
    /// 调用方确保每个地址与构建清单的 ABI 相符，且在整个进程内有效。
    pub unsafe fn linked_table(symbols: Names<*mut c_void>) -> Self {
        Self(Symbols::Table(symbols))
    }

    /// # Safety
    /// 路径必须指向当前进程信任的动态库；装载会执行其初始化代码。
    #[cfg(not(faux_static_runtime))]
    pub unsafe fn open(path: &Path) -> Result<Self, String> {
        #[cfg(unix)]
        let handle = {
            let path =
                CString::new(path.as_os_str().as_encoded_bytes()).map_err(|_| "路径含空字节")?;
            unsafe { dlopen(path.as_ptr(), 2) }
        };
        #[cfg(windows)]
        let handle = {
            use std::os::windows::ffi::OsStrExt;
            let mut path: Vec<_> = path.as_os_str().encode_wide().collect();
            if path.contains(&0) {
                return Err("路径含空字符".into());
            }
            path.push(0);
            unsafe { LoadLibraryW(path.as_ptr()) }
        };
        if handle.is_null() {
            return Err(dl_error());
        }
        Ok(Self(Symbols::Dynamic(handle)))
    }
    #[cfg(faux_static_runtime)]
    pub unsafe fn open(_: &Path) -> Result<Self, String> {
        Err("此目标只接受随宿主静态链接的原生入口".into())
    }

    fn entry(&self, index: usize) -> Result<Entry, String> {
        let target = self.symbol(&format!("region{index}"))?;
        Ok(unsafe { std::mem::transmute::<*mut c_void, Entry>(target) })
    }
    pub fn symbol(&self, name: &str) -> Result<*mut c_void, String> {
        match &self.0 {
            Symbols::Overlay(base, machines) => match machines.get(name) {
                Some(machine) => machine.address(name).ok_or_else(|| format!("JIT 缺入口 {name}")),
                None => base.symbol(name),
            },
            Symbols::Linked(resolve) => resolve(name).ok_or_else(|| format!("静态镜像缺少入口 {name}")),
            Symbols::Table(entries) => entries.get(name).copied()
                .filter(|p| !p.is_null()).ok_or_else(||format!("静态镜像缺少入口 {name}")),
            #[cfg(not(faux_static_runtime))]
            Symbols::Dynamic(handle) => {
                let name = CString::new(name).map_err(|_| "符号含空字节")?;
                #[cfg(unix)]
                let target = unsafe { dlsym(*handle, name.as_ptr()) };
                #[cfg(windows)]
                let target = unsafe { GetProcAddress(*handle, name.as_ptr()) };
                if target.is_null() {
                    return Err(dl_error());
                }
                Ok(target)
            }
        }
    }
}
#[cfg(all(unix, not(faux_static_runtime)))]
fn dl_error() -> String {
    let message = unsafe { dlerror() };
    if message.is_null() {
        return "动态镜像没有提供有效地址".into();
    }
    unsafe { std::ffi::CStr::from_ptr(message) }.to_string_lossy().into_owned()
}
#[cfg(all(windows, not(faux_static_runtime)))]
fn dl_error() -> String {
    std::io::Error::last_os_error().to_string()
}
#[cfg(not(faux_static_runtime))]
impl Drop for Library {
    fn drop(&mut self) {
        let Symbols::Dynamic(handle) = self.0 else { return };
        unsafe {
            #[cfg(unix)]
            dlclose(handle);
            #[cfg(windows)]
            FreeLibrary(handle);
        }
    }
}
pub type Bridge =
    unsafe extern "C" fn(*mut c_void, u64, u64, u64, u64, *mut u64, *const u64) -> u32;
type Entry = unsafe extern "C" fn(
    *mut c_void,
    *mut u64,
    *mut u64,
    Bridge,
    *mut u64,
    *const u64,
    *const u64,
    u64,
) -> u32;
pub type Dispatch = unsafe extern "C" fn(
    usize,
    *mut c_void,
    *mut u64,
    *mut u64,
    Bridge,
    *mut u64,
    *const u64,
    *const u64,
    u64,
) -> u32;

#[derive(serde::Deserialize)]
struct LinkedProgram {
    program: String,
    symbols: BTreeMap<String, usize>,
    sites: Vec<Site>,
    systems: Vec<String>,
    views: Vec<String>,
    kickoff: Option<String>,
    inputs: Vec<Vec<(String, Value)>>,
    frames: u64,
    budget: u64,
    fuel: u64,
    runtime_ids: [Vec<String>; 5],
}

/// # Safety
/// 静态入口及生成的描述数据必须来自同一镜像。
pub unsafe fn play_linked(
    spec: &str,
    dispatch: Dispatch,
    frames: Option<u64>,
) -> Result<(), String> {
    let spec: LinkedProgram =
        serde_json::from_str(spec).map_err(|error| format!("静态描述格式错误：{error}"))?;
    let program = spec.program.parse()?;
    let ids = runtime_ids(&program);
    if numbered_ids(&ids) != spec.runtime_ids {
        return Err("静态镜像编号与会话不符".into());
    }
    let image = Image {
        scalar_entries: Default::default(),
        heap_calls: Default::default(),
        ll: String::new(),
        symbols: spec.symbols,
        sites: spec.sites,
        direct_ids: Some(ids.clone()),
        region_fields: false,
        sealed_pairs: false,
        hosted: Vec::new(),
        hosted_data: Default::default(),
        shared: None,
        fallbacks: vec![],
    };
    let setup_start = std::env::var_os("N6_SETUP_TIME").map(|_| std::time::Instant::now());
    let mut session = unsafe { Session::linked_with_ids(&program, &image, dispatch, &ids)? };
    let report = |failure: ExecutionFault| {
        format!(
            "执行故障：{:?} {}.{} {}",
            failure.kind, failure.frame, failure.segment, failure.site
        )
    };
    if let Some(target) = &spec.kickoff {
        session
            .root(target, spec.budget, spec.fuel)
            .map_err(report)?;
    }
    if let Some(start) = setup_start {
        eprintln!("setup_ns={}", start.elapsed().as_nanos());
    }
    let mut inputs = spec.inputs.into_iter();
    let trace = std::env::var_os("N6_TRACE").is_some();
    let codec = trace.then(|| faux_vm::extern_json::JsonExtern::new(&program, session.runtime_ids()));
    let warmup = std::env::var("N6_WARMUP")
        .ok()
        .map(|s| s.parse::<u64>().map_err(|_| "预热帧数不合法"))
        .transpose()?;
    let mut started = None;
    for frame in 0..frames.unwrap_or(spec.frames) {
        if warmup == Some(frame) {
            started = Some(std::time::Instant::now());
        }
        let events = inputs
            .next()
            .unwrap_or_default()
            .into_iter()
            .map(|(layout, value)| Event { layout, value })
            .collect();
        session
            .step(&spec.systems, events, spec.budget, spec.fuel)
            .map_err(report)?;
        let sim_requests = session.host_requests.len();
        let view_errors = session.views(&spec.views, spec.budget, spec.fuel);
        if let Some(codec) = &codec {
            let mut overlay = session.overlay.clone();
            for request in &session.host_requests[sim_requests..] {
                overlay.push(json!(codec.request(request)?));
            }
            let resources = program
                .config
                .resources
                .keys()
                .filter(|id| !id.starts_with("$literal:"))
                .map(|id| (id, session.resource(id)))
                .collect::<BTreeMap<_, _>>();
            println!(
                "{}",
                json!({"frame":session.frame(),"tasks":session.task_count(),"fault":null,
                "resources":resources,"entities":session.entities(),"output":session.output,"log":session.log,
                "overlay":overlay,"viewErrors":view_errors.iter().map(|failure| json!([failure.kind,failure.frame,failure.segment,failure.site])).collect::<Vec<_>>(),
                "events":session.events.iter().map(|event| json!([event.layout,event.value])).collect::<Vec<_>>() })
            );
        }
    }
    if let Some(started) = started {
        eprintln!("{}", started.elapsed().as_nanos());
    }
    if trace {
        return Ok(());
    }
    let resources = program
        .config
        .resources
        .keys()
        .map(|name| (name, session.resource(name)))
        .collect::<BTreeMap<_, _>>();
    println!(
        "{}",
        json!({"frame":session.frame(), "resources":resources, "entities":session.entities()})
    );
    Ok(())
}

pub struct DynamicEntries<'a> {
    entries: BTreeMap<String, Entry>,
    bridge: Bridge,
    _library: &'a Library,
}

struct TableDispatch<'a> {
    image: &'a Image,
    entries: DynamicEntries<'a>,
    checked: BTreeMap<String, usize>,
    pairs: Option<super::region::PairFields>,
}

pub struct LinkedEntries(Dispatch);

pub trait Entries {
    /// # Safety
    /// 参数必须符合所绑定镜像的调用 ABI。
    unsafe fn invoke(
        &self,
        name: &str,
        index: usize,
        context: *mut c_void,
        meter: *mut u64,
        site: *mut u64,
        result: *mut u64,
        args: *const u64,
        activation: *const u64,
        metered: bool,
    ) -> u32;
}
impl Entries for DynamicEntries<'_> {
    unsafe fn invoke(
        &self,
        name: &str,
        _: usize,
        context: *mut c_void,
        meter: *mut u64,
        site: *mut u64,
        result: *mut u64,
        args: *const u64,
        activation: *const u64,
        metered: bool,
    ) -> u32 {
        unsafe {
            self.entries[name](
                context,
                meter,
                site,
                self.bridge,
                result,
                args,
                activation,
                metered.into(),
            )
        }
    }
}
impl Entries for LinkedEntries {
    unsafe fn invoke(
        &self,
        _: &str,
        index: usize,
        context: *mut c_void,
        meter: *mut u64,
        site: *mut u64,
        result: *mut u64,
        args: *const u64,
        activation: *const u64,
        metered: bool,
    ) -> u32 {
        unsafe {
            (self.0)(
                index,
                context,
                meter,
                site,
                n6_world,
                result,
                args,
                activation,
                metered.into(),
            )
        }
    }
}

/// 区域执行期间的 1 字宽文本句柄池：静态字面量表（0 号固定为 `""`）+ 本次调用动态分配区。
struct TextPool<'a> {
    session: &'a HostedSession,
    dynamic: &'a mut Vec<String>,
}

/// 帧内数组堆的一次进入：离开时归还其间分出的全部数组。
struct HeapMark<'a> {
    session: &'a HostedSession,
    mark: (usize, *mut u64),
}

impl<'a> HeapMark<'a> {
    fn new(session: &'a HostedSession) -> Self {
        Self { session, mark: unsafe { (*session.heap).mark() } }
    }
}

impl Drop for HeapMark<'_> {
    fn drop(&mut self) { unsafe { (*self.session.heap).release(self.mark) } }
}

impl TextPool<'_> {
    /// 在帧内堆里分一个数组，字由调用方填。
    fn array(&mut self, len: usize, stride: usize) -> (u64, *mut u64) {
        unsafe { (*self.session.heap).array(len, stride) }
    }

    fn get(&self, handle: u64) -> &str {
        let index = handle as usize;
        let statics = &self.session.data.strings;
        if index < statics.len() {
            &statics[index]
        } else {
            &self.dynamic[index - statics.len()]
        }
    }

    /// 动态区绝不含静态表里已有的文本。两个不同句柄只有同在动态区才可能内容相同。
    fn intern<'s>(&mut self, text: impl Into<Cow<'s, str>>) -> u64 {
        let text = text.into();
        if let Some(&handle) = self.session.literals.get(text.as_ref()) {
            return handle;
        }
        let handle = (self.session.data.strings.len() + self.dynamic.len()) as u64;
        self.dynamic.push(text.into_owned());
        handle
    }
}

struct Codec<'a, I = rt::RuntimeIds> {
    layouts: &'a Names<Layout>,
    keys: Keys<'a>,
    ids: I,
}
impl<I: std::borrow::Borrow<rt::RuntimeIds>> Codec<'_, I> {
    fn component(&self, name: &str) -> u32 {
        self.ids.borrow().components.resolve(name).unwrap()
    }
    fn resource(&self, name: &str) -> u32 {
        self.ids.borrow().resources.resolve(name).unwrap()
    }
    fn field(&self, name: &str) -> u32 {
        self.ids.borrow().fields.resolve(name).unwrap()
    }
    fn variant(&self, name: &str) -> u32 {
        self.ids.borrow().variants.resolve(name).unwrap()
    }
    /// 键值的存储键。
    fn key(&self, ty: &str, key: &rt::Value) -> rt::Key {
        match (&self.layouts[ty], key) {
            (Layout::I32, rt::Value::Word(word)) => rt::Key::Int(*word as i32),
            (Layout::RegistryId(_), rt::Value::Word(word)) => rt::Key::registry(*word as u32),
            _ => faux_vm::key::store(self.keys, self.ids.borrow(), ty, &self.decode(ty, key)),
        }
    }
    /// 表里的键按键序列成数组。
    fn sorted_keys(&self, array: &str, stored: Vec<rt::Key>) -> rt::Value {
        let Layout::Array(ty) = &self.layouts[array] else { unreachable!() };
        self.to_value(array, &faux_vm::key::sorted(self.keys, self.ids.borrow(), ty, stored))
    }
    fn entry(&self, name: &str) -> u32 {
        self.ids.borrow().entries.resolve(name).unwrap()
    }
    fn shape(&self, id: &str) -> rt::Layout {
        if let Some(fields) = faux_exec::abi::closure_environment(self.layouts, id) {
            let ids = fields.iter().map(|(key, _)| self.field(key)).collect();
            return rt::Layout::Array(Box::new(rt::Layout::Captures(ids)));
        }
        match &self.layouts[id] {
            Layout::Record(fields) => rt::Layout::Record(
                fields
                    .iter()
                    .map(|(key, ty)| (self.field(key), self.shape(ty)))
                    .collect(),
            ),
            Layout::Sum(cases) => rt::Layout::Sum(
                cases
                    .iter()
                    .map(|(key, ty)| (self.variant(key), self.shape(ty)))
                    .collect(),
            ),
            Layout::Array(ty) | Layout::FixedArray(ty, _) => {
                rt::Layout::Array(Box::new(self.shape(ty)))
            }
            Layout::Map(_, ty) => {
                rt::Layout::Map(Box::new(self.shape(ty)))
            }
            Layout::Text | Layout::SaveTicket => rt::Layout::Text,
            Layout::RegistryId(_) => rt::Layout::Scalar(rt::Scalar::Registry),
            layout if scalar(layout) => rt::Layout::Word,
            _ => unreachable!("布局必须在建立会话前检查"),
        }
    }
    fn to_value(&self, id: &str, value: &Value) -> rt::Value {
        match &self.layouts[id] {
            Layout::Record(fields) => rt::Value::Record(
                fields
                    .iter()
                    .map(|(key, ty)| (self.field(key), self.to_value(ty, &value[key])))
                    .collect(),
            ),
            Layout::Sum(cases) => {
                let (tag, item) = value.as_object().unwrap().iter().next().unwrap();
                rt::Value::Case(
                    self.variant(tag),
                    Box::new(self.to_value(&cases[tag], item)),
                )
            }
            Layout::Array(ty) | Layout::FixedArray(ty, _) => rt::Value::Array(
                value
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|item| self.to_value(ty, item))
                    .collect(),
            ),
            Layout::Map(key_ty, ty) => rt::Value::Map(
                value
                    .as_object()
                    .unwrap()
                    .iter()
                    .map(|(key, item)| {
                        let key = self.keys.parse(key_ty, key).unwrap();
                        (faux_vm::key::store(self.keys, self.ids.borrow(), key_ty, &key), self.to_value(ty, item))
                    })
                    .collect(),
            ),
            Layout::RegistryId(_) => rt::Value::Word(self.entry(value.as_str().unwrap()).into()),
            Layout::Text | Layout::SaveTicket => rt::Value::Text(value.as_str().unwrap().into()),
            layout if scalar(layout) => rt::Value::Word(match layout {
                Layout::Bool => value.as_bool().unwrap().into(),
                _ => {
                    let raw = value
                        .as_u64()
                        .unwrap_or_else(|| value.as_i64().unwrap() as u64);
                    // 整数按规范字编码：有符号符号扩展，无符号零扩展。
                    match numeric(layout) {
                        Some(Num::Int(bits, signed, _)) => {
                            canonical_word(bits as u8, signed, raw)
                        }
                        _ => raw,
                    }
                }
            }),
            _ => unreachable!("布局必须在建立会话前检查"),
        }
    }
    /// 区域字槽宽度：记录按成员声明序相接，和型是分支编号加最宽载荷，其余一字。
    fn words(&self, id: &str) -> usize {
        match &self.layouts[id] {
            Layout::Record(fields) => fields.values().map(|ty| self.words(ty)).sum(),
            Layout::Sum(cases) => 1 + cases.values().map(|ty| self.words(ty)).max().unwrap_or(0),
            _ => 1,
        }
    }
    fn flatten(&self, id: &str, value: &rt::Value, out: &mut Vec<u64>, texts: &mut TextPool<'_>) {
        match (&self.layouts[id], value) {
            (Layout::Record(fields), rt::Value::Record(items)) => {
                for (key, ty) in fields {
                    self.flatten(ty, &items[&self.field(key)], out, texts);
                }
            }
            (Layout::Sum(cases), rt::Value::Case(tag, item)) => {
                let end = out.len() + self.words(id);
                out.push((*tag).into());
                self.flatten(&cases[self.ids.borrow().variants.identity(*tag).unwrap()], item, out, texts);
                out.resize(end, 0);
            }
            (Layout::Record(fields), rt::Value::Unit) if fields.is_empty() => {}
            (Layout::Text, rt::Value::Text(text)) => out.push(texts.intern(text.as_str())),
            (Layout::Array(ty), rt::Value::Array(items)) => out.push(self.flatten_array(ty, items, texts)),
            (_, rt::Value::Word(word)) => out.push(*word),
            _ => unreachable!("区域入口值与布局不符"),
        }
    }
    fn flatten_array(&self, ty: &str, items: &[rt::Value], texts: &mut TextPool<'_>) -> u64 {
        if items.is_empty() { return 0; }
        let stride = self.words(ty);
        let (handle, words) = texts.array(items.len(), stride);
        for (index, item) in items.iter().enumerate() {
            // 元素里的数组另占堆里更后面的字，不与这一段重叠。
            let out = unsafe { std::slice::from_raw_parts_mut(words.add(index * stride), stride) };
            if let rt::Value::Word(word) = item { out[0] = *word; } else { self.flatten_into(ty, item, out, texts); }
        }
        handle
    }
    fn flatten_into(&self, id: &str, value: &rt::Value, out: &mut [u64], texts: &mut TextPool<'_>) {
        match (&self.layouts[id], value) {
            (Layout::Record(fields), rt::Value::Record(items)) => {
                let mut offset = 0;
                for (key, ty) in fields {
                    let width = self.words(ty);
                    self.flatten_into(ty, &items[&self.field(key)], &mut out[offset..offset + width], texts);
                    offset += width;
                }
            }
            (Layout::Record(fields), rt::Value::Unit) if fields.is_empty() => {}
            (Layout::Sum(cases), rt::Value::Case(tag, item)) => {
                let arm = &cases[self.ids.borrow().variants.identity(*tag).unwrap()];
                let payload = self.words(arm);
                out[0] = (*tag).into();
                self.flatten_into(arm, item, &mut out[1..1 + payload], texts);
                out[1 + payload..].fill(0);
            }
            (Layout::Text, rt::Value::Text(text)) => out[0] = texts.intern(text.as_str()),
            (Layout::Array(ty), rt::Value::Array(items)) => out[0] = self.flatten_array(ty, items, texts),
            (_, rt::Value::Word(word)) => out[0] = *word,
            _ => unreachable!("区域入口值与布局不符"),
        }
    }
    fn unflatten(&self, id: &str, words: &mut impl Iterator<Item = u64>, texts: &TextPool<'_>) -> rt::Value {
        match &self.layouts[id] {
            Layout::Record(fields) => rt::Value::Record(
                fields.iter().map(|(key, ty)| (self.field(key), self.unflatten(ty, words, texts))).collect(),
            ),
            Layout::Sum(cases) => {
                let tag = words.next().unwrap() as u32;
                let arm = &cases[self.ids.borrow().variants.identity(tag).unwrap()];
                let item = self.unflatten(arm, words, texts);
                for _ in 1 + self.words(arm)..self.words(id) {
                    words.next();
                }
                rt::Value::Case(tag, Box::new(item))
            }
            Layout::Text => rt::Value::Text(texts.get(words.next().unwrap()).to_owned()),
            Layout::Array(ty) => {
                let stride = self.words(ty);
                let (len, items) = unsafe { super::hosted::array_words(words.next().unwrap(), stride) };
                rt::Value::Array(if scalar(&self.layouts[ty]) { items.iter().map(|&word| rt::Value::Word(word)).collect() }
                    else { (0..len).map(|index| self.unflatten(ty, &mut items[index * stride..][..stride].iter().copied(), texts)).collect() })
            }
            _ => rt::Value::Word(words.next().unwrap()),
        }
    }
    fn format_word(&self, id: &str, word: u64, digits: u64, budget: u64) -> Result<String, u32> {
        let layout = &self.layouts[id];
        match Number::of(layout) {
            Some(Number::Integer { bits, signed, .. }) => {
                if signed {
                    let shift = 64 - bits;
                    Ok((((word << shift) as i64) >> shift).to_string())
                } else {
                    let mask = if bits == 64 { u64::MAX } else { (1u64 << bits) - 1 };
                    Ok((word & mask).to_string())
                }
            }
            Some(number) => {
                let digits = usize::try_from(digits as i32).map_err(|_| 16u32)?;
                if digits as u64 > budget {
                    return Err(18u32);
                }
                let raw = match number {
                    Number::Fix => (word as i64) as f64 / (1u64 << 32) as f64,
                    Number::F32 => f32::from_bits(word as u32) as f64,
                    Number::F64 => f64::from_bits(word),
                    Number::Integer { .. } => unreachable!(),
                };
                Ok(format!("{raw:.digits$}"))
            }
            None if *layout == Layout::Bool => Ok((word != 0).to_string()),
            _ => unreachable!("格式化值布局不符：{id}"),
        }
    }
    fn decode(&self, id: &str, value: &rt::Value) -> Value {
        match (&self.layouts[id], value) {
            (Layout::Record(fields), rt::Value::Record(values)) => Value::Object(
                fields
                    .iter()
                    .map(|(key, ty)| (key.clone(), self.decode(ty, &values[&self.field(key)])))
                    .collect(),
            ),
            (Layout::Sum(cases), rt::Value::Case(tag, item)) => {
                let key = self.ids.borrow().variants.identity(*tag).unwrap();
                json!({key:self.decode(&cases[key],item)})
            }
            (Layout::Array(ty) | Layout::FixedArray(ty, _), rt::Value::Array(values)) => {
                Value::Array(values.iter().map(|item| self.decode(ty, item)).collect())
            }
            (Layout::Map(key_ty, ty), rt::Value::Map(values)) => Value::Object(
                values
                    .iter()
                    .map(|(key, value)| {
                        let key = faux_vm::key::load(self.keys, self.ids.borrow(), key_ty, key).unwrap();
                        (faux_exec::key::name(&key), self.decode(ty, value))
                    })
                    .collect(),
            ),
            (Layout::RegistryId(_), rt::Value::Word(word)) => {
                json!(self.ids.borrow().entries.identity(*word as u32).unwrap())
            }
            (Layout::Text | Layout::SaveTicket, rt::Value::Text(text)) => {
                json!(text)
            }
            (Layout::Bool, rt::Value::Word(word)) => json!(*word != 0),
            (layout, rt::Value::Word(word)) => match numeric(layout) {
                Some(Num::Int(bits, true, _)) => {
                    json!(((*word << (64 - bits)) as i64) >> (64 - bits))
                }
                Some(Num::Fix) => json!(*word as i64),
                _ => json!(word),
            },
            _ => unreachable!("执行值与布局不符"),
        }
    }

    /// 规范化为外部调用契约使用的 `rt::Value`（有符号窄整数符号扩展到 64 位，零 JSON）。
    fn normalize_extern_value(&self, id: &str, value: rt::Value) -> rt::Value {
        match (&self.layouts[id], value) {
            (layout, rt::Value::Word(word)) => match numeric(layout) {
                Some(Num::Int(bits, true, _)) if bits < 64 => {
                    let shift = 64 - bits;
                    rt::Value::Word((((word << shift) as i64) >> shift) as u64)
                }
                _ => rt::Value::Word(word),
            },
            (Layout::Record(fields), rt::Value::Record(mut items)) => {
                for (key, ty) in fields {
                    let fid = self.field(key);
                    if let Some(cell) = items.remove(&fid) {
                        items.insert(fid, self.normalize_extern_value(ty, cell));
                    }
                }
                rt::Value::Record(items)
            }
            (Layout::Sum(cases), rt::Value::Case(tag, inner)) => {
                let name = self.ids.borrow().variants.identity(tag).unwrap();
                let inner = self.normalize_extern_value(&cases[name], *inner);
                rt::Value::Case(tag, Box::new(inner))
            }
            (Layout::Array(ty) | Layout::FixedArray(ty, _), rt::Value::Array(mut items)) => {
                // 数值数组可能很长：布局只查一次，不需要符号扩展的原样交出。
                let item = &self.layouts[ty];
                match numeric(item) {
                    Some(Num::Int(bits, true, _)) if bits < 64 => {
                        let shift = 64 - bits;
                        for item in &mut items {
                            if let rt::Value::Word(word) = item {
                                *word = (((*word << shift) as i64) >> shift) as u64;
                            }
                        }
                        rt::Value::Array(items)
                    }
                    Some(_) => rt::Value::Array(items),
                    None => rt::Value::Array(
                        items
                            .into_iter()
                            .map(|item| self.normalize_extern_value(ty, item))
                            .collect(),
                    ),
                }
            }
            (Layout::Map(_, ty), rt::Value::Map(items)) => {
                rt::Value::Map(
                    items
                        .into_iter()
                        .map(|(k, v)| (k, self.normalize_extern_value(ty, v)))
                        .collect(),
                )
            }
            (_, other) => other,
        }
    }

    /// 将宿主返回的 `rt::Value` 转为原生字槽表示（窄整数收成规范字、空记录支持 `Unit`）。
    fn denormalize_for_native(&self, id: &str, value: rt::Value) -> rt::Value {
        match (&self.layouts[id], value) {
            (Layout::Record(fields), rt::Value::Unit) if fields.is_empty() => {
                rt::Value::Record(BTreeMap::new())
            }
            (Layout::Bool, rt::Value::Word(word)) => rt::Value::Word(u64::from(word != 0)),
            (layout, rt::Value::Word(word)) => match numeric(layout) {
                Some(Num::Int(bits, signed, _)) if bits < 64 => {
                    rt::Value::Word(canonical_word(bits as u8, signed, word))
                }
                _ => rt::Value::Word(word),
            },
            (Layout::Record(fields), rt::Value::Record(mut items)) => {
                for (key, ty) in fields {
                    let fid = self.field(key);
                    if let Some(cell) = items.remove(&fid) {
                        items.insert(fid, self.denormalize_for_native(ty, cell));
                    }
                }
                rt::Value::Record(items)
            }
            (Layout::Sum(cases), rt::Value::Case(tag, inner)) => {
                let name = self.ids.borrow().variants.identity(tag).unwrap();
                let inner = self.denormalize_for_native(&cases[name], *inner);
                rt::Value::Case(tag, Box::new(inner))
            }
            (Layout::Array(ty) | Layout::FixedArray(ty, _), rt::Value::Array(items)) => {
                rt::Value::Array(
                    items
                        .into_iter()
                        .map(|item| self.denormalize_for_native(ty, item))
                        .collect(),
                )
            }
            (Layout::Map(_, ty), rt::Value::Map(items)) => {
                rt::Value::Map(
                    items
                        .into_iter()
                        .map(|(k, v)| (k, self.denormalize_for_native(ty, v)))
                        .collect(),
                )
            }
            (_, other) => other,
        }
    }

    fn rt_value_fits(&self, id: &str, value: &rt::Value) -> bool {
        use rt::Value as R;
        let Some(layout) = self.layouts.get(id) else {
            return false;
        };
        let ids = self.ids.borrow();
        match (layout, value) {
            (Layout::I32, R::Word(bits)) => {
                i32::try_from(*bits as i64).is_ok() || *bits <= u32::MAX as u64
            }
            (Layout::I64 | Layout::Entity | Layout::Snapshot, R::Word(_)) => true,
            (Layout::Number(Number::Fix | Number::F64), R::Word(_)) => true,
            (Layout::Number(Number::F32), R::Word(bits)) => *bits <= u32::MAX as u64,
            (Layout::Number(Number::Integer { bits, signed: false, .. }), R::Word(raw)) => {
                *bits == 64 || *raw < (1u64 << *bits)
            }
            (Layout::Number(Number::Integer { bits, signed: true, .. }), R::Word(raw)) => {
                if *bits == 64 {
                    true
                } else {
                    let signed = *raw as i64;
                    let min = -(1i64 << (*bits - 1));
                    let max = (1i64 << (*bits - 1)) - 1;
                    (signed >= min && signed <= max) || *raw < (1u64 << *bits)
                }
            }
            (Layout::Bool, R::Word(bits)) => *bits <= 1,
            (Layout::Text, R::Text(_)) => true,
            (Layout::RegistryId(entries), R::Word(bits)) => u32::try_from(*bits)
                .ok()
                .and_then(|id| ids.entries.identity(id))
                .is_some_and(|name| entries.iter().any(|entry| entry == name)),
            (Layout::SaveTicket, _) => false,
            (Layout::Array(item), R::Array(items)) => {
                items.iter().all(|v| self.rt_value_fits(item, v))
            }
            (Layout::FixedArray(item, len), R::Array(items)) => {
                items.len() == *len && items.iter().all(|v| self.rt_value_fits(item, v))
            }
            (Layout::Record(fields), R::Unit) if fields.is_empty() => true,
            (Layout::Record(fields), R::Record(values)) => {
                values.len() == fields.len()
                    && fields.iter().all(|(key, item)| {
                        ids.fields.resolve(key).is_some_and(|fid| {
                            values
                                .get(&fid)
                                .is_some_and(|cell| self.rt_value_fits(item, cell))
                        })
                    })
            }
            (Layout::Map(key_ty, item), R::Map(values)) => values.iter().all(|(key, value)| {
                faux_vm::key::load(self.keys, ids, key_ty, key).is_some() && self.rt_value_fits(item, value)
            }),
            (Layout::Sum(cases), R::Case(tag, payload)) => {
                ids.variants.identity(*tag).is_some_and(|name| {
                    cases
                        .get(name)
                        .is_some_and(|item| {
                            (faux_exec::abi::closure_environment(self.layouts, item).is_none()
                                || matches!(&**payload, R::Array(items) if items.len() == 1))
                                && self.rt_value_fits(item, payload)
                        })
                })
            }
            _ => false,
        }
    }
}

fn supported(layouts: &Names<Layout>, id: &str, seen: &mut BTreeSet<String>) -> bool {
    if faux_exec::abi::closure_environment(layouts, id).is_some() {
        return true;
    }
    if !seen.insert(id.into()) {
        return false;
    }
    let result = match &layouts[id] {
        shape @ (Layout::Record(_) | Layout::Sum(_)) => {
            shape.member_types().into_iter().all(|ty| supported(layouts, ty, seen))
        }
        Layout::Array(ty)
        | Layout::FixedArray(ty, _)
        => supported(layouts, ty, seen),
        Layout::Map(key, ty) => supported(layouts, key, seen) && supported(layouts, ty, seen),
        layout => {
            scalar(layout)
                || matches!(
                    layout,
                    Layout::Text | Layout::SaveTicket | Layout::RegistryId(_)
                )
        }
    };
    seen.remove(id);
    result
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
enum SavedSlot {
    Empty,
    Value(rt::Value),
    Place(rt::Place),
    Query(QueryState),
    Array(rt::Place, usize),
    Frozen(Site, usize),
    Inputs(Vec<Value>, usize),
}
#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct ResumeFrame {
    point: Site,
    schema: String,
    slots: BTreeMap<String, SavedSlot>,
    locals: Vec<u64>,
    window: Vec<SavedSlot>,
    layer: bool,
    destination: Option<String>,
}
#[derive(Clone)]
struct Launch {
    target: String,
    args: Vec<SavedSlot>,
    metered: bool,
    resume: Option<ResumeFrame>,
    parents: VecDeque<Launch>,
}
impl Launch {
    fn root(target: &str) -> Self {
        Self {
            target: target.into(),
            args: vec![],
            metered: false,
            resume: None,
            parents: VecDeque::new(),
        }
    }
}
#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct QueryState {
    query: rt::Query,
    next: rt::Cursor,
    pair: Option<(u64, rt::Cursor, rt::Cursor)>,
}
#[derive(Default)]
struct OperandPlan {
    id: u32,
    word: bool,
    fields: Box<[(u32, bool)]>,
}

enum UnpackStack {
    Word,
    Record(Vec<(u32, usize, Self)>),
    Case(Vec<(u32, Self)>),
    Array(usize, usize, Box<Self>),
}

impl UnpackStack {
    fn link(codec: &Codec<'_>, ty: &str) -> Self {
        let width = |ty| super::stack::width(codec.layouts, ty).unwrap();
        match &codec.layouts[ty] {
            Layout::Record(fields) => {
                let mut offset = 0;
                Self::Record(fields.iter().map(|(name, ty)| {
                    let field = (codec.field(name), offset, Self::link(codec, ty));
                    offset += width(ty);
                    field
                }).collect())
            }
            Layout::Sum(cases) => Self::Case(cases.iter().map(|(name, ty)| {
                (codec.variant(name), Self::link(codec, ty))
            }).collect()),
            Layout::FixedArray(ty, count) => Self::Array(*count, width(ty), Box::new(Self::link(codec, ty))),
            layout if scalar(layout) => Self::Word,
            _ => unreachable!("不是定长栈布局"),
        }
    }

    fn copy(&self, value: &rt::Value, words: &mut [u64]) {
        match (self, value) {
            (Self::Word, rt::Value::Word(value)) => words[0] = *value,
            (Self::Record(fields), rt::Value::Record(values)) => {
                for (id, offset, field) in fields {
                    field.copy(&values[id], &mut words[*offset..]);
                }
            }
            (Self::Case(cases), rt::Value::Case(tag, value)) => {
                let (ordinal, (_, case)) = cases.iter().enumerate().find(|(_, (id, _))| id == tag).unwrap();
                words[0] = ordinal as u64;
                case.copy(value, &mut words[1..]);
            }
            (Self::Array(count, stride, item), rt::Value::Array(values)) => {
                assert_eq!(*count, values.len(), "定长数组长度不符");
                for (index, value) in values.iter().enumerate() {
                    item.copy(value, &mut words[index * stride..]);
                }
            }
            _ => unreachable!("栈槽值与布局不符"),
        }
    }
}

impl OperandPlan {
    fn build(region: &Region, op: &Op, codec: &Codec<'_>, locals: &rt::DenseIds) -> Self {
        let layout = |slot: &str| layout_id(slot_type(region, slot));
        let mut plan = Self::default();
        match op {
            Op::Local(_, src) | Op::ReadOnlyLocal(_, src) => {
                plan.id = locals.resolve(layout(src)).unwrap();
                plan.word = scalar(&codec.layouts[layout(src)]);
            }
            Op::Resource(_, name) => plan.id = codec.resource(name),
            Op::Field(_, _, name) => plan.id = codec.field(name),
            Op::Case(_, _, name) => plan.id = codec.variant(name),
            Op::EntityComponent(_, _, name, _) | Op::ProbeComponentPlace(_, _, name, ..) => {
                plan.id = codec.component(name);
            }
            Op::Read(dst, _) => plan.word = scalar(&codec.layouts[layout(dst)]),
            Op::Write(_, src) => plan.word = scalar(&codec.layouts[layout(src)]),
            Op::PackRecord(_, fields) => {
                plan.fields = fields
                    .iter()
                    .map(|(key, src)| (codec.field(key), scalar(&codec.layouts[layout(src)])))
                    .collect();
            }
            _ => {}
        }
        plan
    }
}

struct Context<'a> {
    sealed_pairs: Option<super::region::SealedPairs>,
    hosted: Option<HostedSession>,
    world: World,
    codec: Codec<'a>,
    regions: Vec<&'a Region>,
    region_names: Vec<&'a str>,
    native_region_map: Vec<Option<usize>>,
    table: Option<std::sync::Arc<TableDispatch<'a>>>,
    value_vm: Option<value_vm::ValueVm<'a>>,
    exec_calls: BTreeMap<String, u64>,
    table_fault: Option<ExecutionFault>,
    segment: u64,
    operands: Vec<Box<[OperandPlan]>>,
    stack_layouts: BTreeMap<&'a str, (usize, UnpackStack)>,
    program: &'a Program,
    values: Vec<rt::Value>,
    places: Vec<rt::Place>,
    place_paths: Vec<Vec<(rt::Step, rt::Witness)>>,
    locals: BTreeMap<usize, Vec<u64>>,
    local_serial: u64,
    schedules: Vec<(u64, Launch)>,
    started: Vec<Launch>,
    suspended: Option<Launch>,
    resumed_locals: Vec<u64>,
    schemas: BTreeMap<String, String>,
    frame: u64,
    entities: BTreeMap<u64, BTreeSet<String>>,
    births: Births,
    frozen: Vec<usize>,
    queries: Vec<QueryState>,
    arrays: Vec<(rt::Place, usize)>,
    emitted: Vec<Event>,
    visible: Vec<Event>,
    output: Vec<String>,
    log: Vec<String>,
    overlay: Vec<Value>,
    host_requests: Vec<faux_vm::HostRequest>,
    extern_handler: Option<faux_vm::ExternHandler>,
    inputs: Vec<(Vec<Value>, usize)>,
    frame_inputs: Cow<'a, [Event]>,
    input_columns: Option<Rc<[inputs::InputColumn]>>,
}

struct Births(Vec<u64>);

/// 区域回调里的结构修改。封闭会话用自己的出生号表和实体登记；共享世界用 VM 的实体目录。
/// 实体参数和结果都是逻辑出生号；失败返回区域故障码。
trait Structure {
    /// 区域内逻辑号与物理行的对照表（见 `n6_row`）；空表表示两者相同。
    fn births(&self) -> &[u64];
    fn words(&self, layout: &str) -> usize;
    fn shape(&self, layout: &str) -> rt::Layout;
    fn sorted_keys(&self, array: &str, keys: Vec<rt::Key>) -> rt::Value;
    fn key(&self, layout: &str, value: &rt::Value) -> rt::Key;
    fn unflatten(&self, layout: &str, words: *const u64, texts: &TextPool<'_>) -> rt::Value;
    fn flatten(&self, layout: &str, value: &rt::Value, out: &mut [u64], texts: &mut TextPool<'_>);
    fn format_word(&self, layout: &str, word: u64, digits: u64, budget: u64) -> Result<String, u32>;
    fn normalize_extern(&self, layout: &str, value: rt::Value) -> rt::Value;
    fn rt_value_fits(&self, layout: &str, value: &rt::Value) -> bool;
    fn denormalize_for_native(&self, layout: &str, value: rt::Value) -> rt::Value;
    fn call_extern(&self, site: faux_exec::external::Call<'_>, args: &[rt::Value]) -> Option<Result<rt::Value, String>>;
    fn push_host_request(&mut self, request: faux_vm::HostRequest);
    /// 当前段看得见的某种事件，按发出的先后。
    fn events(&self, world: &rt::Fast, layout: &str) -> Vec<rt::Value>;
    /// 执行一个解释函数到返回。值参数和结果按字槽传，位置参数依次在 `places` 里。期间不得使用回调借到的世界和账本。
    fn interpret(&mut self, target: &Interpreted, metered: bool, params: *const u64, places: Vec<PlaceArgument>, result: *mut u64, texts: &mut TextPool<'_>)
        -> Result<(), faux_vm::Failure>;
    fn emit(&mut self, world: &mut rt::Fast, layout: &str, value: rt::Value);
    fn spawn(&mut self, world: &mut rt::Fast) -> Result<u64, u32>;
    fn destroy(&mut self, world: &mut rt::Fast, entity: u64) -> Result<(), u32>;
    /// `words` 是会话布局 `layout` 的字槽；已装同种组件时按 exec 语义整体替换。
    fn attach(&mut self, world: &mut rt::Fast, entity: u64, component: u32, name: &str, layout: &str, words: *const u64, texts: &TextPool<'_>)
        -> Result<(), u32>;
}

fn region_status(fault: rt::Fault) -> u32 {
    match fault {
        rt::Fault::InvalidLocation => 1,
        rt::Fault::AlreadyInstalled => 2,
        rt::Fault::ResumeMismatch => unreachable!("同步区域不恢复续体"),
    }
}

/// 封闭会话的结构修改，与旧路径的 Spawn/Destroy/Attach/ExternCall 同语义。
struct SealedStructure<'a, 'b> {
    births: &'a Births,
    entities: &'a mut BTreeMap<u64, BTreeSet<String>>,
    codec: &'a Codec<'b>,
    extern_handler: Option<&'a faux_vm::ExternHandler>,
    host_requests: &'a mut Vec<faux_vm::HostRequest>,
    visible: &'a [Event],
    emitted: &'a mut Vec<Event>,
}

impl Structure for SealedStructure<'_, '_> {
    fn interpret(&mut self, _: &Interpreted, _: bool, _: *const u64, _: Vec<PlaceArgument>, _: *mut u64, _: &mut TextPool<'_>) -> Result<(), faux_vm::Failure> {
        unreachable!("封闭会话的区域只调用区域")
    }
    fn births(&self) -> &[u64] { &self.births.0 }
    fn words(&self, layout: &str) -> usize { self.codec.words(layout) }
    fn shape(&self, layout: &str) -> rt::Layout { self.codec.shape(layout) }
    fn sorted_keys(&self, array: &str, keys: Vec<rt::Key>) -> rt::Value { self.codec.sorted_keys(array, keys) }
    fn key(&self, layout: &str, value: &rt::Value) -> rt::Key { self.codec.key(layout, value) }
    fn unflatten(&self, layout: &str, words: *const u64, texts: &TextPool<'_>) -> rt::Value {
        let words = unsafe { std::slice::from_raw_parts(words, self.codec.words(layout)) };
        self.codec.unflatten(layout, &mut words.iter().copied(), texts)
    }
    fn flatten(&self, layout: &str, value: &rt::Value, out: &mut [u64], texts: &mut TextPool<'_>) {
        self.codec.flatten_into(layout, value, out, texts);
    }
    fn format_word(&self, layout: &str, word: u64, digits: u64, budget: u64) -> Result<String, u32> {
        self.codec.format_word(layout, word, digits, budget)
    }
    fn normalize_extern(&self, layout: &str, value: rt::Value) -> rt::Value {
        self.codec.normalize_extern_value(layout, value)
    }
    fn rt_value_fits(&self, layout: &str, value: &rt::Value) -> bool {
        self.codec.rt_value_fits(layout, value)
    }
    fn denormalize_for_native(&self, layout: &str, value: rt::Value) -> rt::Value {
        self.codec.denormalize_for_native(layout, value)
    }
    fn call_extern(&self, site: faux_exec::external::Call<'_>, args: &[rt::Value]) -> Option<Result<rt::Value, String>> {
        self.extern_handler.as_ref().and_then(|handler| handler(site.name, args))
    }
    fn push_host_request(&mut self, request: faux_vm::HostRequest) {
        self.host_requests.push(request);
    }
    fn events(&self, _: &rt::Fast, layout: &str) -> Vec<rt::Value> {
        self.visible.iter().filter(|event| event.layout == layout).map(|event| self.codec.to_value(layout, &event.value)).collect()
    }
    fn emit(&mut self, _: &mut rt::Fast, layout: &str, value: rt::Value) {
        self.emitted.push(Event { layout: layout.to_owned(), value: self.codec.decode(layout, &value) });
    }
    fn spawn(&mut self, world: &mut rt::Fast) -> Result<u64, u32> {
        let born = self.births.logical(world.spawn()).map_err(|_| 16u32)?;
        self.entities.insert(born, BTreeSet::new());
        Ok(born)
    }
    fn destroy(&mut self, world: &mut rt::Fast, entity: u64) -> Result<(), u32> {
        if self.entities.remove(&entity).is_some() {
            world.destroy(self.births.row(entity).map_err(|_| 1u32)?).map_err(region_status)?;
        }
        Ok(())
    }
    fn attach(&mut self, world: &mut rt::Fast, entity: u64, component: u32, name: &str, layout: &str, words: *const u64, texts: &TextPool<'_>)
        -> Result<(), u32>
    {
        let words = unsafe { std::slice::from_raw_parts(words, self.codec.words(layout)) };
        let value = self.codec.unflatten(layout, &mut words.iter().copied(), texts);
        let row = self.births.row(entity).map_err(|_| 1u32)?;
        if world.component(row, component).is_ok() {
            world.detach(row, component).map_err(region_status)?;
        }
        world.install(row, component, &value).map_err(region_status)?;
        self.entities.get_mut(&entity).expect("安装成功的实体须已登记").insert(name.to_owned());
        Ok(())
    }
}

struct HostedEntry {
    lowering: super::hosted::Lowering,
    /// 出箱共享参数类型表，避免为每条请求重新复制布局名称。
    request_params: Vec<std::sync::Arc<[String]>>,
    code: rt::RegionEntryV2,
    data: super::hosted::Entry,
    /// 本入口各调用目标的入口槽；会话链接完全部入口后填。
    slots: Vec<super::hosted::EntrySlot>,
    guards: Vec<u64>,
    _fields: Vec<rt::RegionFieldV2>,
    _sums: Vec<rt::RegionSumV2>,
    arrays: Vec<rt::RegionArrayV2>,
    _components: Vec<usize>,
    _tables: Vec<Vec<u64>>,
    _table_words: Vec<*const u64>,
    _spans: Vec<usize>,
    _constants: super::hosted::ArrayConstants,
    input_item: usize,
    input_plan: Option<inputs::InputPlan>,
    input_column: usize,
    /// 各宿主操作的调用次数，供计量核对走向。
    host_ops: [Cell<u64>; rt::REGION_EDIT as usize + 1],
}

/// 一次区域内激活（段根或经入口槽进入的、会开查询的被调者）的查询状态。
#[derive(Default)]
struct HostedActivation {
    /// 进入被调者时换下的本激活活动游标。
    suspended: Option<rt::Cursor>,
    active: Option<usize>,
    saved: Vec<Option<rt::Cursor>>,
    pairs: Vec<Option<PairCursor>>,
}

/// 区域代码调用的解释函数：入口槽指向通用桩，桩经宿主回调回到解释器。
struct Interpreted {
    /// `id` 是它在会话解释函数表里的下标。
    _data: Rc<scalar::Stub>,
    jit: bool,
    code: faux_vm::MixedCode,
    params: InterpretedParams,
    result: (String, usize),
}

enum InterpretedParams {
    /// 原生和 VM 签名都确认每个参数恰占一个字，调用时直接借用输入窗口。
    Words(usize),
    /// 参数的布局、字宽，以及是不是位置。
    General(Vec<Parameter>),
}

struct Parameter {
    layout: String,
    width: usize,
    place: bool,
    writable: bool,
}

/// 生成代码借给解释函数的一个位置。
enum PlaceArgument {
    World(rt::Place),
    /// 调用者局部里的字，返回时写回。
    Local(*mut u64),
}

/// 宿主操作：调用解释函数，参数里有位置。`index` 是解释函数表下标，`install` 是计量标志。
const INTERPRET_PLACES: u32 = 36;
/// 宿主操作：调用解释函数。`index` 是解释函数表下标，`install` 是计量标志。
const INTERPRET: u32 = 31;
/// 解释器里出的故障已带完整位点，存在会话里，区域只负责退出。
const FOREIGN_FAULT: u32 = 24;

impl Interpreted {
    fn link(data: Rc<scalar::Stub>, jit: bool, code: faux_vm::MixedCode, signature: &faux_exec::abi::Signature,
        widths: &Codec<'_, impl std::borrow::Borrow<rt::RuntimeIds>>) -> Self
    {
        let n = signature.params.len();
        let params = if n != 0 && code.word_arity() == Some(n)
            && signature.params.iter().all(|(_, ty)| matches!(ty, Ty::Value(id) if widths.words(id) == 1))
        {
            InterpretedParams::Words(n)
        } else {
            InterpretedParams::General(signature.params.iter().map(|(_, ty)| {
                let layout = super::layout_id(ty);
                let place = !matches!(ty, Ty::Value(_));
                Parameter { layout: layout.to_owned(), width: if place { 0 } else { widths.words(layout) },
                    place, writable: matches!(ty, Ty::Inout(_)) }
            }).collect())
        };
        Self { _data: data, jit, code, params,
            result: (signature.result.clone(), widths.words(&signature.result)) }
    }

    /// 取出参数字里的各个位置。
    ///
    /// # Safety
    /// `input` 是生成代码按本函数的签名填好的参数字，`lowering` 是填它的入口。
    unsafe fn places(&self, world: &rt::Fast, lowering: &super::hosted::Lowering, input: *const u64) -> Result<Vec<PlaceArgument>, u32> {
        use super::hosted::guards::PLACE_WORDS;
        let mut from = 0;
        let mut places = Vec::new();
        let InterpretedParams::General(params) = &self.params else { return Ok(places); };
        for param in params {
            if !param.place { from += param.width; continue; }
            // 局部实参只初始化种类和字地址。后面的三个字仅在世界位置中有值。
            let [local, index] = unsafe { input.add(from).cast::<[u64; 2]>().read() };
            from += PLACE_WORDS;
            places.push(if local != 0 { PlaceArgument::Local(index as *mut u64) } else {
                let [born, install, marks] = unsafe { input.add(from - 3).cast::<[u64; 3]>().read() };
                let (kind, path) = &lowering.paths[index as usize];
                let root = match *kind {
                    rt::Kind::Component(id) => rt::Root::Component(born, id, install),
                    rt::Kind::Resource(id) => rt::Root::Resource(id),
                    rt::Kind::Local(_) => unreachable!("区域世界字段不能位于局部槽"),
                };
                PlaceArgument::World(locate(world, root, path, marks)?)
            });
        }
        Ok(places)
    }
}

/// 入口槽里的通用桩。
extern "C" fn interpreted_entry(context: *const rt::RegionContextV2, data: *mut c_void) -> u32 {
    unsafe {
        let call = &*data.cast::<super::hosted::Call>();
        let mut operands = super::hosted::Operands { entry: 0, index: (*call.entry).id, born: 0, install: call.metered.into(),
            key: 0, value: 0, output: call.result, input: call.params };
        rt::region_v2_host(context, INTERPRET, ptr::from_mut(&mut operands).cast())
    }
}

/// 链接一个改由解释器执行的被调者。
type LinkCode<'a> = &'a dyn Fn(&str) -> Result<faux_vm::MixedCode, String>;

mod access;

struct HostedSession {
    plan: RefCell<rt::RegionPlanV2>,
    /// 重入用的计划：外层区域占着 `plan` 时，内层从这里取，用完放回；不够时从 `pristine` 复制。
    spare_plans: RefCell<Vec<rt::RegionPlanV2>>,
    pristine: rt::RegionPlanV2,
    interpreted: Vec<Interpreted>,
    foreign_fault: Cell<Option<(Fault, Site)>>,
    entries: Vec<HostedEntry>,
    data: super::hosted::StaticData,
    literals: HashMap<String, u64>,
    /// 每种输入布局选一个段根负责解码，其余段根共用同一列。
    input_sources: Vec<usize>,
    ids: rt::RuntimeIds,
    /// 有入口收发事件：段与段之间须由调度器发布。
    events: bool,
    /// 空闲缓冲组经 `next` 串起，借还时只转移该组的所有权。
    pool: Cell<Option<Box<HostedScratch>>>,
    /// 帧内数组的堆，各次进入按先进后出共用；地址经裸指针交给区域代码。
    heap: *mut super::hosted::Heap,
}

impl Drop for HostedSession {
    fn drop(&mut self) { drop(unsafe { Box::from_raw(self.heap) }); }
}

/// 成对查询的外层游标，以及当前左行的出生号、左行前的检查点和右游标。
type PairCursor = (rt::Cursor, Option<(u64, rt::Cursor, rt::Cursor)>);

#[derive(Default)]
struct HostedScratch {
    next: Option<Box<Self>>,
    params: Vec<u64>,
    borrowed: Vec<(usize, rt::Place)>,
    result: Vec<u64>,
    dynamic_texts: Vec<String>,
    /// 帧内数组的字存储，按（区域内调用深度，缓冲号）分：深度 0 是段根自己的缓冲。同一深度同时只有
    /// 一个活动调用，兄弟调用复用；容量可跨调用、跨入口复用。
    storage: Vec<Vec<Vec<u64>>>,
    /// 段根的缓冲描述符；被调者的在调用者的 C 栈上。
    buffers: Vec<super::hosted::Buffer>,
    input_words: Vec<u64>,
    /// 本帧事件个数；单独记，因为无字段的事件字宽为 0。
    input_count: usize,
}

/// 用现有字段或数组链接取得资源根列；根描述符本身只借见证，不借载荷。
fn link_resource_root(world: &rt::Fast, plan: &mut rt::RegionPlanV2, kind: rt::Kind,
    layout: &Layout, layouts: &Names<Layout>, ids: &rt::RuntimeIds, path: &mut Vec<u32>) -> Option<usize>
{
    match layout {
        Layout::Record(fields) => {
            for (name, child) in fields {
                let field = ids.fields.resolve(name)?;
                path.push(field);
                let root = link_resource_root(world, plan, kind, &layouts[child], layouts, ids, path);
                path.pop();
                if root.is_some() { return root; }
            }
        }
        _ => {}
    }
    if let Ok(field) = world.link_region_field_v2(plan, kind, path) { return Some(field.root_column); }
    let rt::Kind::Resource(resource) = kind else { return None };
    world.link_region_array_v2(plan, resource, path).ok().map(|array| array.root_column)
}

struct HostedFrame<'a> {
    session: &'a HostedSession,
    entry: &'a HostedEntry,
    inputs: Option<&'a inputs::InputColumn>,
    scratch: Option<Box<HostedScratch>>,
    _heap: HeapMark<'a>,
}

impl Drop for HostedFrame<'_> {
    fn drop(&mut self) {
        let Some(mut scratch) = self.scratch.take() else { return };
        scratch.dynamic_texts.clear();
        scratch.borrowed.clear();
        scratch.next = self.session.pool.take();
        self.session.pool.set(Some(scratch));
    }
}

impl HostedSession {
    fn root(&self, target: &str) -> Option<usize> {
        self.entries.iter().position(|entry| entry.lowering.root && entry.lowering.target == target)
    }

    fn link(world: &rt::Fast, image: &Image, indices: impl IntoIterator<Item = usize>, library: &Library,
        program: &Program, ids: &rt::RuntimeIds, interpret: Option<LinkCode<'_>>) -> Result<Self, String>
    {
        let indices = indices.into_iter().collect::<Vec<_>>();
        let calls = indices.iter().enumerate().map(|(index, &image_index)| {
            (image.hosted[image_index].target.clone(), index)
        }).collect::<BTreeMap<_, _>>();
        let mut plan = world.region_plan_v2();
        let mut data = image.hosted_data.clone();
        let mut entries: Vec<HostedEntry> = indices.iter().enumerate().map(|(index, &image_index)| {
            HostedEntry::link(world, &mut plan, &image.hosted[image_index], index, library, program, ids, &mut data.strings,
                image.shared.as_ref().map(|shared| &shared.patched).unwrap_or(&BTreeSet::new()))
        }).collect::<Result<_, _>>()?;
        let mut input_sources = Vec::new();
        let mut columns = BTreeMap::new();
        // 入口槽指向被调者的代码和描述符；描述符在 `entries` 的堆上，之后不再移动。
        // 共享世界里，没有区域入口或要按次准备事件的被调者改由解释器进入。
        let mut interpreted = Vec::<Interpreted>::new();
        let mut stubs = BTreeMap::<String, (rt::RegionEntryV2, *const super::hosted::Entry)>::new();
        let mut guarded = BTreeMap::<String, u64>::new();
        let jit = |name: &str| image.symbols.get(name).is_some_and(|index| library.jit_sites(*index).is_some());
        let widths = Codec { layouts: &program.config.layouts, keys: program.config.keys(), ids };
        let profile = |caller: &super::hosted::Lowering, site: Option<&(Site, faux_mid::ir::FrameId)>, name: &str| {
            use faux_vm::count::{Bridge, Direction};
            use super::hosted::guards::PLACE_WORDS;
            let direction = if jit(name) { Direction::AotToJit } else { Direction::NativeToVm };
            let signature = &program.regions[name].header.signature;
            let words = faux_vm::count::ENABLED.then(|| {
                let input = signature.params.iter().map(|(_, ty)| match ty {
                    Ty::Value(id) => widths.words(id),
                    _ => PLACE_WORDS,
                }).sum();
                (input, widths.words(&signature.result))
            });
            let mut key = Bridge::link(&caller.target, site.map(|(s, _)| s), name, direction, words);
            if faux_vm::count::ENABLED && let Some((_, id)) = site {
                let mut frame = *id;
                // 从当前内联帧反查到入口。即使旧目录没有完整帧表也能保留原位点。
                for _ in 0..caller.frames.len() {
                    let Some(call) = caller.frames.get(frame.0 as usize).and_then(|f| f.caller.as_ref()) else { break };
                    key.inlined_at(&call.site);
                    frame = call.frame;
                }
            }
            key
        };
        for index in 0..entries.len() {
            let caller = &entries[index].lowering;
            let slots = caller.calls.iter().enumerate().map(|(slot, name)| {
                let native = calls.get(name).copied().filter(|&callee| interpret.is_none() || entries[callee].lowering.inputs.is_none());
                if let (None, Some(interpret)) = (native, interpret) {
                    let (code, entry) = match stubs.get(name).filter(|_| !faux_vm::count::ENABLED) {
                        Some(&slot) => slot,
                        None => {
                            let signature = &program.regions[name].header.signature;
                            let bridge = scalar::Bridge::link(library, image, program, name, &calls, &entries);
                            let site = caller.call_sites.get(slot).and_then(Option::as_ref);
                            let stub = scalar::Stub::new(interpreted.len(), bridge, profile(caller, site, name));
                            let slot = stub.slot();
                            interpreted.push(Interpreted::link(stub, jit(name), interpret(name)?, signature, &widths));
                            if !faux_vm::count::ENABLED { stubs.insert(name.clone(), slot); }
                            slot
                        }
                    };
                    return Ok(super::hosted::EntrySlot { code, entry });
                }
                let callee = native.ok_or_else(|| format!("区域入口 {} 的调用目标 {name} 没有入口", entries[index].lowering.target))?;
                Ok(super::hosted::EntrySlot { code: entries[callee].code, entry: ptr::from_ref(&entries[callee].data) })
            }).collect::<Result<Vec<_>, String>>()?;
            // 留了检查的被调者：没改过的走展开的代码，改过的登记进解释函数表。
            let guards = caller.guards.iter().enumerate().map(|(slot, (name, _))| {
                if !image.shared.as_ref().is_some_and(|shared| shared.patched.contains(name)) { return Ok(0); }
                let interpret = interpret.ok_or_else(|| format!("区域入口 {} 展开的 {name} 被改过，但会话不能解释执行", entries[index].lowering.target))?;
                let entry = match guarded.get(name).filter(|_| !faux_vm::count::ENABLED) {
                    Some(&entry) => entry,
                    None => {
                        let site = caller.guard_sites.get(slot);
                        let stub = scalar::Stub::new(interpreted.len(), None, profile(caller, site, name));
                        interpreted.push(Interpreted::link(stub, jit(name), interpret(name)?, &program.regions[name].header.signature, &widths));
                        if !faux_vm::count::ENABLED { guarded.insert(name.clone(), interpreted.len() as u64); }
                        interpreted.len() as u64
                    }
                };
                Ok(entry)
            }).collect::<Result<Vec<u64>, String>>()?;
            let entry = &mut entries[index];
            entry.guards = guards;
            entry.data.guards = entry.guards.as_ptr();
            entry.slots = slots;
            entry.data.slots = entry.slots.as_ptr();
            // 所有读表入口都已填完，静态表不再增长。
            entry.data.literal_count = data.strings.len();
            if entry.lowering.root && let Some(layout) = &entry.lowering.inputs {
                entry.input_column = *columns.entry(layout.clone()).or_insert_with(|| {
                    input_sources.push(index);
                    input_sources.len() - 1
                });
            }
        }
        let literals = data.strings.iter().enumerate().map(|(i, text)| (text.clone(), i as u64)).collect();
        // 同步调用的窗口按会话最大宽度预留；只有重入才需要从池外取另一组。
        let scratch = HostedScratch {
            params: Vec::with_capacity(entries.iter().map(|e| e.lowering.param_words).max().unwrap_or(0)),
            result: Vec::with_capacity(entries.iter().map(|e| e.lowering.result_words).max().unwrap_or(0)),
            ..Default::default()
        };
        let events = entries.iter().any(|entry| !entry.lowering.events.is_empty());
        Ok(Self { pristine: plan.fork(), plan: RefCell::new(plan), spare_plans: Default::default(), interpreted,
            foreign_fault: Default::default(), events, entries, data, literals, input_sources, ids: ids.clone(),
            pool: Cell::new(Some(Box::new(scratch))), heap: Box::into_raw(super::hosted::Heap::new()) })
    }

    fn take_scratch(&self) -> Box<HostedScratch> {
        let mut scratch = self.pool.take().unwrap_or_default();
        self.pool.set(scratch.next.take());
        scratch
    }

    fn frame(&self, index: usize) -> HostedFrame<'_> {
        let entry = &self.entries[index];
        let mut scratch = self.take_scratch();
        scratch.params.clear();
        scratch.result.resize(entry.lowering.result_words, 0);
        scratch.input_words.clear();
        scratch.input_count = 0;
        let widths = &entry.lowering.buffers;
        if scratch.storage.is_empty() { scratch.storage.push(Vec::new()); }
        let roots = &mut scratch.storage[0];
        if roots.len() < widths.len() { roots.resize_with(widths.len(), Vec::new); }
        scratch.buffers.clear();
        scratch.buffers.extend(roots.iter_mut().zip(widths).map(|(words, &width)| super::hosted::Buffer {
            words: words.as_mut_ptr(), len: 0, cap: words.len().checked_div(width).unwrap_or(0),
        }));
        HostedFrame { session: self, entry, inputs: None, scratch: Some(scratch), _heap: HeapMark::new(self) }
    }
}

impl HostedEntry {
    /// 装载时把入口用到的组件、字段、和型与数组链接进会话计划，并填读表版的字表。
    fn link(world: &rt::Fast, plan: &mut rt::RegionPlanV2, lowering: &super::hosted::Lowering, index: usize,
        library: &Library, program: &Program, ids: &rt::RuntimeIds, strings: &mut Vec<String>,
        patched: &BTreeSet<String>) -> Result<Self, String>
    {
        let target = &lowering.target;
        let widths = Codec { layouts: &program.config.layouts, keys: program.config.keys(), ids };
        let mut constants = Default::default();
        let tables = lowering.fill(program, ids, strings, &mut constants, patched).map_err(|error| format!("区域入口 {target} 的读表数据：{error}"))?;
        let table_words: Vec<_> = tables.iter().map(|table| table.as_ptr()).collect();
        let mut fields = Vec::new();
        for (kind, path, width) in &lowering.fields {
            let field = if path.is_empty() && width.is_none() {
                let rt::Kind::Resource(resource) = kind else { return Err(format!("区域入口 {target} 的根描述符不是资源").into()) };
                let name = ids.resources.identity(*resource).ok_or_else(|| format!("区域入口 {target} 的资源未编号"))?;
                let layout = &program.config.layouts[&program.config.resources[name].0];
                let root = link_resource_root(world, plan, *kind, layout, &program.config.layouts, ids, &mut vec![])
                    .ok_or_else(|| format!("区域入口 {target} 的资源根 {name} 无法链接"))?;
                rt::RegionFieldV2 { column: root, root_column: root, offset: 0, width: 0, kind: 1 }
            } else {
                world.link_region_field_v2(plan, *kind, path)
                    .map_err(|error| format!("区域入口 {target} 的字段 {kind:?}/{path:?} 无法链接：{error:?}"))?
            };
            if width.is_some_and(|width| field.width != width) { return Err(format!("区域入口 {target} 的字段宽度不符")); }
            fields.push(field);
        }
        let components = lowering.components.iter().map(|&component| world.link_region_component_v2(plan, component)
            .map_err(|error| format!("区域入口 {target} 的组件 {component} 无法链接：{error:?}"))).collect::<Result<Vec<_>, _>>()?;
        let sums = lowering.sums.iter().map(|(kind, path)| world.link_region_sum_v2(plan, *kind, path)
            .map_err(|error| format!("区域入口 {target} 的和型字段 {kind:?}/{path:?} 无法链接：{error:?}"))).collect::<Result<Vec<_>, _>>()?;
        let mut arrays = Vec::new();
        for (resource, path, width) in &lowering.arrays {
            let array = world.link_region_array_v2(plan, *resource, path)
                .map_err(|error| format!("区域入口 {target} 的数组 {resource}/{path:?} 无法链接：{error:?}"))?;
            if array.width != *width { return Err(format!("区域入口 {target} 的数组元素宽度不符")); }
            arrays.push(array);
        }
        let spans = lowering.spans.iter().map(|(kind, path, width)| {
            let steps: Vec<_> = path.iter().map(|&step| (step != super::hosted::nests::INDEX).then_some(step)).collect();
            world.link_nested_span(*kind, &steps).filter(|(_, cells)| cells == width).map(|(offset, _)| offset)
                .ok_or_else(|| format!("区域入口 {target} 的嵌套位置 {kind:?}/{path:?} 无法链接"))
        }).collect::<Result<Vec<_>, _>>()?;
        let code = unsafe { std::mem::transmute::<*mut c_void, rt::RegionEntryV2>(library.symbol(&lowering.symbol)?) };
        let input_item = lowering.inputs.as_ref().map_or(Ok(0), |layout| {
            widths.layouts.get(layout).map(|_| widths.words(layout))
                .ok_or_else(|| format!("区域入口 {target} 的事件布局没有定长字宽"))
        })?;
        Ok(Self {
            lowering: lowering.clone(), code, input_item,
            request_params: lowering.externs.iter()
                .map(|ext| ext.arg_layouts.iter().map(|(ty, _)| ty.clone()).collect()).collect(),
            input_plan: lowering.inputs.as_deref().map(|layout| inputs::InputPlan::link(&widths, layout)),
            input_column: 0,
            data: super::hosted::Entry { id: index, fields: fields.as_ptr(), sums: sums.as_ptr(), components: components.as_ptr(),
                arrays: arrays.as_ptr(), tables: table_words.as_ptr(), spans: spans.as_ptr(), slots: ptr::null(), guards: ptr::null(),
                buffer_count: lowering.buffers.len(), input_item, queries: u32::from(!lowering.queries.is_empty()), literal_count: 0 },
            slots: Vec::new(),
            guards: Vec::new(),
            _fields: fields, _sums: sums, _components: components, arrays,
            _tables: tables, _table_words: table_words, _spans: spans, _constants: constants, host_ops: std::array::from_fn(|_| Cell::new(0)),
        })
    }
}

/// 交给生成代码的一页嵌套数组，与 `hosted.c` 的 `N6Page` 前六项同形。
#[repr(C)]
struct NestedView {
    words: *mut u64,
    stamps: *const u64,
    count: usize,
    len: usize,
    width: usize,
    epoch: u64,
}

/// 生成代码指的世界位置。经过下标的路径由 `marks` 给出沿途见证，是否仍有效由随后的读写复验。
fn locate(world: &rt::Fast, root: rt::Root, path: &[u32], marks: u64) -> Result<rt::Place, u32> {
    use super::hosted::nests::INDEX;
    let depth = path.iter().filter(|&&step| step == INDEX).count();
    if depth == 0 {
        return path.iter().try_fold(rt::Place { root, path: vec![] }, |place, &id| world.project(&place, rt::Step::Field(id)))
            .map_err(region_status);
    }
    let marks = unsafe { std::slice::from_raw_parts(marks as *const [u64; 3], depth) };
    let mut marks = marks.iter();
    let path = path.iter().map(|&step| if step == INDEX {
        let &[at, epoch, stamp] = marks.next().unwrap();
        (rt::Step::Index(at as i32), (epoch, stamp))
    } else { (rt::Step::Field(step), (0, 0)) }).collect();
    Ok(rt::Place { root, path })
}

impl HostedFrame<'_> {
    fn params(&mut self) -> (&mut Vec<u64>, TextPool<'_>) {
        let scratch = self.scratch.as_deref_mut().unwrap();
        (&mut scratch.params, TextPool { session: self.session, dynamic: &mut scratch.dynamic_texts })
    }

    fn result(&mut self, codec: &Codec<'_, impl std::borrow::Borrow<rt::RuntimeIds>>) -> rt::Value {
        let scratch = self.scratch.as_deref_mut().unwrap();
        let texts = TextPool { session: self.session, dynamic: &mut scratch.dynamic_texts };
        codec.unflatten(&self.entry.lowering.result, &mut scratch.result.iter().copied(), &texts)
    }

    /// 只读当前帧的事件，直接填入本次调用的字槽；零宽事件也要计数。
    fn prepare_inputs<'a>(&mut self, inputs: impl Iterator<Item = &'a Value>) {
        let HostedScratch { input_words, input_count, dynamic_texts, .. } = self.scratch.as_deref_mut().unwrap();
        let width = self.entry.input_item;
        let plan = self.entry.input_plan.as_ref().unwrap();
        let mut texts = TextPool { session: self.session, dynamic: dynamic_texts };
        for value in inputs {
            let start = input_words.len();
            input_words.resize(start + width, 0);
            plan.encode(value, &mut input_words[start..], &self.session.ids, &mut texts);
            *input_count += 1;
        }
    }

    /// 本次调用的数据放进栈上的调用包，区域回调借用本次调用的世界和结构修改接口。
    fn invoke(&mut self, world: &mut rt::Fast, structure: &mut impl Structure, [budget, fuel]: &mut [u64; 2], metered: bool,
    ) -> Result<(), (Fault, Site)> {
        self.enter(world, structure, budget, fuel, metered, None)
    }

    fn enter(&mut self, world: &mut rt::Fast, structure: &mut impl Structure, budget: &mut u64, fuel: &mut u64,
        metered: bool, window: Option<(&[u64], &mut [u64])>,
    ) -> Result<(), (Fault, Site)> {
        use super::hosted::{Call, Operands};
        let entry = self.entry;
        let session = self.session;
        let births = structure.births();
        let (params, result, buffers, inputs, inputs_len) = if let Some((params, result)) = window {
            debug_assert!(entry.lowering.buffers.is_empty() && entry.lowering.inputs.is_none());
            debug_assert_eq!(params.len(), entry.lowering.param_words);
            debug_assert_eq!(result.len(), entry.lowering.result_words);
            (params.as_ptr(), result.as_mut_ptr(), ptr::null_mut(), ptr::null(), 0)
        } else {
            // 生成代码与扩容回调都只经这一个裸指针访问描述符。
            let HostedScratch { params, result, buffers, input_words, input_count, dynamic_texts, .. } =
                self.scratch.as_deref_mut().unwrap();
            let (inputs, inputs_len) = if let Some(column) = self.inputs {
                // 段根没有参数，动态句柄的起点相同。调用期间产生的新文本仍归这次调用。
                dynamic_texts.extend_from_slice(&column.texts);
                (column.words.as_ptr(), column.count)
            } else {
                (input_words.as_ptr(), *input_count)
            };
            (params.as_ptr(), result.as_mut_ptr(), buffers.as_mut_ptr(), inputs, inputs_len)
        };
        let mut call = Call { entry: &entry.data, births: births.as_ptr(), births_len: births.len(), params, result, buffers,
            inputs, inputs_len, inputs_item: entry.input_item, metered: metered.into(), depth: 0, heap: session.heap };
        let mut cursor = None;
        let mut fault = rt::RegionFaultV2::default();
        // 短调用通常没有宿主操作。首个回调才借缓冲组、初始化查询状态。
        let mut queries = None;
        let mut locations = access::Locations::default();
        let callback = |world: &mut rt::Fast, cursor: &mut Option<rt::Cursor>, live_budget: &mut u64, _live_fuel: &mut u64,
            fault_out: &mut rt::RegionFaultV2, operation, data: *mut c_void| {
            if operation == scalar::FAULT {
                // 原生字窗口仅在故障时回到宿主，保留 JIT 的原始位点。
                session.foreign_fault.set(unsafe { data.cast::<Option<(Fault, Site)>>().as_mut().unwrap().take() });
                fault_out.kind = FOREIGN_FAULT;
                return rt::REGION_V2_FAULT;
            }
            let args = unsafe { &*data.cast::<Operands>() };
            let HostedScratch { storage, borrowed, dynamic_texts, .. } =
                self.scratch.get_or_insert_with(|| session.take_scratch()).as_mut();
            let (root, activations) = queries.get_or_insert_with(|| (HostedActivation::default(), Vec::<HostedActivation>::new()));
            // 与 `faux_runtime` 的只读操作号一致；其余操作都可能搬动嵌套数组的页。
            if !rt::region_v2_reads_only(operation) { unsafe { (*session.heap).version += 1 }; }
            if matches!(operation, INTERPRET | INTERPRET_PLACES) {
                let mut texts = TextPool { session, dynamic: dynamic_texts };
                let target = &session.interpreted[args.index];
                let places = if operation == INTERPRET { Ok(vec![]) } else {
                    unsafe { target.places(world, &session.entries[args.entry].lowering, args.input) }
                };
                let places = match places { Ok(places) => places, Err(status) => return status };
                return match structure.interpret(target, args.install != 0, args.input, places, args.output, &mut texts) {
                    Ok(()) => 0,
                    Err(failure) => {
                        session.foreign_fault.set(Some((failure.kind, failure.site)));
                        fault_out.kind = FOREIGN_FAULT;
                        rt::REGION_V2_FAULT
                    }
                };
            }
            let source = &session.entries[args.entry];
            let count = &source.host_ops[operation as usize];
            count.set(count.get() + 1);
            let lowering = &source.lowering;
            // 进出会开查询的被调者：换下、换回调用者的活动游标，被调者从空的查询状态开始。
            if operation == 21 {
                activations.last_mut().unwrap_or(root).suspended = cursor.take();
                activations.push(HostedActivation::default());
                return 0;
            }
            if operation == 22 {
                activations.pop();
                *cursor = activations.last_mut().unwrap_or(root).suspended.take();
                return 0;
            }
            let mut texts = TextPool { session, dynamic: dynamic_texts };
            // 返回区域故障码：1 位置失效、2 重复安装、16 溢出、18 预算耗尽、22 宿主错误。
            let mut execute = || -> Result<(), u32> {
                match operation {
                    23 => {
                        let (kind, path) = &lowering.paths[args.index];
                        let rt::Kind::Resource(resource) = kind else { unreachable!("根探测不是资源") };
                        assert!(path.is_empty());
                        let exists = world.root_data(rt::Root::Resource(*resource), None).is_ok();
                        unsafe { args.output.write(u64::from(exists)) };
                    }
                    1 | 2 => {
                        let query = activations.last_mut().unwrap_or(root);
                        query.saved.resize_with(lowering.queries.len(), || None);
                        if let Some(old) = query.active.replace(args.index) { query.saved[old] = cursor.take(); }
                        *cursor = Some(if operation == 1 { world.open(&lowering.queries[args.index]) }
                            else { query.saved[args.index].take().expect("未打开区域查询") });
                    }
                    3 => structure.destroy(world, args.born)?,
                    8 => {
                        let born = structure.spawn(world)?;
                        unsafe { args.output.write(born) };
                    }
                    9 => {
                        let (id, name, layout) = &lowering.installs[args.index];
                        structure.attach(world, args.born, *id, name, layout, args.output, &texts)?;
                    }
                    10 => {
                        // 扩容帧内数组：至少翻倍，换掉描述符里的字地址；生成代码回调后重取。
                        // 存储按（调用深度，缓冲号）取：被调者的缓冲在调用者的 C 栈上，深度在操作数的键里。
                        let buffer = unsafe { &mut *args.output.cast::<super::hosted::Buffer>() };
                        let width = lowering.buffers[args.index];
                        let cap = (args.value as usize).max(buffer.cap * 2).max(4);
                        let depth = args.key as usize;
                        if storage.len() <= depth { storage.resize_with(depth + 1, Vec::new); }
                        let level = &mut storage[depth];
                        if level.len() <= args.index { level.resize_with(args.index + 1, Vec::new); }
                        let words = &mut level[args.index];
                        words.resize(cap * width, 0);
                        buffer.words = words.as_mut_ptr();
                        buffer.cap = cap;
                    }
                    6 => {
                        let query = activations.last_mut().unwrap_or(root);
                        query.pairs.resize_with(lowering.queries.len(), || None);
                        query.pairs[args.index] = Some((world.open(&lowering.queries[args.index]), None));
                    }
                    7 => {
                        // 与旧路径的成对推进同序：左行在每一对到达时重验可见，右行由右游标复核。
                        let query = activations.last_mut().unwrap_or(root);
                        let (next, pair) = query.pairs[args.index].as_mut().expect("未打开成对查询");
                        let output = unsafe { std::slice::from_raw_parts_mut(args.output, 3) };
                        loop {
                            if let Some((born, checkpoint, right)) = pair {
                                let mut left = checkpoint.clone();
                                let visible = std::iter::from_fn(|| world.next_born(&mut left)).find(|candidate| candidate >= born);
                                if visible == Some(*born) && let Some(partner) = world.next_born(right) {
                                    output.copy_from_slice(&[1, *born, partner]);
                                    break;
                                }
                            }
                            let checkpoint = next.clone();
                            let Some(born) = world.next_born(next) else {
                                output[0] = 0;
                                break;
                            };
                            *pair = Some((born, checkpoint, next.clone()));
                        }
                    }
                    24 | 25 | 30 => {
                        let (kind, path, layout) = &lowering.array_ops[args.index];
                        let root = match *kind {
                            rt::Kind::Component(id) => rt::Root::Component(args.born, id, args.install),
                            rt::Kind::Resource(id) => rt::Root::Resource(id),
                            rt::Kind::Local(_) => unreachable!("区域世界字段不能位于局部槽"),
                        };
                        let place = locate(world, root, path, args.key)?;
                        match operation {
                            24 => {
                                let value = world.read(&place).map_err(region_status)?;
                                let output = unsafe { std::slice::from_raw_parts_mut(args.output, structure.words(layout)) };
                                structure.flatten(layout, &value, output, &mut texts);
                            }
                            _ => {
                                let value = structure.unflatten(layout, args.output, &texts);
                                world.edit(&place, &rt::Edit::Write(value)).map_err(region_status)?;
                            }
                        }
                    }
                    26 => {
                        let layout = &lowering.events[args.index];
                        let items = structure.events(world, layout);
                        let stride = structure.words(layout);
                        let mut handle = 0;
                        if !items.is_empty() {
                            let words;
                            (handle, words) = texts.array(items.len(), stride);
                            for (index, item) in items.iter().enumerate() {
                                let output = unsafe { std::slice::from_raw_parts_mut(words.add(index * stride), stride) };
                                structure.flatten(layout, item, output, &mut texts);
                            }
                        }
                        unsafe { args.output.write(handle) };
                    }
                    27 => {
                        let layout = &lowering.events[args.index];
                        let value = structure.unflatten(layout, args.output, &texts);
                        structure.emit(world, layout, value);
                    }
                    28 => {
                        let codes: Vec<u64> = texts.get(args.key).chars().map(u64::from).collect();
                        let mut handle = 0;
                        if !codes.is_empty() {
                            let words;
                            (handle, words) = texts.array(codes.len(), 1);
                            unsafe { ptr::copy_nonoverlapping(codes.as_ptr(), words, codes.len()) };
                        }
                        unsafe { args.output.write(handle) };
                    }
                    29 => {
                        let (_, codes) = unsafe { super::hosted::array_words(args.key, 1) };
                        let text: String = codes.iter().map(|&code| u32::try_from(code).ok().and_then(char::from_u32)
                            .unwrap_or(char::REPLACEMENT_CHARACTER)).collect();
                        let handle = texts.intern(text);
                        unsafe { args.output.write(handle) };
                    }
                    rt::REGION_INSPECT | rt::REGION_EDIT => {
                        locations.execute(args, lowering, world, structure, &mut texts, borrowed)?;
                    }
                    4 | 5 | rt::REGION_MAP_HAS => {
                        let (kind, path) = &lowering.paths[args.index];
                        let root = match *kind {
                            rt::Kind::Component(id) => rt::Root::Component(args.born, id, args.install),
                            rt::Kind::Resource(id) => rt::Root::Resource(id),
                            rt::Kind::Local(_) => unreachable!("区域动态表不能位于局部槽"),
                        };
                        let field = path.iter().try_fold(rt::Place { root, path: vec![] }, |place, &id| world.project(&place, rt::Step::Field(id)));
                        if operation == rt::REGION_MAP_HAS {
                            let key = match args.value {
                                0 => rt::Key::registry(args.key as u32),
                                1 => rt::Key::Int(args.key as i32),
                                2 => rt::Key::signed(args.key as i64),
                                _ => unreachable!("未知键编码"),
                            };
                            let found = field.and_then(|p| world.has_key(&p, &key)).unwrap_or(false);
                            unsafe { args.output.write(u64::from(found)) };
                            return Ok(());
                        }
                        let key = rt::Key::registry(args.key as u32);
                        if operation == 5 {
                            world.edit(&field.map_err(region_status)?, &rt::Edit::Put(key, rt::Value::Word(args.value))).map_err(region_status)?;
                        } else {
                            let [some, none] = lowering.optional_tags.expect("区域可选字槽缺分支编号");
                            let output = unsafe { std::slice::from_raw_parts_mut(args.output, 2) };
                            output.copy_from_slice(&[none.into(), 0]);
                            match field.and_then(|field| world.project(&field, rt::Step::Key(key))) {
                                Ok(place) => {
                                    let rt::Value::Word(word) = world.read(&place).map_err(region_status)? else { unreachable!("区域动态表项不是字") };
                                    output.copy_from_slice(&[some.into(), word]);
                                }
                                Err(rt::Fault::InvalidLocation) => (),
                                Err(error) => return Err(region_status(error)),
                            }
                        }
                    }
                    11..=16 | 32..=35 => {
                        let resolve_place = |world: &rt::Fast, kind: rt::Kind, path: &[u32]| -> Result<rt::Place, u32> {
                            let root = match kind {
                                rt::Kind::Component(id) => rt::Root::Component(args.born, id, args.install),
                                rt::Kind::Resource(id) => rt::Root::Resource(id),
                                rt::Kind::Local(_) => unreachable!("区域世界字段不能位于局部槽"),
                            };
                            locate(world, root, path, args.key)
                        };
                        match operation {
                            11 => {
                                let (kind, path) = &lowering.paths[args.index];
                                let place = resolve_place(world, *kind, path)?;
                                let len = world.collection_len(&place).map_err(region_status)?;
                                unsafe { args.output.write(u64::from(len as u32)) };
                            }
                            12 => {
                                let (kind, path) = &lowering.paths[args.index];
                                let place = resolve_place(world, *kind, path)?;
                                world.edit(&place, &rt::Edit::Clear).map_err(region_status)?;
                            }
                            13 => {
                                let (kind, path, elem_layout) = &lowering.array_ops[args.index];
                                let place = resolve_place(world, *kind, path)?;
                                let item = structure.unflatten(elem_layout, args.input, &texts);
                                world.array_push(&place, item).map_err(region_status)?;
                            }
                            14 => {
                                let (kind, path, elem_layout) = &lowering.array_ops[args.index];
                                let place = resolve_place(world, *kind, path)?;
                                let [some, none] = lowering.optional_tags.expect("区域可选字槽缺分支编号");
                                let width = structure.words(elem_layout);
                                let output = unsafe { std::slice::from_raw_parts_mut(args.output, 1 + width) };
                                match world.array_pop(&place).map_err(region_status)? {
                                    Some(item) => {
                                        output[0] = some.into();
                                        structure.flatten(elem_layout, &item, &mut output[1..], &mut texts);
                                    }
                                    None => {
                                        output.fill(0);
                                        output[0] = none.into();
                                    }
                                }
                            }
                            15 => {
                                let (kind, path) = &lowering.paths[args.index];
                                let place = resolve_place(world, *kind, path)?;
                                let rt::Value::Text(text) = world.read(&place).map_err(region_status)? else {
                                    unreachable!("区域文本字段不是文本")
                                };
                                let handle = texts.intern(text);
                                unsafe { args.output.write(handle) };
                            }
                            16 => {
                                let (kind, path) = &lowering.paths[args.index];
                                let place = resolve_place(world, *kind, path)?;
                                let text = texts.get(args.value).to_owned();
                                world.edit(&place, &rt::Edit::Write(rt::Value::Text(text))).map_err(region_status)?;
                            }
                            32 | 33 => {
                                let (kind, path) = &lowering.paths[args.index];
                                let place = resolve_place(world, *kind, path)?;
                                let number = args.value as usize;
                                let page = if operation == 33 { world.nested_page_mut(&place, number) } else { world.nested_page(&place, number) }
                                    .map_err(region_status)?;
                                let rt::NestedPage { words, witnesses, count, len, width, epoch } = page;
                                unsafe { args.output.cast::<NestedView>().write(NestedView { words, stamps: witnesses, count, len, width, epoch }) };
                            }
                            34 => {
                                let (kind, path, elem_layout) = &lowering.array_ops[args.index];
                                let place = resolve_place(world, *kind, path)?;
                                let item = structure.unflatten(elem_layout, args.input, &texts);
                                world.edit(&place, &rt::Edit::Insert(args.value as i32, item)).map_err(region_status)?;
                            }
                            35 => {
                                let (kind, path) = &lowering.paths[args.index];
                                let place = resolve_place(world, *kind, path)?;
                                world.edit(&place, &rt::Edit::Erase(args.value as i32)).map_err(region_status)?;
                            }
                            _ => unreachable!(),
                        }
                    }
                    17 => {
                        let eq = u64::from(texts.get(args.key) == texts.get(args.value));
                        unsafe { args.output.write(eq) };
                    }
                    rt::REGION_TEXT_LEN => {
                        let len = texts.get(args.key).chars().count() as u64;
                        unsafe { args.output.write(len) };
                    }
                    rt::REGION_TEXT_TAKE => {
                        let n = (args.value as i32).max(0) as usize;
                        let shortened = texts.get(args.key).chars().take(n).collect::<String>();
                        let handle = texts.intern(shortened);
                        unsafe { args.output.write(handle) };
                    }
                    rt::REGION_TEXT_DROP => {
                        let n = (args.value as i32).max(0) as usize;
                        let shortened = texts.get(args.key).chars().skip(n).collect::<String>();
                        let handle = texts.intern(shortened);
                        unsafe { args.output.write(handle) };
                    }
                    rt::REGION_TEXT_CONTAINS => {
                        let found = texts.get(args.key).contains(texts.get(args.value));
                        unsafe { args.output.write(u64::from(found)) };
                    }
                    18 => {
                        let left = texts.get(args.key);
                        let right = texts.get(args.value);
                        let handle = if left.is_empty() {
                            args.value
                        } else if right.is_empty() {
                            args.key
                        } else {
                            let mut combined = String::with_capacity(left.len() + right.len());
                            combined.push_str(left);
                            combined.push_str(right);
                            texts.intern(combined)
                        };
                        unsafe { args.output.write(handle) };
                    }
                    19 => {
                        let layout = &lowering.formats[args.index];
                        let formatted = structure.format_word(layout, args.key, args.value, *live_budget)?;
                        let handle = texts.intern(formatted);
                        unsafe { args.output.write(handle) };
                    }
                    20 => {
                        let plan = &lowering.externs[args.index];
                        let total_words = args.key as usize;
                        let input = if total_words == 0 {
                            &[][..]
                        } else {
                            unsafe { std::slice::from_raw_parts(args.input, total_words) }
                        };
                        let mut arg_values = Vec::with_capacity(plan.arg_layouts.len());
                        let mut offset = 0usize;
                        for (arg_layout, arg_width) in &plan.arg_layouts {
                            let raw = structure.unflatten(arg_layout, input[offset..offset + *arg_width].as_ptr(), &texts);
                            arg_values.push(structure.normalize_extern(arg_layout, raw));
                            offset += *arg_width;
                        }
                        let site = faux_exec::external::Call {
                            name: &plan.name,
                            params: &source.request_params[args.index],
                            result: &plan.ret_layout,
                        };
                        match structure.call_extern(site, &arg_values) {
                            Some(Ok(val)) => {
                                if !structure.rt_value_fits(&plan.ret_layout, &val) {
                                    return Err(22);
                                }
                                let native_val = structure.denormalize_for_native(&plan.ret_layout, val);
                                if plan.ret_width > 0 {
                                    let out = unsafe { std::slice::from_raw_parts_mut(args.output, plan.ret_width) };
                                    structure.flatten(&plan.ret_layout, &native_val, out, &mut texts);
                                }
                            }
                            Some(Err(_)) => return Err(22),
                            None => {
                                if plan.is_unit {
                                    structure.push_host_request(faux_vm::HostRequest::new(
                                        plan.name.clone(), arg_values,
                                        source.request_params[args.index].clone(), &plan.ret_layout,
                                    ));
                                } else {
                                    return Err(22);
                                }
                            }
                        }
                    }
                    _ => unreachable!("未知区域宿主操作"),
                }
                Ok(())
            };
            execute().err().unwrap_or(0)
        };
        // 生成器已计入内联的数组写入；经入口槽调用的下游不在此标记内。
        let reads_arrays_only = entry.lowering.reads_arrays_only && entry.slots.is_empty();
        let mut primary = session.plan.try_borrow_mut().ok();
        let mut spare = primary.is_none().then(|| session.spare_plans.borrow_mut().pop().unwrap_or_else(|| session.pristine.fork()));
        let plan = primary.as_deref_mut().or(spare.as_mut()).unwrap();
        let status = unsafe { world.with_region_v2_host_access(plan, &mut cursor, budget, fuel, &mut fault,
            entry.code, ptr::from_mut(&mut call).cast(), reads_arrays_only, callback) }.expect("托管区域计划不属于当前世界");
        session.spare_plans.borrow_mut().extend(spare);
        if status == 0 { return Ok(()); }
        if fault.kind == FOREIGN_FAULT {
            return Err(session.foreign_fault.take().unwrap());
        }
        assert_eq!(status, rt::REGION_V2_FAULT, "未知托管区域退出状态");
        assert_ne!(fault.kind, 23, "从 {} 进入的区域代码里已证明的断言不成立（生成的 C 第 {} 行）", entry.lowering.target, fault.site);
        let kind = match fault.kind {
            1 => Fault::InvalidLocation,
            2 => Fault::AlreadyInstalled,
            16 => Fault::Overflow,
            17 => Fault::DivideZero,
            18 => Fault::Abandoned,
            19 => Fault::FuelExhausted,
            20 => Fault::OutOfBounds,
            21 => Fault::OverlappingInout,
            22 => Fault::HostError,
            access::MISSING => Fault::MissingKey,
            _ => unreachable!("未知托管区域故障种类"),
        };
        let site = session.data.sites[fault.site as usize].clone();
        assert_eq!(site.ordinal, fault.operation, "托管区域操作序号不符");
        Err((kind, site))
    }
}

impl Births {
    fn logical(&self, row: u64) -> Result<u64, u32> {
        let Some(&last) = self.0.last() else {
            return Ok(row);
        };
        if row <= self.0.len() as u64 {
            return Ok(self.0[row as usize - 1]);
        }
        last.checked_add(row - self.0.len() as u64).ok_or(1)
    }
    fn row(&self, born: u64) -> Result<u64, u32> {
        let Some(&last) = self.0.last() else {
            return Ok(born);
        };
        if born <= last {
            return self
                .0
                .binary_search(&born)
                .map(|index| index as u64 + 1)
                .map_err(|_| 5);
        }
        (born - last).checked_add(self.0.len() as u64).ok_or(5)
    }
}
impl Context<'_> {
    /// 旧路径调用者经桩进入区域调用入口：参数按会话布局平铺成字槽，返回值按布局装回旧表示。
    /// 调用费已由调用者扣过；故障经 `table_fault` 原样交给外壳。
    fn hosted_call(&mut self, index: usize, metered: bool, meter: &mut [u64; 2], window: *const u64, out: *mut u64) -> u32 {
        let Self { hosted, world, births, entities, codec, values, frame, segment, table_fault, extern_handler, host_requests, visible, emitted, .. } = self;
        let hosted = hosted.as_ref().expect("缺托管区域会话");
        let mut call = hosted.frame(index);
        {
            let layouts = &call.entry.lowering.params;
            let (params, mut texts) = call.params();
            for (offset, layout) in layouts.iter().enumerate() {
                let word = unsafe { *window.add(offset) };
                if scalar(&codec.layouts[layout]) {
                    params.push(word);
                } else {
                    codec.flatten(layout, &values[word as usize], params, &mut texts);
                }
            }
        }
        let mut structure = SealedStructure {
            births,
            entities,
            codec,
            extern_handler: extern_handler.as_ref(),
            host_requests,
            visible,
            emitted,
        };
        match call.invoke(world.fast_mut(), &mut structure, meter, metered) {
            Ok(()) => {
                let word = match call.result(codec) {
                    rt::Value::Word(word) => word,
                    value => {
                        values.push(value);
                        values.len() as u64 - 1
                    }
                };
                unsafe { out.write(word) };
                0
            }
            Err((kind, site)) => {
                *table_fault = Some(ExecutionFault { kind, frame: *frame, segment: *segment, site });
                11
            }
        }
    }
    fn capture_interpreted(
        &mut self,
        index: usize,
        pc: usize,
        slots: &BTreeMap<String, u64>,
        window: &[u64],
        owner: usize,
        layer: bool,
        metered: bool,
    ) {
        let mut packet: Vec<_> = saved_slots(self.regions[index])
            .keys()
            .map(|key| slots.get(key).copied().unwrap_or(u64::MAX))
            .collect();
        packet.extend_from_slice(window);
        packet.push(layer.into());
        self.dispatch(
            index,
            pc as i64,
            owner as u64,
            metered.into(),
            ptr::null_mut(),
            packet.as_ptr(),
        )
        .unwrap();
    }
    fn place(&mut self, place: rt::Place) -> u64 {
        let index = self.places.len() as u64;
        self.places.push(place);
        index
    }
    fn project(&mut self, handle: u64, step: rt::Step) -> Result<u64, u32> {
        let source = &self.places[handle as usize];
        let mut target = rt::Place { root: source.root, path: self.place_paths.pop().unwrap_or_default() };
        self.world.fast().project_into(source, step, &mut target).map_err(world_fault)?;
        Ok(self.place(target))
    }
    fn value(&mut self, value: rt::Value) -> u64 {
        if let rt::Value::Word(value) = value {
            value
        } else {
            let index = self.values.len() as u64;
            self.values.push(value);
            index
        }
    }
    fn raw(&self, ty: &str, word: u64) -> rt::Value {
        self.operand(scalar(&self.codec.layouts[ty]), word)
    }
    fn operand(&self, is_word: bool, word: u64) -> rt::Value {
        if is_word {
            rt::Value::Word(word)
        } else {
            self.values[word as usize].clone()
        }
    }
    fn key(&self, ty: &str, value: u64) -> rt::Key {
        self.codec.key(ty, &self.raw(ty, value))
    }
    fn index(&self, ty: &str, value: u64) -> Result<i32, u32> {
        self.codec
            .decode(ty, &rt::Value::Word(value))
            .as_i64()
            .and_then(|value| i32::try_from(value).ok())
            .ok_or(5)
    }
    fn optional(&mut self, layout: &str, value: Option<rt::Value>) -> u64 {
        let value = match value {
            Some(value) => rt::Value::Case(self.codec.variant("some"), Box::new(value)),
            None => self.codec.to_value(layout, &json!({"none":{}})),
        };
        self.value(value)
    }
    fn reset(&mut self) {
        for mut place in self.places.drain(self.program.config.resources.len()..) {
            if place.path.capacity() != 0 {
                place.path.clear();
                self.place_paths.push(place.path);
            }
        }
        self.values.clear();
        self.locals.clear();
        self.started.clear();
        self.suspended = None;
        self.resumed_locals.clear();
        self.frozen.clear();
        self.queries.clear();
        self.arrays.clear();
        self.emitted.clear();
        self.visible.clear();
        self.inputs.clear();
        self.output.clear();
        self.log.clear();
        self.overlay.clear();
        self.host_requests.clear();
    }
    fn open_query(&mut self, query: rt::Query) -> Result<Option<u64>, u32> {
        let cursor = self.world.open(&query);
        let handle = self.queries.len();
        self.queries.push(QueryState {
            query,
            next: cursor,
            pair: None,
        });
        Ok(Some(handle as u64))
    }
    fn query_row(&mut self, cursor: usize) -> Result<Option<rt::Row>, u32> {
        let state = &mut self.queries[cursor];
        self.world
            .next(&mut state.next)
            .map(|born| self.world.row(&state.query, born))
            .transpose()
    }
    fn query_pair(&mut self, cursor: usize) -> Result<Option<[rt::Row; 2]>, u32> {
        loop {
            let state = &mut self.queries[cursor];
            if let Some((born, checkpoint, right)) = &mut state.pair {
                let mut left = checkpoint.clone();
                let visible = std::iter::from_fn(|| self.world.next(&mut left))
                    .find(|candidate| *candidate >= *born);
                if visible == Some(*born)
                    && let Some(partner) = self.world.next(right)
                {
                    return Ok(Some([
                        self.world.row(&state.query, *born)?,
                        self.world.row(&state.query, partner)?,
                    ]));
                }
            }
            let checkpoint = state.next.clone();
            let Some(born) = self.world.next(&mut state.next) else {
                return Ok(None);
            };
            state.pair = Some((born, checkpoint, state.next.clone()));
        }
    }
    fn dispatch(
        &mut self,
        index: usize,
        pc: i64,
        left: u64,
        right: u64,
        out: *mut u64,
        extra: *const u64,
    ) -> Result<Option<u64>, u32> {
        let region = self.regions[index];
        let plan = || &self.operands[index][pc as usize];
        let place = |id| self.places[id as usize].clone();
        let ty = |slot: &str| layout_id(slot_type(region, slot));
        let act = extra as usize;
        let result = match pc as i128 {
            RESUME => {
                self.locals
                    .insert(act, std::mem::take(&mut self.resumed_locals));
                None
            }
            LEAVE => {
                if let Some(locals) = self.locals.remove(&act) {
                    for activation in locals {
                        self.world.fast_mut().leave(activation);
                    }
                }
                None
            }
            OVERLAP => {
                if place(left).overlaps(&place(right)) {
                    return Err(7);
                }
                None
            }
            WORDS | ARRAY_WORDS => {
                let rt::Root::Resource(id) = place(left).root else {
                    unreachable!("直接偏移只接受资源根")
                };
                let root = NativeRoot {
                    born: 0,
                    install: 0,
                    id,
                    kind: 1,
                };
                let mut base = ptr::null_mut();
                let mut len = 0;
                let status = if pc as i128 == WORDS {
                    unsafe { n3_v1_words(self.world.0, root, 0, 0, &mut base) }
                } else {
                    unsafe { n3_v1_array(self.world.0, root, 0, 0, &mut base, &mut len) }
                };
                if status != 0 {
                    return Err(5);
                }
                Some(base as usize as u64)
            }
            _ => match &region.steps[pc as usize].op {
                Op::Int(_, value) => Some(i64::from(*value) as u64),
                Op::Const(dst, constant) => {
                    // 常量无位点、不会失败：标量直接给字，复合值放值堆并给句柄。
                    let layout = ty(dst);
                    let value = self.codec.to_value(layout, constant);
                    if scalar(&self.codec.layouts[layout]) {
                        let rt::Value::Word(bits) = value else {
                            return Err(super::HOST_ERROR);
                        };
                        Some(bits)
                    } else {
                        Some(self.value(value))
                    }
                }
                Op::Yield | Op::Call(..) | Op::Next(..) => {
                    let target = self.program.regions.keys().nth(index).unwrap().clone();
                    let capture = |index, ty: Ty| {
                        let raw = unsafe { extra.add(index).read() };
                        match ty {
                            Ty::Value(layout) if scalar(&self.codec.layouts[&layout]) => {
                                SavedSlot::Value(rt::Value::Word(raw))
                            }
                            _ if raw == u64::MAX => SavedSlot::Empty,
                            Ty::Value(_) | Ty::Maybe(_) => {
                                SavedSlot::Value(self.values[raw as usize].clone())
                            }
                            Ty::Inout(_) | Ty::ReadOnly(_) => SavedSlot::Place(place(raw)),
                            Ty::Cursor(_) | Ty::EntityCursor(_) | Ty::QueryCursor(..) => {
                                SavedSlot::Query(self.queries[raw as usize].clone())
                            }
                            Ty::InputCursor(_) => {
                                let (items, offset) = self.inputs[raw as usize].clone();
                                SavedSlot::Inputs(items, offset)
                            }
                            Ty::ArrayCursor(..) => {
                                let (place, offset) = self.arrays[raw as usize].clone();
                                SavedSlot::Array(place, offset)
                            }
                            Ty::FrozenCursor(_) => SavedSlot::Frozen(
                                region.steps[(raw >> 32) as usize].site.clone(),
                                self.frozen[raw as u32 as usize],
                            ),
                        }
                    };
                    let keys = saved_slots(region);
                    let width = keys.len();
                    let slots = keys
                        .into_iter()
                        .enumerate()
                        .map(|(index, (id, ty))| (id, capture(index, ty)))
                        .collect();
                    let params = &region.header.signature.params;
                    let window = params
                        .iter()
                        .enumerate()
                        .map(|(index, (_, ty))| capture(width + index, ty.clone()))
                        .collect();
                    let destination = match &region.steps[pc as usize].op {
                        Op::Call(dst, ..) | Op::Next(dst, ..) => Some(dst.clone()),
                        _ => None,
                    };
                    let caller = destination.is_some();
                    let launch = Launch {
                        resume: Some(ResumeFrame {
                            point: region.steps[pc as usize + 1].site.clone(),
                            schema: self.schemas[&target].clone(),
                            slots,
                            window,
                            destination,
                            layer: unsafe { extra.add(width + params.len()).read() } != 0,
                            locals: self.locals.remove(&(left as usize)).unwrap_or_default(),
                        }),
                        target,
                        args: vec![],
                        metered: right != 0,
                        parents: VecDeque::new(),
                    };
                    if caller {
                        self.suspended.as_mut().unwrap().parents.push_back(launch);
                    } else {
                        self.suspended = Some(launch);
                    }
                    None
                }
                Op::Resource(..) => Some(self.place(rt::Place {
                    root: rt::Root::Resource(plan().id),
                    path: vec![],
                })),
                Op::Local(..) | Op::ReadOnlyLocal(..) => {
                    let plan = plan();
                    self.local_serial += 1;
                    let serial = self.local_serial;
                    self.locals.entry(act).or_default().push(serial);
                    let initial = self.operand(plan.word, left);
                    let value = self.world.fast_mut().local(serial, plan.id, &initial);
                    Some(self.place(value))
                }
                Op::Field(..) if right == 1 => {
                    let rt::Value::Record(fields) = &self.values[left as usize] else {
                        unreachable!("私有字段的基值不是记录")
                    };
                    Some(self.value(fields[&plan().id].clone()))
                }
                Op::Field(..) if right == 2 => Some(
                    self.world
                        .fast()
                        .read_field_word(&self.places[left as usize], plan().id)
                        .map_err(world_fault)?,
                ),
                Op::Field(..) | Op::Case(..) => {
                    let step = if matches!(region.steps[pc as usize].op, Op::Field(..)) {
                        rt::Step::Field(plan().id)
                    } else {
                        rt::Step::Case(plan().id)
                    };
                    Some(self.project(left, step)?)
                }
                Op::Index(_, _, key) | Op::Key(_, _, key) => {
                    let (step, missing) = if matches!(region.steps[pc as usize].op, Op::Index(..)) {
                        let index = self.index(ty(key), right).map_err(|_| super::STACK_INDEX_BOUNDS)?;
                        (rt::Step::Index(index), super::STACK_INDEX_BOUNDS)
                    } else {
                        (rt::Step::Key(self.key(ty(key), right)), super::MISSING_KEY)
                    };
                    // 容器本身还在而子项缺失，报越界或键不存在。
                    Some(self.project(left, step).map_err(|error| {
                        if error == 5 && self.world.fast().collection_len(&self.places[left as usize]).is_ok() { missing } else { error }
                    })?)
                }
                Op::KeyPlace(_, _, key) => {
                    let key = self.key(ty(key), right);
                    let place = self.world.fast().key_place(&self.places[left as usize], key).map_err(world_fault)?;
                    Some(self.place(place))
                }
                Op::ProbeIndex(dst, base, key) => {
                    let projection = match self.codec.layouts[ty(base)] {
                        Layout::Array(_) | Layout::FixedArray(..) => {
                            self.index(ty(key), right).map(rt::Step::Index)
                        }
                        _ => Ok(rt::Step::Key(self.key(ty(key), right))),
                    };
                    let result = projection.and_then(|step| {
                        self.world
                            .fast()
                            .project(&self.places[left as usize], step)
                            .map_err(world_fault)
                    });
                    let value = match result {
                        Ok(place) => Some(self.world.fast().read(&place).map_err(world_fault)?),
                        Err(5) => None,
                        Err(error) => return Err(error),
                    };
                    Some(self.optional(ty(dst), value))
                }
                Op::ProbePlace(_, _, projection, _) => {
                    use faux_exec::ir::PlaceProjection::*;
                    let source = place(left);
                    let projection = match projection {
                        Identity => None,
                        Field(name) => Some(rt::Step::Field(self.codec.field(name))),
                        Case(name) => Some(rt::Step::Case(self.codec.variant(name))),
                        Key(key) => Some(rt::Step::Key(self.key(ty(key), right))),
                        Index(key) => Some(rt::Step::Index(
                            self.index(ty(key), right).map_err(|_| 8u32)?,
                        )),
                    };
                    let observed = if let Some(projection) = projection {
                        self.world.fast().project(&source, projection)
                    } else {
                        self.world.fast().read(&source).map(|_| source)
                    };
                    Some(
                        self.place(
                            observed.map_err(|fault| if fault == rt::Fault::InvalidLocation { 8 } else { world_fault(fault) })?,
                        ),
                    )
                }
                Op::Read(dst, _) if right == 1 => {
                    let (width, layout) = &self.stack_layouts[ty(dst)];
                    let value = self.world.fast().read(&self.places[left as usize]).map_err(world_fault)?;
                    unsafe { out.write_bytes(0, *width) };
                    let words = unsafe { std::slice::from_raw_parts_mut(out, *width) };
                    layout.copy(&value, words);
                    None
                }
                Op::Read(..) if plan().word => Some(
                    self.world.fast().load_place_word(&self.places[left as usize]).map_err(world_fault)?,
                ),
                Op::Read(..) | Op::TakeLocal(..) => {
                    let source = &self.places[left as usize];
                    let value = self.world.fast().read(source).map_err(world_fault)?;
                    if matches!(region.steps[pc as usize].op, Op::TakeLocal(..)) {
                        let rt::Root::Local(serial, _) = source.root else {
                            return Err(5);
                        };
                        if !source.path.is_empty()
                            || !self
                                .locals
                                .get(&act)
                                .is_some_and(|locals| locals.contains(&serial))
                        {
                            return Err(5);
                        }
                        self.world.fast_mut().leave(serial);
                    }
                    Some(self.value(value))
                }
                Op::TryRead(..) => {
                    let value = self.world.fast().try_read(&self.places[left as usize]);
                    let handle = self.values.len() as u64;
                    self.values.push(value.map_or_else(
                        || rt::Value::Record(BTreeMap::new()),
                        |value| rt::Value::Case(0, Box::new(value)),
                    ));
                    Some(handle)
                }
                Op::Adjust {
                    dst,
                    src,
                    delta,
                    scale,
                    floor,
                    cap,
                    conditional,
                } => {
                    // 原生入口在 scratch 顺序放入每个条件，right 是本次传入的字数。
                    if right != conditional.len() as u64 || (right != 0 && extra.is_null()) {
                        return Err(5u32);
                    }
                    let layout = ty(src);
                    let exact = |text: &String| text.parse().unwrap();
                    let value = self.codec.decode(layout, &self.raw(layout, left));
                    let number = Number::of(&self.codec.layouts[layout]).unwrap();
                    let value = number.adjust_enabled(
                            &value,
                            &exact(delta),
                            &exact(scale),
                            floor.as_ref().map(exact),
                            cap.as_ref().map(exact),
                            conditional.iter().enumerate().filter(|(i, _)| unsafe { *extra.add(*i) } != 0)
                                .map(|(_, (_, n))| n.parse(number).unwrap()),
                        )
                        .map_err(|_| 1u32)?;
                    Some(self.value(self.codec.to_value(ty(dst), &value)))
                }
                Op::Write(..) if plan().word => {
                    self.world.fast_mut().store_place_word(&self.places[left as usize], right).map_err(world_fault)?;
                    None
                }
                Op::Write(..) => {
                    let edit = rt::Edit::Write(self.values[right as usize].clone());
                    self.world
                        .fast_mut()
                        .edit(&self.places[left as usize], &edit)
                        .map_err(world_fault)?;
                    None
                }
                Op::Put(_, key, src) | Op::Insert(_, key, src) => {
                    let value = self.raw(ty(src), unsafe { extra.read() });
                    let edit = if matches!(region.steps[pc as usize].op, Op::Put(..)) {
                        rt::Edit::Put(self.key(ty(key), right), value)
                    } else {
                        rt::Edit::Insert(self.index(ty(key), right)?, value)
                    };
                    self.world.fast_mut().edit(&self.places[left as usize], &edit).map_err(world_fault)?;
                    None
                }
                Op::Remove(_, key) | Op::Erase(_, key) => {
                    let edit = if matches!(region.steps[pc as usize].op, Op::Remove(..)) {
                        rt::Edit::Remove(self.key(ty(key), right))
                    } else {
                        rt::Edit::Erase(self.index(ty(key), right)?)
                    };
                    self.world.fast_mut().edit(&self.places[left as usize], &edit).map_err(world_fault)?;
                    None
                }
                Op::Sort(_) | Op::Clear(_) => {
                    let edit = if matches!(region.steps[pc as usize].op, Op::Sort(..)) {
                        rt::Edit::Sort
                    } else {
                        rt::Edit::Clear
                    };
                    self.world.fast_mut().edit(&self.places[left as usize], &edit).map_err(world_fault)?;
                    None
                }
                Op::Equal(_, src, _, negate) => {
                    Some(((*negate) ^ (self.raw(ty(src), left) == self.raw(ty(src), right))).into())
                }
                Op::Builtin(dst, kind, args, _) => {
                    use Builtin::*;
                    let src = &args[0];
                    let value = match kind {
                        EntryName | SaveSlot | IssueTicket => left,
                        ColorRgb | ColorMix => {
                            let third = unsafe { extra.read() };
                            let narrow = |bits| f32::from_bits(bits as u32) as f64;
                            let output = if *kind == ColorRgb {
                                [narrow(left), narrow(right), narrow(third)]
                            } else {
                                let first = self.codec.decode(ty(src), &self.raw(ty(src), left));
                                let second = self
                                    .codec
                                    .decode(ty(&args[1]), &self.raw(ty(&args[1]), right));
                                ["0", "1", "2"].map(|lane| {
                                    let start = f64::from_bits(first[lane].as_u64().unwrap());
                                    let end = f64::from_bits(second[lane].as_u64().unwrap());
                                    start + (end - start) * narrow(third)
                                })
                            }
                            .map(f64::to_bits);
                            self.value(self.codec.to_value(
                                ty(dst),
                                &json!({"0":output[0],"1":output[1],"2":output[2]}),
                            ))
                        }
                        FillCell | PanelText => {
                            let first = self.codec.decode(ty(src), &self.raw(ty(src), left));
                            let second = self
                                .codec
                                .decode(ty(&args[1]), &self.raw(ty(&args[1]), right));
                            self.overlay.push(if *kind == FillCell {
                                let layout = ty(&args[2]);
                                let color = self.codec.decode(layout, &self.raw(layout, unsafe { extra.read() }));
                                let fields = ["0", "1", "2"].map(|field| Number::F64.to_dump(&color[field]));
                                json!({"call":faux_exec::ir::OVERLAY_FILL_CELL,"args":[first,second,fields]})
                            } else {
                                json!({"call":faux_exec::ir::OVERLAY_PANEL_TEXT,"args":[first,second]})
                            });
                            self.value(rt::Value::Record(BTreeMap::new()))
                        }
                        TextCodes | TextFromCodes => {
                            let input = self.codec.decode(ty(src), &self.raw(ty(src), left));
                            let output = if *kind == TextCodes {
                                faux_exec::builtin::codes(&input)
                            } else {
                                faux_exec::builtin::from_codes(&input)
                            };
                            self.value(self.codec.to_value(ty(dst), &output))
                        }
                        TextLength | TextTake | TextDrop | TextContains => {
                            let rt::Value::Text(text) = self.raw(ty(src), left) else { unreachable!() };
                            match kind {
                                TextLength => text.chars().count() as u64,
                                TextTake => self.value(rt::Value::Text(
                                    text.chars().take((right as i32).max(0) as usize).collect()
                                )),
                                TextDrop => self.value(rt::Value::Text(
                                    text.chars().skip((right as i32).max(0) as usize).collect()
                                )),
                                TextContains => {
                                    let rt::Value::Text(part) = self.raw(ty(&args[1]), right) else { unreachable!() };
                                    u64::from(text.contains(part.as_str()))
                                }
                                _ => unreachable!(),
                            }
                        }
                        TextConcat => {
                            let rt::Value::Text(mut prefix) = self.raw(ty(src), left) else {
                                unreachable!("拼接左值不是文本")
                            };
                            let rt::Value::Text(suffix) = self.raw(ty(&args[1]), right) else {
                                unreachable!("拼接右值不是文本")
                            };
                            prefix.push_str(&suffix);
                            self.value(rt::Value::Text(prefix))
                        }
                        Format => {
                            let layout = ty(src);
                            let value = self.codec.decode(layout, &self.raw(layout, left));
                            let text = match Number::of(&self.codec.layouts[layout]) {
                                Some(Number::Integer { .. }) => value.to_string(),
                                Some(number) => {
                                    let digits = usize::try_from(right as i32).map_err(|_| 1u32)?;
                                    if digits as u64 > unsafe { extra.read() } {
                                        return Err(3);
                                    }
                                    let raw = match number {
                                        Number::Fix => {
                                            value.as_i64().unwrap() as f64 / (1u64 << 32) as f64
                                        }
                                        Number::F32 => {
                                            f32::from_bits(value.as_u64().unwrap() as u32) as f64
                                        }
                                        Number::F64 => f64::from_bits(value.as_u64().unwrap()),
                                        Number::Integer { .. } => unreachable!(),
                                    };
                                    format!("{raw:.digits$}")
                                }
                                None => match value {
                                    Value::String(text) => text,
                                    Value::Bool(flag) => flag.to_string(),
                                    _ => unreachable!("格式化值布局不符"),
                                },
                            };
                            self.value(rt::Value::Text(text))
                        }
                        WriteSave => {
                            let rt::Value::Text(issued) = self.raw(ty(src), left) else {
                                unreachable!("存档票据不是文本")
                            };
                            let rt::Value::Text(slot) = self.raw(ty(&args[1]), right) else {
                                unreachable!("存档槽不是文本")
                            };
                            let frame = self.frame;
                            self.log.push(if issued==slot{format!("第 {frame} 帧：已存档到「{slot}」")}else{format!("第 {frame} 帧：拒绝存档。票是发给「{issued}」的，请求写的是「{slot}」")});
                            self.value(rt::Value::Record(BTreeMap::new()))
                        }
                        Print => {
                            let rt::Value::Text(text) = self.raw(ty(src), left) else {
                                unreachable!("打印参数不是文本")
                            };
                            self.output.push(text);
                            self.value(rt::Value::Record(BTreeMap::new()))
                        }
                        Abs => {
                            let layout = ty(src);
                            let input = self.codec.decode(layout, &self.raw(layout, left));
                            let result = Number::of(&self.codec.layouts[layout])
                                .unwrap()
                                .abs(&input)
                                .map_err(|_| 1u32)?;
                            self.value(self.codec.to_value(ty(dst), &result))
                        }
                        MapRemove => {
                            let edit = rt::Edit::Remove(self.key(ty(&args[1]), right));
                            let value = self.world.fast_mut().edit(&self.places[left as usize], &edit).map_err(world_fault)?;
                            self.optional(ty(dst), value)
                        }
                        MapKeys => {
                            let stored = self.world.fast().map_keys(&self.places[left as usize]).map_err(world_fault)?;
                            self.value(self.codec.sorted_keys(ty(dst), stored))
                        }
                        MapLength => {
                            let len = self
                                .world
                                .fast()
                                .collection_len(&self.places[left as usize])
                                .map_err(world_fault)?;
                            u64::from(u32::try_from(len).map_err(|_| 1u32)?)
                        }
                        ArrayClear => {
                            self.world.fast_mut().edit(&self.places[left as usize], &rt::Edit::Clear).map_err(world_fault)?;
                            self.value(rt::Value::Record(BTreeMap::new()))
                        }
                        ArrayLength | ArrayFirst | ArrayContains | ArrayPush | ArrayPop => {
                            let target = &self.places[left as usize];
                            match kind {
                                ArrayLength => self.world.fast().collection_len(target).map_err(world_fault)? as u64,
                                ArrayFirst => {
                                    let item = self.world.fast().array_first(target).map_err(world_fault)?;
                                    self.optional(ty(dst), item)
                                }
                                ArrayContains => {
                                    let item = self.raw(ty(&args[1]), right);
                                    self.world.fast().array_contains(target, &item).map_err(world_fault)?.into()
                                }
                                ArrayPush => {
                                    let item = self.raw(ty(&args[1]), right);
                                    self.world.fast_mut().array_push(target, item).map_err(world_fault)?;
                                    self.value(rt::Value::Record(BTreeMap::new()))
                                }
                                ArrayPop => {
                                    let item = self.world.fast_mut().array_pop(target).map_err(world_fault)?;
                                    self.optional(ty(dst), item)
                                }
                                _ => unreachable!(),
                            }
                        }
                        _ => unreachable!("内建未降级"),
                    };
                    Some(value)
                }
                Op::ExternCall(dst, name, args, _) => {
                    let mut arg_values = Vec::with_capacity(args.len());
                    for (index, arg) in args.iter().enumerate() {
                        let raw_word = unsafe { *extra.add(index) };
                        let arg_ty = ty(arg);
                        let raw = self.raw(arg_ty, raw_word);
                        arg_values.push(self.codec.normalize_extern_value(arg_ty, raw));
                    }
                    let handled = self
                        .extern_handler
                        .as_ref()
                        .and_then(|handler| handler(name, &arg_values));
                    let dst_ty = ty(dst);
                    let value = match handled {
                        Some(Ok(val)) => {
                            if !self.codec.rt_value_fits(dst_ty, &val) {
                                return Err(super::HOST_ERROR);
                            }
                            let native_val = self.codec.denormalize_for_native(dst_ty, val);
                            if scalar(&self.codec.layouts[dst_ty]) {
                                let rt::Value::Word(bits) = native_val else {
                                    return Err(super::HOST_ERROR);
                                };
                                bits
                            } else {
                                self.value(native_val)
                            }
                        }
                        Some(Err(_)) => return Err(super::HOST_ERROR),
                        None => {
                            if matches!(
                                self.codec.layouts.get(dst_ty),
                                Some(Layout::Record(fields)) if fields.is_empty()
                            ) {
                                self.host_requests.push(faux_vm::HostRequest::new(
                                    name.clone(), arg_values,
                                    args.iter().map(|arg| ty(arg).to_owned()).collect(), dst_ty,
                                ));
                                self.value(rt::Value::Record(BTreeMap::new()))
                            } else {
                                return Err(super::HOST_ERROR);
                            }
                        }
                    };
                    Some(value)
                }
                Op::PackRecord(..) => {
                    let values = plan()
                        .fields
                        .iter()
                        .enumerate()
                        .map(|(index, &(key, word))| {
                            (key, self.operand(word, unsafe { *extra.add(index) }))
                        })
                        .collect();
                    Some(self.value(rt::Value::Record(values)))
                }
                Op::PackSum(_, tag, src) => Some(self.value(rt::Value::Case(
                    self.codec.variant(tag),
                    Box::new(self.raw(ty(src), left)),
                ))),
                Op::IsCase(_, src, tag) => Some(
                    matches!(self.raw(ty(src),left),rt::Value::Case(value,_) if value==self.codec.variant(tag))
                        .into(),
                ),
                Op::Spawn(_) => {
                    let born = self.births.logical(self.world.command(json!("Spawn"))?)?;
                    self.entities.insert(born, BTreeSet::new());
                    Some(born)
                }
                Op::Snapshot(_) => Some(self.frame),
                Op::Destroy(_) => {
                    if self.entities.remove(&left).is_some() {
                        self.world
                            .effect(json!({"Destroy":self.births.row(left)?}))?;
                    }
                    None
                }
                Op::Attach(_, name, src) | Op::Install(_, name, src) => {
                    let born = match region.steps[pc as usize].op {
                        Op::Install(born, ..) => born,
                        _ => left,
                    };
                    self.world
                        .effect(json!({"Install":[self.births.row(born)?,self.codec.component(name),self.raw(ty(src),right)]}))?;
                    self.entities.get_mut(&born).unwrap().insert(name.clone());
                    None
                }
                Op::DetachEntity(_, name) | Op::Detach(_, name) => {
                    let born = match region.steps[pc as usize].op {
                        Op::Detach(born, ..) => born,
                        _ => left,
                    };
                    self.world
                        .effect(json!({"Detach":[self.births.row(born)?,self.codec.component(name)]}))?;
                    self.entities.get_mut(&born).unwrap().remove(name);
                    None
                }
                Op::EntityComponent(..) | Op::ProbeComponentPlace(..) => {
                    let root = self.births.row(left).and_then(|row| {
                        self.world
                            .fast()
                            .component(row, plan().id)
                            .map_err(world_fault)
                    });
                    if matches!(region.steps[pc as usize].op, Op::ProbeComponentPlace(..))
                        && matches!(root, Err(5))
                    {
                        return Err(8);
                    }
                    Some(self.place(rt::Place {
                        root: root?,
                        path: vec![],
                    }))
                }
                Op::ProbeComponent(dst, _, name) => {
                    let root = self.births.row(left).and_then(|row| {
                        self.world
                            .fast()
                            .component(row, self.codec.component(name))
                            .map_err(world_fault)
                    });
                    let value = match root {
                        Ok(root) => rt::Value::Case(
                            self.codec.variant("some"),
                            Box::new(
                                self.world
                                    .command(json!({"Read":rt::Place{root,path:vec![]}}))?,
                            ),
                        ),
                        Err(5) => self.codec.to_value(ty(dst), &json!({"none":{}})),
                        Err(error) => return Err(error),
                    };
                    Some(self.value(value))
                }
                Op::RegistryLookup(dst, _, rows) => {
                    let key = self.codec.ids.entries.identity(left as u32).unwrap();
                    Some(self.value(self.codec.to_value(ty(dst), &rows[key])))
                }
                Op::OpenFrozen(..) => {
                    let cursor = self.frozen.len();
                    self.frozen.push(0);
                    Some(((pc as u64) << 32) | cursor as u64)
                }
                Op::AdvanceFrozen(_, dst, _) => {
                    let Op::OpenFrozen(_, layout, items) = &region.steps[(left >> 32) as usize].op
                    else {
                        unreachable!("游标没有冻结表")
                    };
                    let position = &mut self.frozen[left as u32 as usize];
                    let Some(item) = items.get(*position) else {
                        return Err(8);
                    };
                    *position += 1;
                    dst.as_ref()
                        .map(|_| self.value(self.codec.to_value(layout, item)))
                }
                Op::OpenEntities(_, keys) => {
                    return self.open_query(rt::Query {
                        required: keys.iter().map(|key| self.codec.component(key)).collect(),
                        ..rt::Query::default()
                    });
                }
                Op::Open(_, key) => {
                    return self.open_query(rt::Query {
                        required: vec![self.codec.component(key)],
                        ..rt::Query::default()
                    });
                }
                Op::Row(..) => {
                    let mut row = self.query_row(left as usize)?.ok_or(8u32)?;
                    Some(self.place(row.required.pop().unwrap()))
                }
                Op::OpenQuery(_, terms, _) => {
                    let mut query = rt::Query::default();
                    for (key, access) in terms {
                        match access {
                            QueryAccess::Read | QueryAccess::Write => &mut query.required,
                            QueryAccess::Without => &mut query.without,
                            QueryAccess::Optional => &mut query.optional,
                        }
                        .push(self.codec.component(key));
                    }
                    return self.open_query(query);
                }
                Op::AdvanceEntity(dst, _) => {
                    let row = self.query_row(left as usize)?;
                    if right == 1 {
                        let entity = row.map(|row| self.births.logical(row.born)).transpose()?;
                        unsafe {
                            out.write(u64::from(entity.is_some()));
                            out.add(1).write(entity.unwrap_or(0));
                        }
                        return Ok(None);
                    }
                    let value = row
                        .map(|row| self.births.logical(row.born).map(rt::Value::Word))
                        .transpose()?;
                    Some(self.optional(ty(dst), value))
                }
                Op::AdvanceQuery(cursor, bindings, _) => {
                    let Ty::QueryCursor(terms, pairs) = slot_type(region, cursor) else {
                        unreachable!("查询游标类型不符")
                    };
                    let rows = if *pairs {
                        self.query_pair(left as usize)?.map(Vec::from)
                    } else {
                        self.query_row(left as usize)?.map(|row| vec![row])
                    };
                    let Some(rows) = rows else {
                        return Err(8);
                    };
                    let mut index = 0;
                    for row in rows {
                        let mut required = row.required.into_iter();
                        let mut optional = row.optional.into_iter();
                        if bindings[index].is_some() {
                            unsafe {
                                out.add(index).write(self.births.logical(row.born)?);
                            }
                        }
                        index += 1;
                        for (_, access) in terms {
                            let value = match access {
                                QueryAccess::Read | QueryAccess::Write => {
                                    let place = required.next().unwrap();
                                    bindings[index].as_ref().map(|_| self.place(place))
                                }
                                QueryAccess::Optional => {
                                    let value = optional.next().unwrap();
                                    bindings[index]
                                        .as_ref()
                                        .map(|dst| self.optional(ty(dst), value))
                                }
                                QueryAccess::Without => continue,
                            };
                            if let Some(value) = value {
                                unsafe {
                                    out.add(index).write(value);
                                }
                            }
                            index += 1;
                        }
                    }
                    None
                }
                Op::OpenArray(..) => {
                    let target = place(left);
                    self.array_len(&target)?;
                    let handle = self.arrays.len();
                    self.arrays.push((target, 0));
                    Some(handle as u64)
                }
                Op::AdvanceArray(..) => {
                    let (target, index) = &self.arrays[left as usize];
                    if *index >= self.array_len(target)? {
                        return Err(8);
                    }
                    let step = rt::Step::Index(i32::try_from(*index).map_err(|_| 1u32)?);
                    let item = self.world.fast().project(target, step).map_err(world_fault)?;
                    self.arrays[left as usize].1 += 1;
                    Some(self.place(item))
                }
                Op::Component(_, born, name) => {
                    let root = self
                        .world
                        .command(json!({"Component":[self.births.row(*born)?,self.codec.component(name)]}))?;
                    Some(self.place(rt::Place { root, path: vec![] }))
                }
                Op::Emit(layout, _) => {
                    let value = self.codec.decode(layout, &self.raw(layout, left));
                    self.emitted.push(Event {
                        layout: layout.clone(),
                        value,
                    });
                    None
                }
                Op::Events(dst, layout) => {
                    let values = self
                        .visible
                        .iter()
                        .filter(|event| event.layout == *layout)
                        .map(|event| event.value.clone())
                        .collect();
                    Some(self.value(self.codec.to_value(ty(dst), &Value::Array(values))))
                }
                Op::OpenInputs(_, layout) => {
                    let items = self
                        .frame_inputs
                        .iter()
                        .filter(|event| event.layout == *layout)
                        .map(|event| event.value.clone())
                        .collect();
                    let handle = self.inputs.len();
                    self.inputs.push((items, 0));
                    Some(handle as u64)
                }
                Op::AdvanceInput(cursor, dst, _) => {
                    let Ty::InputCursor(layout) = slot_type(region, cursor) else {
                        unreachable!("输入游标类型不符")
                    };
                    let (items, next) = &mut self.inputs[left as usize];
                    let Some(item) = items.get(*next) else {
                        return Err(8);
                    };
                    *next += 1;
                    let value = self.codec.to_value(layout, item);
                    dst.as_ref().map(|_| self.value(value))
                }
                Op::Start(target, _) | Op::Schedule(target, _, _) => {
                    let args = self.program.regions[target]
                        .header
                        .signature
                        .params
                        .iter()
                        .enumerate()
                        .map(|(index, (_, ty))| {
                            let word = unsafe { extra.add(index).read() };
                            match ty {
                                Ty::Inout(_) | Ty::ReadOnly(_) => SavedSlot::Place(place(word)),
                                Ty::Value(_) | Ty::Maybe(_) => {
                                    SavedSlot::Value(self.raw(layout_id(ty), word))
                                }
                                _ => unreachable!("排队参数需要值或位置"),
                            }
                        })
                        .collect();
                    let launch = Launch {
                        target: target.clone(),
                        args,
                        metered: right != 0,
                        resume: None,
                        parents: VecDeque::new(),
                    };
                    if matches!(region.steps[pc as usize].op, Op::Schedule(..)) {
                        let due = self
                            .frame
                            .checked_add((left as i32).max(1) as u64)
                            .ok_or(1u32)?;
                        self.schedules.push((due, launch));
                    } else {
                        self.started.push(launch);
                    }
                    None
                }
                _ => unreachable!("未降级的世界操作"),
            },
        };
        Ok(result)
    }
    fn array_len(&self, target: &rt::Place) -> Result<usize, u32> {
        self.world
            .fast()
            .collection_len(target)
            .map(|len| len as usize)
            .map_err(world_fault)
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn n6_hot(
    context: *mut c_void,
    kind: u64,
    left: u64,
    right: u64,
    out: *mut u64,
) -> u32 {
    let context = unsafe { &mut *context.cast::<Context<'_>>() };
    let result = match kind as usize {
        HOT_LOAD => context
            .world
            .fast()
            .load_place_word(&context.places[left as usize])
            .map_err(world_fault),
        HOT_FIELD => context
            .world
            .fast()
            .read_field_word(&context.places[left as usize], right as u32)
            .map_err(world_fault),
        HOT_STORE => {
            return context
                .world
                .fast_mut()
                .store_place_word(&context.places[left as usize], right)
                .map_or_else(world_fault, |()| 0);
        }
        HOT_COMPONENT => context
            .births
            .row(left)
            .and_then(|row| {
                context
                    .world
                    .fast()
                    .component(row, right as u32)
                    .map_err(world_fault)
            })
            .map(|root| context.place(rt::Place { root, path: vec![] })),
        _ => unreachable!("未知热访问"),
    };
    match result {
        Ok(value) => {
            unsafe { out.write(value) };
            0
        }
        Err(status) => status,
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn n6_world(
    context: *mut c_void,
    region: u64,
    pc: u64,
    left: u64,
    right: u64,
    out: *mut u64,
    extra: *const u64,
) -> u32 {
    let context = unsafe { &mut *context.cast::<Context<'_>>() };
    world_dispatch(context, region as usize, pc, left, right, out, extra)
}

unsafe extern "C" fn n6_world_rebased(
    context: *mut c_void,
    region: u64,
    pc: u64,
    left: u64,
    right: u64,
    out: *mut u64,
    extra: *const u64,
) -> u32 {
    let context = unsafe { &mut *context.cast::<Context<'_>>() };
    let region = context.native_region_map[region as usize].expect("原生区域未发布");
    if pc as i64 == TABLE_READ_PAIR as i64 {
        use super::region::read_pair_ordered;
        let [start, meter] = unsafe { extra.cast::<[usize; 2]>().read() };
        let [budget, fuel] = unsafe { &mut *(meter as *mut [u64; 2]) };
        let field = context.operands[region][start].id;
        let roots = [&context.places[left as usize], &context.places[right as usize]];
        let slots = roots.map(|place| match place.root {
            rt::Root::Component(born, ..) => context.world.fast().entity_slot(born),
            _ => Err(rt::Fault::InvalidLocation),
        });
        let mut slots = slots.into_iter();
        let value = context.table.as_ref().unwrap().pairs.as_ref().unwrap().read(roots, field,
            |_| slots.next().unwrap(),
            |fields, entry, data| context.world.fast_mut().with_region(fields, budget, fuel, entry, data),
        ).unwrap_or_else(|| {
            let world = context.world.fast();
            read_pair_ordered(roots, field, |root, step| world.project(root, step), |place| world.read(place))
        });
        return match value {
            Ok(values) => { unsafe { out.cast::<[u64; 2]>().write(values.map(|value| context.value(value))) }; 0 }
            Err(status) => status,
        };
    }
    if pc as i64 == TABLE_CALL as i64 {
        let dispatch = context.table.as_ref().unwrap().clone();
        let source = context.regions[region];
        let target = match &source.steps[left as usize].op {
            Op::Call(_, target, _) => target,
            Op::Next(..) => source.header.lower.as_ref().unwrap(),
            _ => unreachable!("读表调用位点不符"),
        };
        let [meter, site, args, activation] = unsafe { extra.cast::<[usize; 4]>().read() };
        if let Some(&index) = dispatch.checked.get(target) {
            let callee = context.regions[index];
            let length = callee.header.signature.params.len()
                + if context.schemas.contains_key(target) {
                    1 + saved_slots(callee).len()
                } else {
                    0
                };
            let (frame, segment, program) = (context.frame, context.segment, context.program);
            let result = interpreted::Interpreter {
                context,
                program,
                image: dispatch.image,
                entries: &dispatch.entries,
                checked: &dispatch.checked,
                frame,
            }
            .interpret(
                index,
                unsafe { std::slice::from_raw_parts(args as *const u64, length) },
                segment,
                unsafe { &mut *(meter as *mut [u64; 2]) },
                right != 0,
                activation as *const u64,
            );
            return match result {
                Ok(Some(value)) => {
                    unsafe { out.write(value) };
                    0
                }
                Ok(None) => 10,
                Err(fault) => {
                    context.table_fault = Some(fault);
                    11
                }
            };
        }
        return unsafe {
            dispatch.entries.invoke(
                target,
                dispatch.image.symbols[target],
                ptr::from_mut(context).cast(),
                meter as *mut u64,
                site as *mut u64,
                out,
                args as *const u64,
                activation as *const u64,
                right != 0,
            )
        };
    }
    world_dispatch(context, region, pc, left, right, out, extra)
}

fn world_dispatch(
    context: &mut Context<'_>,
    region: usize,
    pc: u64,
    left: u64,
    right: u64,
    out: *mut u64,
    extra: *const u64,
) -> u32 {
    if pc as i64 as i128 == HOSTED_CALL {
        let [meter, window] = unsafe { extra.cast::<[usize; 2]>().read() };
        return context.hosted_call(left as usize, right != 0, unsafe { &mut *(meter as *mut [u64; 2]) }, window as *const u64, out);
    }
    if pc as i64 as i128 == TABLE_READ_PAIR {
        use super::region::read_pair_ordered;
        let [start, meter, _] = unsafe { extra.cast::<[usize; 3]>().read() };
        let id = context.operands[region][start].id;
        let roots = [&context.places[left as usize], &context.places[right as usize]];
        let pairs = context.sealed_pairs.as_mut().expect("封闭镜像缺成对读取计划");
        let value = pairs.read(context.world.fast_mut(), roots, id, start, &context.regions[region].steps,
            unsafe { &mut *(meter as *mut [u64; 2]) }).unwrap_or_else(|| {
                let world = context.world.fast();
                read_pair_ordered(roots, id, |root, step| world.project(root, step), |place| world.read(place))
            });
        return match value {
            Ok(values) => { unsafe { out.cast::<[u64; 2]>().write(values.map(|value| context.value(value))) }; 0 }
            Err(status) => status,
        };
    }
    match context.dispatch(region, pc as i64, left, right, out, extra) {
        Ok(value) => {
            if let Some(value) = value {
                unsafe { out.write(value) }
            }
            0
        }
        Err(status) => status,
    }
}

pub struct Session<'a, E = DynamicEntries<'a>> {
    interpreted: BTreeMap<String, usize>,
    checked: BTreeMap<String, usize>,
    pub interpreted_segments: u64,
    program: &'a Program,
    image: &'a Image,
    entries: E,
    context: Context<'a>,
    frame: u64,
    sync_roots: Vec<usize>,
    queued: Vec<Launch>,
    published: Vec<(u64, Event)>,
    pub events: Vec<Event>,
    pub output: Vec<String>,
    pub log: Vec<String>,
    pub overlay: Vec<Value>,
    pub host_requests: Vec<faux_vm::HostRequest>,
    last_segments: u64,
}
impl<'a> Session<'a> {
    /// # Safety
    /// `image` 必须由 `program` 降级，且 `library` 必须由该镜像按同一 ABI 构建。
    pub unsafe fn new(
        program: &'a Program,
        image: &'a Image,
        library: &'a Library,
    ) -> Result<Self, String> {
        Self::dynamic(program, image, library, n6_world)
    }

    /// # Safety
    /// 镜像必须由动态降级器生成，只保留该会话已发布的签版及其直接目标。
    /// 调度器只能进入这些签版或原有任务解释入口；本入口不提供通用解释回退。
    pub unsafe fn new_rebased(
        program: &'a Program,
        image: &'a Image,
        library: &'a Library,
    ) -> Result<Self, String> {
        let indices: BTreeMap<_, _> = program
            .regions
            .keys()
            .enumerate()
            .map(|(index, name)| (name, index))
            .collect();
        let mut map = vec![None; image.symbols.values().max().map_or(0, |index| index + 1)];
        for (name, &index) in &image.symbols {
            map[index] = Some(
                *indices
                    .get(name)
                    .ok_or_else(|| format!("会话没有签版对应区域：{name}"))?,
            );
        }
        let mut session = Self::dynamic(program, image, library, n6_world_rebased)?;
        session.context.native_region_map = map;
        Ok(session)
    }

    /// # Safety
    /// 镜像必须是已发布计划所用的可替换动态镜像，且库来自同一镜像。
    /// `value_vm` 必须由同一份已发布的 `loaded` 准备。
    pub unsafe fn new_mixed(
        loaded: &'a faux_pipeline::Loaded,
        image: &'a Image,
        library: &'a Library,
        value_vm: &'a ValueVmCode,
    ) -> Result<Self, String> {
        use faux_exec::abi::Binding;
        let program = &loaded.program;
        let plan = loaded.backend_plan().ok_or("会话没有已发布入口计划")?;
        let signed: BTreeMap<_, _> = plan
            .entries
            .iter()
            .filter_map(|(key, binding)| match binding {
                Binding::Signed(symbol) => Some((key.region.as_str(), symbol.as_str())),
                _ => None,
            })
            .collect();
        for (name, index) in &image.symbols {
            if signed.get(name.as_str()).copied() != Some(format!("region{index}").as_str()) {
                return Err(format!("镜像符号不是会话签版：{name}"));
            }
        }
        if image.symbols.len() != signed.len() {
            return Err("镜像缺已发布签版".into());
        }
        let mut session = unsafe { Self::new_rebased(program, image, library)? };
        session.interpreted.clear();
        session.checked = program
            .regions
            .keys()
            .enumerate()
            .filter(|(_, name)| !image.symbols.contains_key(*name))
            .map(|(index, name)| (name.clone(), index))
            .collect();
        for (name, &index) in &session.checked {
            if value_vm.contains(name) {
                continue;
            }
            for step in &session.context.regions[index].steps {
                if !interpreted::supports(&step.op) {
                    return Err(format!(
                        "混合解释缺操作：{name} {} {:?}",
                        step.site, step.op
                    ));
                }
            }
        }
        session.context.value_vm = Some(value_vm.link()?);
        let pairs = if image.region_fields {
            Some(super::region::PairFields::link(program, &session.context.codec.ids,
                unsafe { std::mem::transmute::<*mut c_void, rt::RegionEntry>(library.symbol("n6_region_read4")?) },
                |component, path| session.context.world.fast().link_field_span(component, path)))
        } else { None };
        session.context.table = Some(std::sync::Arc::new(TableDispatch {
            image,
            entries: DynamicEntries {
                entries: session.entries.entries.clone(),
                bridge: n6_world_rebased,
                _library: library,
            },
            checked: session.checked.clone(),
            pairs,
        }));
        Ok(session)
    }

    fn dynamic(
        program: &'a Program,
        image: &'a Image,
        library: &'a Library,
        bridge: Bridge,
    ) -> Result<Self, String> {
        let entries = image
            .symbols
            .iter()
            .map(|(name, index)| Ok((name.clone(), library.entry(*index)?)))
            .collect::<Result<_, String>>()?;
        let mut session = Self::with_entries(
            program,
            image,
            DynamicEntries {
                entries,
                bridge,
                _library: library,
            },
            &runtime_ids(program),
        )?;
        if image.sealed_pairs {
            let entry = unsafe { std::mem::transmute::<*mut c_void, rt::RegionEntryV2>(library.symbol("n6_paired_read_v2")?) };
            session.context.sealed_pairs = Some(super::region::SealedPairs::link(program,
                &session.context.codec.ids, session.context.world.fast(), entry));
        }
        if !image.hosted.is_empty() {
            session.context.hosted = Some(HostedSession::link(session.context.world.fast(), image, 0..image.hosted.len(), library,
                program, &session.context.codec.ids, None)?);
        }
        Ok(session)
    }
}

impl<'a> Session<'a, LinkedEntries> {
    /// # Safety
    /// `dispatch` 必须与镜像的区域编号及调用 ABI 一致。
    pub unsafe fn linked(
        program: &'a Program,
        image: &'a Image,
        dispatch: Dispatch,
    ) -> Result<Self, String> {
        let ids = image.direct_ids().ok_or("静态镜像缺会话编号")?;
        unsafe { Self::linked_with_ids(program, image, dispatch, ids) }
    }

    /// # Safety
    /// `dispatch` 必须来自同一镜像。
    pub unsafe fn linked_with_ids(
        program: &'a Program, image: &'a Image, dispatch: Dispatch, ids: &rt::RuntimeIds,
    ) -> Result<Self, String> {
        if !image.direct_ids().is_some_and(|image_ids| image_ids.shares_tables_with(ids)) {
            return Err("直接镜像没有借用桥的会话编号".into());
        }
        Self::with_entries(program, image, LinkedEntries(dispatch), ids)
    }
}

impl<'a, E: Entries> Session<'a, E> {
    fn with_entries(program: &'a Program, image: &'a Image, entries: E, ids: &rt::RuntimeIds) -> Result<Self, String> {
        let config = &program.config;
        let codec = Codec {
            layouts: &config.layouts,
            keys: config.keys(),
            ids: ids.clone(),
        };
        let local_ids: rt::DenseIds = config.layouts.keys().cloned().collect();
        let world = World::new();
        let declare = |kind: rt::Kind, ty: &str| -> Result<(), String> {
            if !supported(&config.layouts, ty, &mut BTreeSet::new()) {
                return Err(format!("未支持运行时布局：{ty}"));
            }
            let decl = rt::Declaration {
                base: codec.shape(ty),
                extensions: vec![],
            };
            world.effect(json!({"Declare":[kind,decl]})).unwrap();
            Ok(())
        };
        for (name, (ty, value)) in &config.resources {
            let id = codec.resource(name);
            declare(rt::Kind::Resource(id), ty)?;
            world
                .effect(json!({"Resource":[id,codec.to_value(ty,value)]}))
                .unwrap();
        }
        for (name, ty) in &config.components {
            declare(rt::Kind::Component(codec.component(name)), ty)?;
        }
        let mut locals = BTreeSet::new();
        let interpreted: BTreeMap<_, _> = interpreted_tasks(program)
            .into_iter()
            .filter(|name| !image.symbols.contains_key(name))
            .map(|name| {
                let index = program.regions.keys().position(|key| key == &name).unwrap();
                (name, index)
            })
            .collect();
        for name in program.regions.keys() {
            let region = &program.regions[name];
            for step in &region.steps {
                if let Op::Local(_, src) | Op::ReadOnlyLocal(_, src) = &step.op {
                    locals.insert(layout_id(slot_type(region, src)));
                }
            }
        }
        for ty in locals {
            declare(rt::Kind::Local(local_ids.resolve(ty).unwrap()), ty)?;
        }
        let mut entities: BTreeMap<u64, BTreeSet<String>> = BTreeMap::new();
        for (born, name, _) in &config.installed {
            entities.entry(*born).or_default().insert(name.clone());
        }
        let births = Births(entities.keys().copied().collect());
        for &born in &births.0 {
            let row: u64 = world.command(json!("Spawn")).unwrap();
            assert_eq!(births.logical(row), Ok(born), "预装实体行序不符");
        }
        for (born, name, value) in &config.installed {
            let shape = &config.components[name];
            world.effect(json!({"Install":[births.row(*born).unwrap(),codec.component(name),codec.to_value(shape,value)]})).unwrap();
        }
        let context = Context {
            sealed_pairs: None,
            hosted: None,
            world,
            stack_layouts: config.layouts.iter().filter_map(|(ty, layout)| {
                if scalar(layout) { return None; }
                let size = super::stack::width(&config.layouts, ty)?;
                Some((ty.as_str(), (size, UnpackStack::link(&codec, ty))))
            }).collect(),
            operands: program
                .regions
                .values()
                .map(|region| {
                    region
                        .steps
                        .iter()
                        .map(|step| OperandPlan::build(region, &step.op, &codec, &local_ids))
                        .collect()
                })
                .collect(),
            places: config
                .resources
                .keys()
                .map(|name| rt::Place {
                    root: rt::Root::Resource(codec.resource(name)),
                    path: vec![],
                })
                .collect(),
            codec,
            program,
            regions: program.regions.values().collect(),
            region_names: program.regions.keys().map(String::as_str).collect(),
            native_region_map: vec![],
            table: None,
            value_vm: None,
            exec_calls: BTreeMap::new(),
            table_fault: None,
            segment: 0,
            values: vec![],
            place_paths: vec![],
            locals: BTreeMap::new(),
            local_serial: 0,
            schedules: vec![],
            started: vec![],
            suspended: None,
            resumed_locals: vec![],
            schemas: sleepers(program)
                .into_iter()
                .map(|name| {
                    let schema = format!(
                        "{}:native.2:{}",
                        program.config.session,
                        faux_pipeline::resume::region_schema(&program.regions[&name])
                    );
                    (name, schema)
                })
                .collect(),
            frame: 0,
            entities,
            births,
            frozen: vec![],
            queries: vec![],
            arrays: vec![],
            emitted: vec![],
            visible: vec![],
            inputs: vec![],
            frame_inputs: Cow::Borrowed(&[]),
            input_columns: None,
            output: vec![],
            log: vec![],
            overlay: vec![],
            host_requests: vec![],
            extern_handler: None,
        };
        Ok(Self {
            program,
            interpreted,
            checked: BTreeMap::new(),
            interpreted_segments: 0,
            image,
            entries,
            context,
            frame: 0,
            sync_roots: vec![],
            queued: vec![],
            published: vec![],
            events: vec![],
            output: vec![],
            log: vec![],
            overlay: vec![],
            host_requests: vec![],
            last_segments: 0,
        })
    }
    pub fn set_extern_handler(&mut self, handler: Option<faux_vm::ExternHandler>) {
        self.context.extern_handler = handler;
    }
    pub fn take_host_requests(&mut self) -> Vec<faux_vm::HostRequest> {
        std::mem::take(&mut self.host_requests)
    }
    pub fn runtime_ids(&self) -> &rt::RuntimeIds {
        &self.context.codec.ids
    }
    pub fn frame(&self) -> u64 {
        self.frame
    }
    /// 运行时区域数组的追加慢路径与重描述总次数（跨入口累计，不随帧回滚）。
    pub fn region_counts(&self) -> rt::RegionCounts {
        self.context.world.fast().region_counts()
    }
    /// 各托管区域入口用到的数组在会话计划中的重描述次数。
    pub fn hosted_array_describes(&self) -> Vec<(String, Vec<u64>)> {
        let Some(hosted) = &self.context.hosted else { return vec![] };
        let plan = hosted.plan.borrow();
        hosted.entries.iter().map(|entry| {
            let counts = entry.arrays.iter().map(|&arr| plan.array_describes(arr)).collect();
            (entry.lowering.target.clone(), counts)
        }).collect()
    }
    /// 所有托管区域入口中，某个宿主回调操作号累计被调用的次数。
    pub fn hosted_op_count(&self, operation: u32) -> u64 {
        let index = operation as usize;
        self.context
            .hosted
            .iter()
            .flat_map(|hosted| &hosted.entries)
            .map(|entry| entry.host_ops[index].get())
            .sum()
    }
    /// 底层运行时世界的可变引用（供测试构造快照恢复等边界场景）。
    pub fn native_world_mut(&mut self) -> &mut rt::Fast {
        self.context.world.fast_mut()
    }
    pub fn interpreter_calls(&self) -> Option<(&BTreeMap<String, u64>, &BTreeMap<String, u64>)> {
        self.context
            .value_vm
            .as_ref()
            .map(|vm| (&vm.calls, &self.context.exec_calls))
    }
    pub fn resource(&self, name: &str) -> Value {
        let context = &self.context;
        let place = rt::Place {
            root: rt::Root::Resource(context.codec.resource(name)),
            path: vec![],
        };
        let value = context.world.command(json!({"Read":place})).unwrap();
        context
            .codec
            .decode(&self.program.config.resources[name].0, &value)
    }
    pub fn entities(&self) -> BTreeMap<u64, Names<Value>> {
        self.context
            .entities
            .iter()
            .map(|(&entity, components)| {
                let components = components
                    .iter()
                    .map(|component| {
                        let id = self.context.codec.component(component);
                        let root = self
                            .context
                            .world
                            .command(
                                json!({"Component":[self.context.births.row(entity).unwrap(),id]}),
                            )
                            .unwrap();
                        let place = rt::Place { root, path: vec![] };
                        let value = self.context.world.command(json!({"Read":place})).unwrap();
                        (
                            component.clone(),
                            self.context
                                .codec
                                .decode(&self.program.config.components[component], &value),
                        )
                    })
                    .collect();
                (entity, components)
            })
            .collect()
    }
    pub fn task_count(&self) -> usize {
        self.queued.len()
    }
    fn invoke_hosted(&mut self, index: usize, segment: u64, meter: &mut [u64; 2], metered: bool)
        -> Result<(), ExecutionFault>
    {
        let context = &mut self.context;
        let mut call = context.hosted.as_ref().unwrap().frame(index);
        if let Some(layout) = call.entry.lowering.inputs.as_deref() {
            if let Some(columns) = &context.input_columns {
                call.inputs = Some(&columns[call.entry.input_column]);
            } else {
                call.prepare_inputs(context.frame_inputs.iter().filter(|event| layout == event.layout)
                    .map(|event| &event.value));
            }
        }
        let mut structure = SealedStructure {
            births: &context.births,
            entities: &mut context.entities,
            codec: &context.codec,
            extern_handler: context.extern_handler.as_ref(),
            host_requests: &mut context.host_requests,
            visible: &context.visible,
            emitted: &mut context.emitted,
        };
        call.invoke(context.world.fast_mut(), &mut structure, meter, metered)
            .map_err(|(kind, site)| ExecutionFault { kind, frame: self.frame, segment, site })
    }
    fn invoke(
        &mut self,
        mut launch: Launch,
        segment: u64,
        meter: &mut [u64; 2],
    ) -> Result<(), ExecutionFault> {
        self.context.segment = segment;
        if let Some(hosted) = &self.context.hosted
            && let Some(index) = hosted.root(&launch.target)
        {
            assert!(launch.resume.is_none() && launch.parents.is_empty() && launch.args.is_empty(), "区域入口须为同步段根");
            return self.invoke_hosted(index, segment, meter, launch.metered);
        }
        let mut parents = std::mem::take(&mut launch.parents);
        loop {
            let layer_token = 0u64;
            let mut activation = ptr::null();
            let mut site = 0;
            let mut result = 0;
            let mut args = launch
                .args
                .into_iter()
                .map(|arg| match arg {
                    SavedSlot::Value(value) => self.context.value(value),
                    SavedSlot::Place(place) => self.context.place(place),
                    _ => unreachable!("排队参数需要值或位置"),
                })
                .collect::<Vec<_>>();
            if self.context.schemas.contains_key(&launch.target) {
                let region = &self.program.regions[&launch.target];
                let params = &region.header.signature.params;
                if let Some(frame) = launch.resume {
                    assert_eq!(
                        frame.schema, self.context.schemas[&launch.target],
                        "续体的恢复格式不符"
                    );
                    if frame.layer {
                        activation = ptr::from_ref(&layer_token);
                    }
                    for slot in frame.window {
                        args.push(match slot {
                            SavedSlot::Value(value) => self.context.value(value),
                            SavedSlot::Place(place) => self.context.place(place),
                            _ => unreachable!("参数窗口需要值或位置"),
                        });
                    }
                    args.push(
                        region
                            .steps
                            .iter()
                            .position(|s| s.site == frame.point)
                            .unwrap() as u64,
                    );
                    self.context.resumed_locals = frame.locals;
                    for slot in frame.slots.into_values() {
                        args.push(match slot {
                            SavedSlot::Empty => u64::MAX,
                            SavedSlot::Value(value) => self.context.value(value),
                            SavedSlot::Place(place) => self.context.place(place),
                            SavedSlot::Query(query) => {
                                self.context.queries.push(query);
                                self.context.queries.len() as u64 - 1
                            }
                            SavedSlot::Array(place, offset) => {
                                self.context.arrays.push((place, offset));
                                self.context.arrays.len() as u64 - 1
                            }
                            SavedSlot::Inputs(values, offset) => {
                                self.context.inputs.push((values, offset));
                                self.context.inputs.len() as u64 - 1
                            }
                            SavedSlot::Frozen(site, offset) => {
                                let pc = region
                                    .steps
                                    .iter()
                                    .position(|step| step.site == site)
                                    .unwrap();
                                self.context.frozen.push(offset);
                                ((pc as u64) << 32) | (self.context.frozen.len() as u64 - 1)
                            }
                        });
                    }
                } else {
                    args.push(0);
                    for key in saved_slots(region).keys() {
                        let index = params.iter().position(|(id, _)| id == key);
                        args.push(index.map_or(u64::MAX, |index| args[index]));
                    }
                }
            }
            let context = ptr::from_mut(&mut self.context).cast();
            let status = if let Some(&index) = self
                .interpreted
                .get(&launch.target)
                .or_else(|| self.checked.get(&launch.target))
            {
                self.interpreted_segments += 1;
                match (interpreted::Interpreter {
                    context: &mut self.context,
                    program: self.program,
                    image: self.image,
                    entries: &self.entries,
                    checked: &self.checked,
                    frame: self.frame,
                })
                .interpret(
                    index,
                    &args,
                    segment,
                    meter,
                    launch.metered,
                    activation,
                )? {
                    Some(value) => {
                        result = value;
                        0
                    }
                    None => 10,
                }
            } else {
                unsafe {
                    self.entries.invoke(
                        &launch.target,
                        self.image.symbols[&launch.target],
                        context,
                        meter.as_mut_ptr(),
                        &mut site,
                        &mut result,
                        args.as_ptr(),
                        activation,
                        launch.metered,
                    )
                }
            };
            let kind = match status {
                0 => {
                    let Some(mut parent) = parents.pop_front() else {
                        return Ok(());
                    };
                    let frame = parent.resume.as_mut().unwrap();
                    let destination = frame.destination.take().unwrap();
                    let layout = &self.program.regions[&launch.target].header.signature.result;
                    frame.slots.insert(
                        destination,
                        SavedSlot::Value(self.context.raw(layout, result)),
                    );
                    if !activation.is_null() {
                        frame.locals.extend(
                            self.context
                                .locals
                                .remove(&(activation as usize))
                                .unwrap_or_default(),
                        );
                    }
                    launch = parent;
                    continue;
                }
                10 => {
                    self.context
                        .suspended
                        .as_mut()
                        .unwrap()
                        .parents
                        .append(&mut parents);
                    return Ok(());
                }
                11 => return Err(self.context.table_fault.take().unwrap()),
                1 => Fault::Overflow,
                2 => Fault::DivideZero,
                3 => Fault::Abandoned,
                4 => Fault::FuelExhausted,
                5 => Fault::InvalidLocation,
                6 => Fault::AlreadyInstalled,
                7 => Fault::OverlappingInout,
                9 => Fault::Todo,
                super::HOST_ERROR => Fault::HostError,
                super::STACK_INDEX_BOUNDS => Fault::OutOfBounds,
                super::MISSING_KEY => Fault::MissingKey,
                _ => unreachable!("原生退出状态未知"),
            };
            return Err(ExecutionFault {
                kind,
                frame: self.frame,
                segment,
                site: self.image.sites[site as usize].clone(),
            });
        }
    }
    pub fn step(
        &mut self,
        systems: &[String],
        inputs: Vec<Event>,
        budget: u64,
        fuel: u64,
    ) -> Result<(), ExecutionFault> {
        self.step_inputs(systems, Cow::Owned(inputs), None, budget, fuel)
    }
    /// 本帧提交后，视图仍可读取输入。已有长寿命事件表的宿主可直接借出切片。
    pub fn step_borrowed(
        &mut self,
        systems: &[String],
        inputs: &'a [Event],
        budget: u64,
        fuel: u64,
    ) -> Result<(), ExecutionFault> {
        self.step_inputs(systems, Cow::Borrowed(inputs), None, budget, fuel)
    }
    /// 不收发事件的同步区域只经结构接口改实体和发送宿主请求，也不会排队或挂起。
    /// 先核对整帧入口，再开始事务；只要有一个普通段，就仍由调度器按原序推进整帧。
    fn advance(&mut self, systems: &[String], budget: u64, fuel: u64) -> Result<(), ExecutionFault> {
        let Some(hosted) = &self.context.hosted else {
            return self.attempt(systems, budget, fuel, true);
        };
        if hosted.events || !self.queued.is_empty() || !self.context.schedules.is_empty() {
            return self.attempt(systems, budget, fuel, true);
        }
        if self.sync_roots.len() != systems.len() || self.sync_roots.iter().zip(systems)
            .any(|(&index, target)| hosted.entries[index].lowering.target != *target)
        {
            self.sync_roots.clear();
            for target in systems {
                let Some(index) = hosted.root(target) else {
                    return self.attempt(systems, budget, fuel, true);
                };
                assert!(hosted.entries[index].lowering.params.is_empty(), "根入口需要参数");
                self.sync_roots.push(index);
            }
        }
        let mut meter = [budget, fuel];
        let entities = self.context.entities.clone();
        self.context.world.begin();
        self.context.frame = self.frame;
        for segment in 0..self.sync_roots.len() {
            self.context.segment = segment as u64;
            if let Err(fault) = self.invoke_hosted(self.sync_roots[segment], segment as u64, &mut meter, false) {
                self.context.world.finish(true);
                self.context.entities = entities;
                self.context.host_requests.clear();
                return Err(fault);
            }
        }
        self.context.world.finish(false);
        self.events.clear();
        self.published.clear();
        self.overlay.clear();
        self.host_requests.clear();
        std::mem::swap(&mut self.host_requests, &mut self.context.host_requests);
        self.frame += 1;
        self.last_segments = systems.len() as u64;
        Ok(())
    }
    pub fn root(&mut self, target: &str, budget: u64, fuel: u64) -> Result<(), ExecutionFault> {
        // 独立调用没有帧输入。无论成功或失败，都给视图保留最近提交的原值和预解码字列。
        let inputs = std::mem::take(&mut self.context.frame_inputs);
        let columns = self.context.input_columns.take();
        let result = self.attempt(&[target.into()], budget, fuel, false);
        self.context.frame_inputs = inputs;
        self.context.input_columns = columns;
        result
    }
    pub fn views(&mut self, targets: &[String], budget: u64, fuel: u64) -> Vec<ExecutionFault> {
        if targets.is_empty() {
            return vec![];
        }
        self.frame -= 1;
        self.context.frame = self.frame;
        let mut failures = vec![];
        for (offset, target) in targets.iter().enumerate() {
            self.context.world.begin();
            self.context.visible = self.events.clone();
            let serial = self.context.local_serial;
            let result = self.invoke(
                Launch::root(target),
                self.last_segments + offset as u64,
                &mut [budget, fuel],
            );
            self.context.world.finish(true);
            self.context.local_serial = serial;
            match result {
                Ok(()) => {
                    self.overlay.append(&mut self.context.overlay);
                    self.output.append(&mut self.context.output);
                    self.host_requests.append(&mut self.context.host_requests);
                }
                Err(failure) => failures.push(failure),
            }
            self.context.reset();
        }
        self.frame += 1;
        failures
    }
    fn attempt(
        &mut self,
        systems: &[String],
        budget: u64,
        fuel: u64,
        advance: bool,
    ) -> Result<(), ExecutionFault> {
        for name in systems {
            assert!(
                self.program.regions[name]
                    .header
                    .signature
                    .params
                    .is_empty(),
                "根入口需要参数"
            );
        }
        let mut meter = [budget, fuel];
        let mut roots = VecDeque::new();
        let timers = self.context.schedules.clone();
        let entities = self.context.entities.clone();
        let serial = self.context.local_serial;
        let mut queue = VecDeque::from(if advance { self.queued.clone() } else { vec![] });
        let mut published: Vec<(u64, Event)> = vec![];
        let mut sleeping = vec![];
        let mut output = vec![];
        let mut log = vec![];
        let mut host_requests = vec![];
        self.context.world.begin();
        self.context.frame = self.frame;
        if advance {
            self.context.schedules.retain(|(due, launch)| {
                if *due <= self.frame {
                    roots.push_back(launch.clone());
                    false
                } else {
                    true
                }
            });
        }
        roots.extend(systems.iter().map(|target| Launch::root(target)));
        let mut segment = 0;
        while let Some(launch) = roots
            .pop_front()
            .or_else(|| if advance { queue.pop_front() } else { None })
        {
            if advance {
                self.context.visible = self
                    .published
                    .iter()
                    .filter(|(index, _)| *index >= segment)
                    .chain(&published)
                    .map(|(_, event)| event.clone())
                    .collect();
            }
            if let Err(fault) = self.invoke(launch, segment, &mut meter) {
                self.context.world.finish(true);
                self.context.schedules = timers;
                self.context.entities = entities;
                self.context.local_serial = serial;
                self.context.reset();
                return Err(fault);
            }
            queue.extend(std::mem::take(&mut self.context.started));
            sleeping.extend(self.context.suspended.take());
            published.extend(
                std::mem::take(&mut self.context.emitted)
                    .into_iter()
                    .map(|event| (segment, event)),
            );
            output.append(&mut self.context.output);
            log.append(&mut self.context.log);
            host_requests.append(&mut self.context.host_requests);
            self.context.reset();
            segment += 1;
        }
        if advance {
            self.last_segments = segment;
            self.events = published.iter().map(|(_, event)| event.clone()).collect();
            self.overlay.clear();
            self.host_requests.clear();
            self.published = published;
            self.queued = sleeping;
        } else {
            self.events
                .extend(published.into_iter().map(|(_, event)| event));
            self.queued.extend(queue);
            self.queued.extend(sleeping);
        }
        self.output.extend(output);
        self.log.extend(log);
        self.host_requests.extend(host_requests);
        self.context.world.finish(false);
        self.frame += u64::from(advance);
        Ok(())
    }
}
