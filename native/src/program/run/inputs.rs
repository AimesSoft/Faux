use super::*;

/// 宿主在解码输入时构造。保留原值供普通段和续体使用；同步区域按布局共用只读字表。
/// 编号和静态文本取决于程序与镜像，不保存任何指向世界或执行栈的地址。
pub struct PreparedInputs<'a> {
    program: &'a Program,
    image: &'a Image,
    events: &'a [Event],
    columns: Rc<[InputColumn]>,
}

pub(super) struct InputColumn {
    pub words: Vec<u64>,
    pub count: usize,
    pub texts: Vec<String>,
}

impl<'a, E: Entries> Session<'a, E> {
    pub fn prepare_inputs(&self, events: &'a [Event]) -> PreparedInputs<'a> {
        let columns = self.context.hosted.iter().flat_map(|hosted| {
            hosted.input_sources.iter().map(|&index| {
                let mut call = hosted.frame(index);
                let layout = call.entry.lowering.inputs.as_ref().unwrap();
                call.prepare_inputs(events.iter().filter(|event| event.layout == *layout).map(|event| &event.value));
                let scratch = call.scratch.as_deref_mut().unwrap();
                InputColumn {
                    words: std::mem::take(&mut scratch.input_words),
                    count: scratch.input_count,
                    texts: std::mem::take(&mut scratch.dynamic_texts),
                }
            })
        }).collect();
        PreparedInputs { program: self.program, image: self.image, events, columns }
    }

    /// 同一组制品可建多个会话，事件表只需解码一次。换版后按新布局读取原事件。
    pub fn step_prepared(&mut self, systems: &[String], inputs: &PreparedInputs<'a>, budget: u64, fuel: u64)
        -> Result<(), ExecutionFault>
    {
        if !ptr::eq(self.program, inputs.program) || !ptr::eq(self.image, inputs.image) {
            return self.step_borrowed(systems, inputs.events, budget, fuel);
        }
        self.step_inputs(systems, Cow::Borrowed(inputs.events), Some(inputs.columns.clone()), budget, fuel)
    }

    pub(super) fn step_inputs(&mut self, systems: &[String], events: Cow<'a, [Event]>, columns: Option<Rc<[InputColumn]>>,
        budget: u64, fuel: u64) -> Result<(), ExecutionFault>
    {
        // 视图和单独调用的根能继续读取最近一次提交的输入。失败时原值和字列必须一起恢复。
        let old_events = std::mem::replace(&mut self.context.frame_inputs, events);
        let old_columns = std::mem::replace(&mut self.context.input_columns, columns);
        let result = self.advance(systems, budget, fuel);
        if result.is_err() {
            self.context.frame_inputs = old_events;
            self.context.input_columns = old_columns;
        }
        result
    }
}

/// 只在链接时查布局、分支编号和字段偏移。输入的对象顺序不一定是记录声明序。
pub(super) enum InputPlan {
    Record(Vec<(String, usize, InputPlan)>),
    Sum(Names<(u32, InputPlan)>),
    Registry,
    Bool,
    Text,
    Integer(u8, bool),
    Word,
    // 只推进游标、不取值时允许没有定长表示的事件。
    Skip,
}

impl InputPlan {
    pub(super) fn link(codec: &Codec<'_, &rt::RuntimeIds>, layout: &str) -> Self {
        match &codec.layouts[layout] {
            Layout::Record(fields) => {
                let mut offset = 0;
                Self::Record(fields.iter().map(|(name, ty)| {
                    let field = (name.clone(), offset, Self::link(codec, ty));
                    offset += codec.words(ty);
                    field
                }).collect())
            }
            Layout::Sum(cases) => Self::Sum(cases.iter().map(|(name, ty)| {
                (name.clone(), (codec.variant(name), Self::link(codec, ty)))
            }).collect()),
            Layout::RegistryId(_) => Self::Registry,
            Layout::Bool => Self::Bool,
            Layout::Text => Self::Text,
            layout if scalar(layout) => match Number::of(layout) {
                Some(Number::Integer { bits, signed, .. }) => Self::Integer(bits, signed),
                _ => Self::Word,
            },
            _ => Self::Skip,
        }
    }

    /// 目标已清零，和型只写活动载荷。子布局只写自己的字宽，余下的字留给后续字段。
    pub(super) fn encode(&self, value: &Value, out: &mut [u64], ids: &rt::RuntimeIds, texts: &mut TextPool<'_>) {
        match self {
            Self::Record(fields) => {
                for (key, offset, plan) in fields {
                    plan.encode(&value[key], &mut out[*offset..], ids, texts);
                }
            }
            Self::Sum(cases) => {
                let (tag, item) = value.as_object().unwrap().iter().next().unwrap();
                let (id, arm) = &cases[tag];
                out[0] = u64::from(*id);
                arm.encode(item, &mut out[1..], ids, texts);
            }
            Self::Registry => out[0] = ids.entries.resolve(value.as_str().unwrap()).unwrap().into(),
            Self::Bool => out[0] = value.as_bool().unwrap().into(),
            Self::Text => out[0] = texts.intern(value.as_str().unwrap()),
            Self::Integer(..) | Self::Word => {
                let raw = value.as_u64().unwrap_or_else(|| value.as_i64().unwrap() as u64);
                out[0] = match self {
                    Self::Integer(bits, signed) => canonical_word(*bits, *signed, raw),
                    _ => raw,
                };
            }
            Self::Skip => {}
        }
    }
}
