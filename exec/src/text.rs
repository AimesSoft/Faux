use crate::{abi::Names, ir::*};
use serde_json::Value;
use std::{
    fmt::{self, Display, Write},
    str::FromStr,
};

impl FromStr for Program {
    type Err = String;
    fn from_str(text: &str) -> Result<Self, String> {
        let mut lines = text.lines().enumerate().filter_map(|(index, line)| {
            let line = line.trim();
            (!line.is_empty() && !line.starts_with('#')).then_some((index + 1, line))
        });
        let (_, config) = lines.next().ok_or("缺会话头")?;
        let config =
            serde_json::from_str(config).map_err(|err| format!("会话头格式错误：{err}"))?;
        let mut regions = Names::new();
        let mut current = None;
        for (number, line) in lines {
            if let Some(header) = line.strip_prefix("region ") {
                let (name, data) = header.split_once(' ').ok_or("区域缺签名")?;
                let header = serde_json::from_str(data)
                    .map_err(|err| format!("第 {number} 行区域头错误：{err}"))?;
                if regions
                    .insert(
                        name.to_owned(),
                        Region {
                            header,
                            steps: vec![],
                        },
                    )
                    .is_some()
                {
                    return Err(format!("区域重复：{name}"));
                }
                current = Some(name.to_owned());
                continue;
            }
            let mut parts = line.splitn(3, ' ');
            let site = parts.next().unwrap().parse()?;
            let failure = match parts.next() {
                Some("!") => true,
                Some("-") => false,
                _ => return Err(format!("第 {number} 行缺出口")),
            };
            let raw = parts.next().ok_or("缺操作")?;
            let value = if let Some((name, args)) = raw.split_once(' ') {
                serde_json::json!({name:serde_json::from_str::<Value>(args).map_err(|err|format!("第 {number} 行操作数错误：{err}"))?})
            } else {
                Value::String(raw.into())
            };
            let op = serde_json::from_value(value)
                .map_err(|err| format!("第 {number} 行操作错误：{err}"))?;
            regions
                .get_mut(current.as_ref().ok_or("操作不在区域内")?)
                .unwrap()
                .steps
                .push(Step { site, failure, op });
        }
        Ok(Self { config, regions })
    }
}
impl Display for Program {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(out, "{}", serde_json::to_string(&self.config).unwrap())?;
        for (name, region) in &self.regions {
            writeln!(
                out,
                "region {name} {}",
                serde_json::to_string(&region.header).unwrap()
            )?;
            for step in &region.steps {
                write!(
                    out,
                    "{} {} ",
                    step.site,
                    if step.failure { "!" } else { "-" }
                )?;
                match serde_json::to_value(&step.op).unwrap() {
                    Value::Object(map) => {
                        let (key, args) = map.into_iter().next().unwrap();
                        writeln!(out, "{key} {args}")?
                    }
                    Value::String(key) => {
                        out.write_str(&key)?;
                        out.write_char('\n')?
                    }
                    _ => unreachable!(),
                }
            }
        }
        Ok(())
    }
}
