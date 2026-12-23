use super::*;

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
            Self::Text => out[0] = texts.intern(value.as_str().unwrap().into()),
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
