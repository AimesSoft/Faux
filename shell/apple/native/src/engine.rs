use crate::content::{self, BUDGET, FUEL};
use faux::core::Artifact;
use faux_exec::reference::FrameMeter;
#[cfg(not(feature = "gpu"))]
use faux_exec::{
    abi::Layout,
    model::Fault,
    reference::{Event, ExecutionFault},
};
use faux_native::{
    aot::AotSession,
    bundle::StaticBundle,
    program::{
        Image, native_regions,
        run::{Library, MixedTable},
    },
};
use faux_pipeline::Loaded;
#[cfg(not(feature = "gpu"))]
use faux_vm::Failure;
use faux_vm::{Budget, Code, Passes, save::SaveMeta};
#[cfg(not(feature = "gpu"))]
use serde_json::Map;
use serde_json::{Value, json};
use std::{collections::BTreeSet, fs, path::PathBuf, rc::Rc, time::Instant};

const BASE: &str = include_str!(concat!(env!("FAUX_STATIC"), "/base.release"));
const BUNDLE: &[u8] = include_bytes!(concat!(env!("FAUX_STATIC"), "/bundle.json"));
pub const SETUP: &str = include_str!(concat!(env!("FAUX_STATIC"), "/setup"));
#[cfg(not(feature = "gpu"))]
pub const PAUSE: &str = "stream.session::pause";
#[cfg(not(feature = "gpu"))]
pub const RESUME: &str = "stream.session::resume";

pub struct Paths {
    pub mods: PathBuf,
    pub data: PathBuf,
    pub cache: PathBuf,
}

impl Paths {
    #[cfg(not(feature = "gpu"))]
    pub fn extra_mods(&self) -> Result<Vec<String>, String> {
        let dir = self.data.join("Mods");
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let mut names = vec![];
        for entry in fs::read_dir(dir).map_err(|e| e.to_string())? {
            let path = entry.map_err(|e| e.to_string())?.path();
            if path.extension().is_some_and(|ext| ext == "json")
                && let Some(name) = path.file_stem().and_then(|s| s.to_str())
                && !self.mods.join(format!("{name}.json")).exists()
            {
                names.push(name.to_owned());
            }
        }
        names.sort();
        Ok(names)
    }

    fn artifact(&self, name: &str) -> Result<Artifact, String> {
        if name.is_empty() || name.contains(['/', '\\', '\0']) {
            return Err("模组名不合法".into());
        }
        let file = format!("{name}.json");
        let path = self.mods.join(&file);
        let path = if path.exists() {
            path
        } else {
            self.data.join("Mods").join(file)
        };
        if path.is_symlink() {
            return Err("模组不是普通文件".into());
        }
        let bytes = fs::read(path).map_err(|e| format!("读取模组 {name}：{e}"))?;
        let module: Artifact =
            serde_json::from_slice(&bytes).map_err(|e| format!("解析模组 {name}：{e}"))?;
        if module.pkg != name {
            return Err(format!("模组文件名与包名不符：{name}"));
        }
        Ok(module)
    }
}

pub fn meter() -> FrameMeter {
    FrameMeter {
        budget: BUDGET,
        fuel: FUEL,
    }
}

#[cfg(all(test, not(feature = "gpu")))]
#[test]
fn only_internal_calls_can_pass_a_save_ticket() {
    let out = std::path::Path::new(env!("FAUX_STATIC")).parent().unwrap();
    let paths = Paths {
        mods: out.join("Mods"),
        data: out.join("ticket-test"),
        cache: out.join("ticket-test/Cache"),
    };
    let module = Module::load(&paths, &["redirect".into()]).unwrap();
    let mut session = module.code.mixed_session();
    let entry = session.link("stream.commands::write_save").unwrap();
    let mut ledger = meter();
    let mut frame = session.begin(0, vec![], &mut ledger).unwrap();
    assert!(
        frame
            .enter_values(&entry, &[json!("a"), json!("a")], None)
            .is_err()
    );

    let mut game = module.start().unwrap();
    let command = game
        .command(&json!({"type":"Command","value":{"Save":["a"]}}))
        .unwrap();
    assert!(game.advance(vec![command]).unwrap().is_some());
    assert_eq!(
        game.session.log,
        ["第 0 帧：拒绝存档。票是发给「a」的，请求写的是「other」"]
    );
}

pub struct Module {
    pub loaded: Loaded,
    pub image: Image,
    code: Code,
    pub metrics: Value,
}

impl Module {
    pub fn load(paths: &Paths, enabled: &[String]) -> Result<Self, String> {
        let start = Instant::now();
        let release = faux_pipeline::release::Release::decode(BASE)?;
        let mut artifacts = release.modules().to_vec();
        let hosts = artifacts.len();
        for name in enabled {
            artifacts.push(paths.artifact(name)?);
        }
        let bundle: StaticBundle = serde_json::from_slice(BUNDLE).map_err(|e| e.to_string())?;
        #[cfg(feature = "gpu")]
        let options = faux_wgpu::tier2::wgpu_load_options();
        #[cfg(not(feature = "gpu"))]
        let options = Default::default();
        let (mut loaded, domains) = content::load(artifacts, hosts, options)?;
        let select = Instant::now();
        let image = bundle.publish(&mut loaded, &domains)?;
        let plan = loaded.backend_plan().unwrap();
        let native = native_regions(plan);
        let interpreted: BTreeSet<_> = loaded.program.regions.keys()
            .filter(|name| !native.contains(*name))
            .map(String::as_str)
            .collect();
        if enabled.is_empty() && !interpreted.is_empty() {
            return Err(format!("基础包缺少原生入口 {interpreted:?}"));
        }
        let prepare = Instant::now();
        let (mut code, report, hit, bytecode_ms) = if interpreted.is_empty() {
            let metadata = faux_vm::prepare_entries(&loaded.program, &native)?;
            (metadata, faux_vm::Report::default(), false, 0.0)
        } else {
            let (code, report, hit) = faux_vm::compile_cached_beside(
                &loaded.program,
                Passes::ALL,
                Budget::default(),
                &native,
                &paths.cache,
            )?;
            (code, report, hit, prepare.elapsed().as_secs_f64() * 1000.0)
        };
        code.set_base_ids(image.base_ids().ok_or("缺少本体编号")?.clone());
        let entries = code.bytecode_entries().map(|(name, _)| name).collect::<BTreeSet<_>>();
        if entries != interpreted {
            return Err("字节码入口与静态选版结果不一致".into());
        }
        let metrics = json!({
            "decode_link_ms": (select - start).as_secs_f64() * 1000.0,
            "select_ms": (prepare - select).as_secs_f64() * 1000.0,
            "prepare_ms": prepare.elapsed().as_secs_f64() * 1000.0,
            "bytecode_ms": bytecode_ms,
            "cache_hit": hit, "optimized": report.optimized, "kept": report.kept,
            "native": native, "hosted": image.hosted_entries(), "interpreted": interpreted,
        });
        Ok(Self {
            loaded,
            image,
            code,
            metrics,
        })
    }

    pub fn linked(&self, trace: bool) -> Result<AotSession<'_>, String> {
        let resolve = if trace {
            crate::symbols::trace
        } else {
            crate::symbols::resolve
        };
        // 安全性：地址表、清单和位点来自同一次打包，模组只参与前提核对，不提供地址。
        let table = MixedTable {
            program: &self.loaded.program,
            image: &self.image,
            library: Rc::new(unsafe { Library::linked(resolve) }),
            sites: self.image.sites.clone().into(),
        };
        let mixed = unsafe { table.session(&self.code, self.loaded.backend_plan().unwrap()) }?;
        let mut session = AotSession::from_mixed(mixed);
        session.set_save_meta(SaveMeta {
            mods: self.loaded.mods(),
            unit_enums: self.loaded.unit_enums(),
        });
        Ok(session)
    }
}

#[cfg(not(feature = "gpu"))]
impl Module {
    pub fn start(&self) -> Result<Game<'_>, String> {
        self.session(false)
    }

    pub fn session(&self, trace: bool) -> Result<Game<'_>, String> {
        let mut session = self.linked(trace)?;
        session
            .root(SETUP, meter())?
            .map_err(|e| format!("开局故障：{e:?}"))?;
        Ok(Game {
            module: self,
            codec: faux_vm::extern_json::JsonExtern::new(
                &self.loaded.program,
                session.runtime_ids(),
            ),
            session,
            fault: None,
            retry_inputs: vec![],
            after_step: None,
            view_errors: vec![],
        })
    }
}

#[cfg(not(feature = "gpu"))]
enum AfterStep {
    Save(Event),
    Resume,
}

#[cfg(not(feature = "gpu"))]
pub struct Game<'a> {
    pub module: &'a Module,
    pub session: AotSession<'a>,
    codec: faux_vm::extern_json::JsonExtern,
    pub fault: Option<Failure>,
    retry_inputs: Vec<Event>,
    after_step: Option<AfterStep>,
    pub view_errors: Vec<Failure>,
}

#[cfg(not(feature = "gpu"))]
impl Game<'_> {
    pub fn call(&mut self, name: &str) -> Result<(), String> {
        self.session
            .invoke(name, &[], meter())?
            .map_err(|e| format!("{name} 调用故障：{e:?}"))?
            .ok_or_else(|| format!("{name} 意外挂起"))?;
        Ok(())
    }

    pub fn advance(&mut self, inputs: Vec<Event>) -> Result<Option<u64>, String> {
        let loaded = &self.module.loaded;
        match self
            .session
            .step(loaded.systems(), inputs.clone(), meter())?
        {
            Ok(segments) => {
                self.fault = None;
                self.view_errors = self.session.present(loaded.views(), &inputs, meter)?;
                Ok(Some(segments))
            }
            Err(failure) => {
                self.fault = Some(failure);
                self.retry_inputs = inputs;
                Ok(None)
            }
        }
    }

    pub fn retry(&mut self) -> Result<(), String> {
        if self.fault.is_some() {
            let inputs = std::mem::take(&mut self.retry_inputs);
            self.continue_steps(inputs)?;
        }
        Ok(())
    }

    pub fn save(&mut self, slot: &str) -> Result<(), String> {
        let request = self.command(&json!({"type":"Command","value":{"Save":[slot]}}))?;
        self.call(PAUSE)?;
        self.after_step = Some(AfterStep::Save(request));
        self.continue_steps(vec![])
    }

    // 只有当前帧提交后才消费后续动作。故障重试从失败的那一步继续。
    fn continue_steps(&mut self, mut inputs: Vec<Event>) -> Result<(), String> {
        loop {
            match self.advance(inputs) {
                Ok(None) => return Ok(()),
                Err(error) => {
                    if self.after_step.take().is_some() {
                        self.call(RESUME)?;
                    }
                    return Err(error);
                }
                Ok(Some(_)) => (),
            }
            match self.after_step.take() {
                None => return Ok(()),
                Some(AfterStep::Resume) => return self.call(RESUME),
                Some(AfterStep::Save(request)) => {
                    if self.session.task_count() != 0 {
                        self.call(RESUME)?;
                        return Err("仍有任务未排空".into());
                    }
                    self.after_step = Some(AfterStep::Resume);
                    inputs = vec![request];
                }
            }
        }
    }

    pub fn command(&self, input: &Value) -> Result<Event, String> {
        let name = input["type"].as_str().ok_or("输入缺少类型")?;
        let layouts = &self.module.loaded.program.config.layouts;
        let mut matching = layouts
            .keys()
            .filter(|id| id.as_str() == name || id.rsplit("::").next() == Some(name));
        let layout = matching.next().ok_or("未知命令类型")?;
        if matching.next().is_some() {
            return Err("命令类型不唯一，请限定模块".into());
        }
        let Layout::Sum(cases) = &layouts[layout] else {
            return Err("命令布局不符".into());
        };
        let object = input["value"].as_object().ok_or("命令缺少值")?;
        if object.len() != 1 {
            return Err("输入不是一条命令".into());
        }
        let (tag, args) = object.iter().next().unwrap();
        let args = args.as_array().ok_or("命令参数不是数组")?;
        let ty = cases.get(tag).ok_or("未知命令")?;
        let payload = match &layouts[ty] {
            Layout::Record(fields) if fields.len() == args.len() => {
                Value::Object(fields.keys().cloned().zip(args.iter().cloned()).collect())
            }
            _ if args.len() == 1 => args[0].clone(),
            _ => return Err("命令参数个数不符".into()),
        };
        if !faux_exec::check::fits(&payload, ty, layouts) {
            return Err("命令参数类型不符".into());
        }
        Ok(Event {
            layout: layout.into(),
            value: json!({tag:payload}),
        })
    }

    fn describe(&self, failure: &Failure) -> Value {
        let info = self.module.loaded.resolve_fault_info(&ExecutionFault {
            kind: failure.kind,
            frame: failure.frame,
            segment: failure.segment,
            site: failure.site.clone(),
        });
        let message = match failure.kind {
            Fault::DivideZero => "整数除以零",
            Fault::FuelExhausted => "模组燃料耗尽",
            Fault::Abandoned => "帧预算耗尽",
            _ => &info.kind,
        };
        json!({"frame":info.frame, "module":info.module, "function":info.function, "kind":info.kind,
            "message":message, "file":info.file, "line":info.line, "col":info.col})
    }

    pub fn reports(&self) -> Result<Vec<Value>, String> {
        let mut output: Vec<_> = self
            .session
            .overlay
            .iter()
            .map(faux_vm::Overlay::value)
            .collect();
        for request in &self.session.host_requests {
            output.push(json!(self.codec.request(request)?));
        }
        Ok(output)
    }

    pub fn snapshot(&self) -> Result<Value, String> {
        let loaded = &self.module.loaded;
        let snapshot = self.session.snapshot();
        let short = |name: &str| name.rsplit("::").next().unwrap().to_owned();
        let fields = |values: &std::collections::BTreeMap<String, Value>| {
            values
                .iter()
                .map(|(name, value)| Ok((short(name), loaded.dump_value(name, value)?)))
                .collect::<Result<Map<_, _>, String>>()
        };
        let mut entities = vec![];
        for (id, components) in &snapshot.entities {
            let mut entity = fields(components)?;
            entity.insert("id".into(), json!(id));
            entities.push(entity);
        }
        let mut events = vec![];
        for event in snapshot.events {
            events.push(json!({"type":short(&event.layout), "data":loaded.dump_value(&event.layout, &event.value)?}));
        }
        Ok(json!({
            "frame":self.session.frame(), "fault":self.fault.as_ref().map(|f| self.describe(f)),
            "viewErrors":self.view_errors.iter().map(|f| self.describe(f)).collect::<Vec<_>>(),
            "resources":fields(&snapshot.resources)?, "registries":loaded.dump_registries()?,
            "entities":entities, "events":events, "log":self.session.log, "overlay":self.reports()?,
        }))
    }
}
