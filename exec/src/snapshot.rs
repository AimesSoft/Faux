use crate::abi::{Id, Names};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// 快照里的世界值转储：资源与实体组件的值，加出生号发号器。
///
/// 只转储值，不记安装序号、见证和计量账本。快速 VM 的存档格式里有这些内部编号，
/// 但按设计 2.2「快照读整个世界」，裁判只需要值与定时器出箱；对照测试按值比较。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WorldDump {
    pub frame: u64,
    pub born: u64,
    pub resources: Names<Value>,
    pub entities: BTreeMap<u64, Names<Value>>,
}

/// 快照里的一条定时动作：到期帧、目标区域、值实参和计量归属。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TimerDump {
    pub due: u64,
    pub target: Id,
    pub args: Names<Value>,
    pub metered: bool,
}

/// 一次世界快照：世界的值转储加定时器出箱。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WorldSnapshot {
    pub world: WorldDump,
    pub timers: Vec<TimerDump>,
}

/// 会话内的一帧快照表。
///
/// 句柄就是表内下标，与快速 VM 的 `Driver::capture_snapshot` 完全一致：
/// 帧内每次捕获得到新句柄，`Equal` 能分辨两次捕获；帧提交时清表，句柄随之失效
/// （存进世界的旧句柄在新帧里取不到内容，`WriteSave` 按 VM 的做法退化成帧末存档）。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshots {
    payloads: Vec<WorldSnapshot>,
}

impl Snapshots {
    /// 记下一份快照并返回新句柄。
    pub fn capture(&mut self, snapshot: WorldSnapshot) -> u64 {
        let handle = self.payloads.len() as u64;
        self.payloads.push(snapshot);
        handle
    }

    pub fn get(&self, handle: u64) -> Option<&WorldSnapshot> {
        self.payloads.get(usize::try_from(handle).ok()?)
    }

    pub fn len(&self) -> usize {
        self.payloads.len()
    }

    pub fn is_empty(&self) -> bool {
        self.payloads.is_empty()
    }

    pub fn clear(&mut self) {
        self.payloads.clear();
    }
}
