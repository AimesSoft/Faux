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
use faux_pipeline::{
    Loaded,
    release::{Change, Release, decode_document},
};
#[cfg(not(feature = "gpu"))]
use faux_vm::Failure;
use faux_vm::{Budget, Code, Passes, save::SaveMeta};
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
        let mut names = BTreeSet::new();
        for entry in fs::read_dir(dir).map_err(|e| e.to_string())? {
            let path = entry.map_err(|e| e.to_string())?.path();
            if path.extension().is_some_and(|ext| ext == "change" || ext == "json")
                && let Some(name) = path.file_stem().and_then(|s| s.to_str())
                && !self.mods.join(format!("{name}.json")).exists()
                && !self.mods.join(format!("{name}.change")).exists()
            {
                names.insert(name.to_owned());
            }
        }
        Ok(names.into_iter().collect())
    }

    fn extension(&self, name: &str) -> Result<PathBuf, String> {
        if name.is_empty() || name.contains(['/', '\\', '\0']) {
            return Err("模组名不合法".into());
        }
        for dir in [&self.mods, &self.data.join("Mods")] {
            for suffix in ["change", "json"] {
                let path = dir.join(format!("{name}.{suffix}"));
                match path.symlink_metadata() {
                    Ok(meta) if meta.is_file() => return Ok(path),
                    Ok(_) => return Err("模组不是普通文件".into()),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
                    Err(e) => return Err(format!("读取模组 {name}：{e}")),
                }
            }
        }
        Err(format!("找不到模组 {name}"))
    }

    fn artifacts(&self, base: &Release, enabled: &[String]) -> Result<Vec<Artifact>, String> {
        let mut changes = Vec::new();
        let mut legacy = Vec::new();
        for (index, name) in enabled.iter().enumerate() {
            let path = self.extension(name)?;
            let bytes = fs::read(&path).map_err(|e| format!("读取模组 {name}：{e}"))?;
            if path.extension().is_some_and(|ext| ext == "change") {
                let change: Change =
                    decode_document(&bytes).map_err(|e| format!("解析模组 {name}：{e}"))?;
                // 这里的选择器按包名启停，每个文件须对应一个新增模块。
                if !matches!(change.edits().as_array().map(Vec::as_slice),
                    Some([edit]) if edit.get("module").is_some())
                {
                    return Err(format!("模组 {name} 需要一份新增模块的变更"));
                }
                changes.push(change);
            } else {
                let module: Artifact =
                    decode_document(&bytes).map_err(|e| format!("解析模组 {name}：{e}"))?;
                legacy.push((index, module));
            }
        }
        let current = if changes.is_empty() {
            base.clone()
        } else {
            base.derive_batch(&changes)?
        };
        let mut modules = current.modules().to_vec();
        let count = base.modules().len();
        if modules.len() != count + changes.len() {
            return Err("模组数量与装载请求不符".into());
        }
        // 旧制品没有语法图，按原请求的位置交给同一个装载器复核。
        for (index, module) in legacy {
            modules.insert(count + index, module);
        }
        for (name, module) in enabled.iter().zip(&modules[count..]) {
            if module.pkg != *name {
                return Err(format!("模组文件名与包名不符：{name}"));
            }
        }
        Ok(modules)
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
    let full = command.layout.replace("::", ".");
    assert_eq!(game.command(&json!({"type":full,"value":{"Save":["a"]}})).unwrap(), command);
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
        let release = Release::decode(BASE)?;
        let artifacts = paths.artifacts(&release, enabled)?;
        let hosts = release.hosts();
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
        let layout = self.module.loaded.input_layout(name)?.ok_or("未知命令类型")?;
        let Some(Layout::Sum(cases)) = layouts.get(layout) else {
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
        let mut snapshot = self.session.snapshot();
        let mut state = loaded.dump_world(
            |id| snapshot.resources.remove(id).ok_or_else(|| format!("资源 {id} 缺失")),
            snapshot.entities,
            &snapshot.events,
        )?;
        state["frame"] = json!(self.session.frame());
        state["fault"] = json!(self.fault.as_ref().map(|f| self.describe(f)));
        state["viewErrors"] = self.view_errors.iter().map(|f| self.describe(f)).collect();
        state["registries"] = Value::Object(loaded.dump_registries()?);
        state["log"] = json!(self.session.log);
        state["overlay"] = Value::Array(self.reports()?);
        Ok(state)
    }
}
