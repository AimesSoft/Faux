//! 账本边界扫描驱动：把预算与燃料从 0 扫到恰好够用，分别在入口计量关、开两种模式下
//! 逐帧比对优化形与参考执行器的可观察行为（故障种类、位点、段号、余额、世界、出箱与任务）。
//!
//! 扫描方式：
//! 1. 每种入口计量模式各自从初态出发，逐帧在帧首保存差分检查点。
//! 2. 每帧先用上限余额试跑，核对充足余额下的结果，再求出参考执行器在这一帧刚好不再因
//!    `Abandoned` / `FuelExhausted` 失败的最小预算与最小燃料（含不扣减但检查余量的
//!    `Format`、在非账本故障前发生的计费，以及触及上限的循环）。
//! 3. 对本帧规划 `(budget, fuel)` 测试点：小空间扫完整个二维网格 `[0..=exact_budget] ×
//!    [0..=exact_fuel]` 及两条充足轴；大空间扫完预算轴、燃料轴、比例线、对角线与四角邻域。
//!    每个点都从本帧检查点出发调用 `Differ::advance`，一旦发现故障种类/位点不同、余额或
//!    回滚状态不同、或优化形触发陷阱，立即返回包含模式、帧号与 `(budget, fuel)` 的错误。
//! 4. 若本帧挂起，沿已校验的检查点推进到下一帧继续扫描，使挂起后的帧（含帧首系统）
//!    各自独立扫完自己的账本边界。

use crate::{
    eval::{Differ, Machine, advance_reference},
    ir::Module,
};
use faux_exec::{
    abi::Id,
    ir::{Program, Site},
    model::Fault,
    reference::{self, ExecutionFault, FrameMeter, Status},
};
use std::{collections::BTreeSet, fmt};

/// 入口计量模式：沿袭入口的计费是否计燃料。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum EntryMeter {
    /// 入口计量关：不额外赋予入口归属（入口区域头本身有归属的仍按其静态归属计燃料）。
    Off,
    /// 入口计量开：以有归属的入口进入（入口区域头无归属时沿袭该归属，使沿袭入口的计费也计燃料）。
    On,
}

impl fmt::Display for EntryMeter {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Off => out.write_str("关"),
            Self::On => out.write_str("开"),
        }
    }
}

/// 账本边界扫描的选项。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SweepOptions {
    /// 要扫描的入口计量模式；默认关、开各一遍。
    pub modes: Vec<EntryMeter>,
    /// 入口计量开时赋予无归属入口的归属名。
    pub entry_owner: Id,
    /// 单帧预算上限；`None` 时取 `program.config.budget`。
    pub max_budget: Option<u64>,
    /// 单帧燃料上限；`None` 时取 `program.config.fuel.max(max_budget)`，
    /// 使入口计量开时也能扫到与预算上限匹配的恰好够用点。
    pub max_fuel: Option<u64>,
    /// 最多推进多少帧，防止无限挂起的任务一直运行。
    pub max_frames: usize,
    /// 二维网格点数不超过该值时，扫完 `[0..=exact_budget] × [0..=exact_fuel]` 全部组合；
    /// 超过时改为两条完整轴加比例线、对角线与四角邻域。
    pub full_grid_limit: u64,
}

impl Default for SweepOptions {
    fn default() -> Self {
        Self {
            modes: vec![EntryMeter::Off, EntryMeter::On],
            entry_owner: "$entry_meter".into(),
            max_budget: None,
            max_fuel: None,
            max_frames: 64,
            full_grid_limit: 256,
        }
    }
}

/// 单帧扫描的边界与统计。
#[derive(Clone, Debug, PartialEq)]
pub struct FrameReport {
    /// 帧号（从 0 起算，对应故障里的 `frame`）。
    pub frame: u64,
    /// 本帧刚好不再报 `Abandoned` 的最小预算（触及上限时为预算上限）。
    pub exact_budget: u64,
    /// 本帧刚好不再报 `FuelExhausted` 的最小燃料（触及上限时为燃料上限）。
    pub exact_fuel: u64,
    /// 在上限余额下仍因预算或燃料耗尽而停止。
    pub capped: bool,
    /// 上限余额下本帧的结局。
    pub outcome: Result<Status, ExecutionFault>,
    /// 本帧实际核对过的不同 `(budget, fuel)` 组合数。
    pub cases: usize,
    /// 本帧扫出的 `Abandoned` 位点集合。
    pub abandoned_sites: BTreeSet<Site>,
    /// 本帧扫出的 `FuelExhausted` 位点集合。
    pub fuel_exhausted_sites: BTreeSet<Site>,
}

/// 单种入口计量模式下的扫描报告。
#[derive(Clone, Debug, PartialEq)]
pub struct ModeReport {
    pub mode: EntryMeter,
    pub frames: Vec<FrameReport>,
}

impl ModeReport {
    /// 本模式下共核对的 `(budget, fuel)` 组合数。
    pub fn total_cases(&self) -> usize {
        self.frames.iter().map(|frame| frame.cases).sum()
    }

    /// 本模式下所有帧扫出的 `Abandoned` 位点集合。
    pub fn abandoned_sites(&self) -> BTreeSet<Site> {
        self.frames
            .iter()
            .flat_map(|frame| frame.abandoned_sites.iter().cloned())
            .collect()
    }

    /// 本模式下所有帧扫出的 `FuelExhausted` 位点集合。
    pub fn fuel_exhausted_sites(&self) -> BTreeSet<Site> {
        self.frames
            .iter()
            .flat_map(|frame| frame.fuel_exhausted_sites.iter().cloned())
            .collect()
    }
}

/// 一次完整账本边界扫描的报告。
#[derive(Clone, Debug, PartialEq)]
pub struct SweepReport {
    pub modes: Vec<ModeReport>,
}

impl SweepReport {
    /// 取指定入口计量模式的报告。
    pub fn mode(&self, mode: EntryMeter) -> Option<&ModeReport> {
        self.modes.iter().find(|entry| entry.mode == mode)
    }

    /// 所有模式累计核对的 `(budget, fuel)` 组合数。
    pub fn total_cases(&self) -> usize {
        self.modes.iter().map(ModeReport::total_cases).sum()
    }

    /// 所有模式累计扫出的 `Abandoned` 位点集合。
    pub fn abandoned_sites(&self) -> BTreeSet<Site> {
        self.modes
            .iter()
            .flat_map(ModeReport::abandoned_sites)
            .collect()
    }

    /// 所有模式累计扫出的 `FuelExhausted` 位点集合。
    pub fn fuel_exhausted_sites(&self) -> BTreeSet<Site> {
        self.modes
            .iter()
            .flat_map(ModeReport::fuel_exhausted_sites)
            .collect()
    }
}

/// 账本边界扫描发现的不一致或错误。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SweepError {
    pub mode: EntryMeter,
    pub frame: u64,
    pub budget: u64,
    pub fuel: u64,
    pub reason: String,
}

impl fmt::Display for SweepError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            out,
            "入口计量{}，第 {} 帧（预算 {}，燃料 {}）：{}",
            self.mode, self.frame, self.budget, self.fuel, self.reason
        )
    }
}

impl std::error::Error for SweepError {}

/// 按默认选项执行账本边界扫描（入口计量关、开各一遍）。
pub fn sweep(program: &Program, module: &Module) -> Result<SweepReport, SweepError> {
    sweep_with(program, module, &SweepOptions::default())
}

/// 按给定选项执行账本边界扫描。
pub fn sweep_with(
    program: &Program,
    module: &Module,
    options: &SweepOptions,
) -> Result<SweepReport, SweepError> {
    let mut modes = Vec::with_capacity(options.modes.len());
    for &mode in &options.modes {
        modes.push(sweep_mode(program, module, mode, options)?);
    }
    Ok(SweepReport { modes })
}

/// 规划单帧要核对的 `(budget, fuel)` 组合（去重并按字典序排列）。
pub fn plan_points(
    exact_budget: u64,
    exact_fuel: u64,
    ample_budget: u64,
    ample_fuel: u64,
    full_grid_limit: u64,
) -> Vec<(u64, u64)> {
    let mut points = BTreeSet::new();
    points.insert((ample_budget, ample_fuel));
    for budget in 0..=exact_budget {
        points.insert((budget, ample_fuel));
    }
    for fuel in 0..=exact_fuel {
        points.insert((ample_budget, fuel));
    }
    let grid = u128::from(exact_budget)
        .saturating_add(1)
        .saturating_mul(u128::from(exact_fuel).saturating_add(1));
    if grid <= u128::from(full_grid_limit) || exact_budget == 0 || exact_fuel == 0 {
        for budget in 0..=exact_budget {
            for fuel in 0..=exact_fuel {
                points.insert((budget, fuel));
            }
        }
    } else {
        for budget in 0..=exact_budget.min(3) {
            for fuel in 0..=exact_fuel.min(3) {
                points.insert((budget, fuel));
            }
        }
        for budget in exact_budget.saturating_sub(3)..=exact_budget {
            for fuel in exact_fuel.saturating_sub(3)..=exact_fuel {
                points.insert((budget, fuel));
            }
        }
        for fuel in 0..=exact_fuel {
            if fuel <= exact_budget {
                points.insert((fuel, fuel));
            }
            let budget =
                ((u128::from(fuel) * u128::from(exact_budget)) / u128::from(exact_fuel)) as u64;
            points.insert((budget, fuel));
        }
    }
    points.into_iter().collect()
}

fn sweep_mode(
    program: &Program,
    module: &Module,
    mode: EntryMeter,
    options: &SweepOptions,
) -> Result<ModeReport, SweepError> {
    let max_budget = options.max_budget.unwrap_or(program.config.budget);
    let max_fuel = options
        .max_fuel
        .unwrap_or_else(|| program.config.fuel.max(max_budget));
    let owner = match mode {
        EntryMeter::Off => None,
        EntryMeter::On => Some(options.entry_owner.clone()),
    };
    let mut differ = Differ::new_with_owner(program, module, owner).map_err(|reason| SweepError {
        mode,
        frame: 0,
        budget: max_budget,
        fuel: max_fuel,
        reason,
    })?;
    let mut frames = vec![];
    loop {
        let frame_index = differ.reference.frame;
        if frames.len() >= options.max_frames {
            return Err(SweepError {
                mode,
                frame: frame_index,
                budget: max_budget,
                fuel: max_fuel,
                reason: format!("超过最大帧数上限（{}）仍未结束", options.max_frames),
            });
        }
        let mut next_differ = differ.clone();
        let probe = next_differ
            .advance(max_budget, max_fuel)
            .map_err(|reason| SweepError {
                mode,
                frame: frame_index,
                budget: max_budget,
                fuel: max_fuel,
                reason,
            })?;
        let wrap = |reason| SweepError {
            mode,
            frame: frame_index,
            budget: max_budget,
            fuel: max_fuel,
            reason,
        };
        let (exact_budget, exact_fuel, capped) = match &probe.outcome {
            Ok(Status::Done(_)) | Ok(Status::Suspended) => {
                let used_budget = max_budget - probe.budget;
                let used_fuel = max_fuel - probe.fuel;
                let exact_budget = min_budget_without_abandoned(
                    &differ.machine,
                    &differ.reference,
                    used_budget,
                    max_budget,
                    max_fuel,
                )
                .map_err(wrap)?;
                (exact_budget, used_fuel, false)
            }
            Ok(Status::Failed(_)) => unreachable!("故障应以 Err(ExecutionFault) 返回"),
            Err(fault) if fault.kind == Fault::Abandoned => {
                let exact_fuel = min_fuel_without_exhausted(
                    &differ.machine,
                    &differ.reference,
                    0,
                    max_fuel,
                    max_budget,
                )
                .map_err(wrap)?;
                (max_budget, exact_fuel, true)
            }
            Err(fault) if fault.kind == Fault::FuelExhausted => {
                let exact_budget = min_budget_without_abandoned(
                    &differ.machine,
                    &differ.reference,
                    0,
                    max_budget,
                    max_fuel,
                )
                .map_err(wrap)?;
                (exact_budget, max_fuel, true)
            }
            Err(_) => {
                let exact_budget = min_budget_without_abandoned(
                    &differ.machine,
                    &differ.reference,
                    0,
                    max_budget,
                    max_fuel,
                )
                .map_err(wrap)?;
                let exact_fuel = min_fuel_without_exhausted(
                    &differ.machine,
                    &differ.reference,
                    0,
                    max_fuel,
                    max_budget,
                )
                .map_err(wrap)?;
                (exact_budget, exact_fuel, false)
            }
        };
        let points = plan_points(
            exact_budget,
            exact_fuel,
            max_budget,
            max_fuel,
            options.full_grid_limit,
        );
        let mut abandoned_sites = BTreeSet::new();
        let mut fuel_exhausted_sites = BTreeSet::new();
        for &(budget, fuel) in &points {
            if budget == max_budget && fuel == max_fuel {
                record_fault(
                    &probe.outcome,
                    &mut abandoned_sites,
                    &mut fuel_exhausted_sites,
                );
                continue;
            }
            let mut trial = differ.clone();
            let result = trial.advance(budget, fuel).map_err(|reason| SweepError {
                mode,
                frame: frame_index,
                budget,
                fuel,
                reason,
            })?;
            record_fault(
                &result.outcome,
                &mut abandoned_sites,
                &mut fuel_exhausted_sites,
            );
        }
        let suspended = probe.outcome == Ok(Status::Suspended);
        frames.push(FrameReport {
            frame: frame_index,
            exact_budget,
            exact_fuel,
            capped,
            outcome: probe.outcome,
            cases: points.len(),
            abandoned_sites,
            fuel_exhausted_sites,
        });
        if suspended {
            differ = next_differ;
        } else {
            break;
        }
    }
    Ok(ModeReport { mode, frames })
}

fn record_fault(
    outcome: &Result<Status, ExecutionFault>,
    abandoned_sites: &mut BTreeSet<Site>,
    fuel_exhausted_sites: &mut BTreeSet<Site>,
) {
    if let Err(fault) = outcome {
        match fault.kind {
            Fault::Abandoned => {
                abandoned_sites.insert(fault.site.clone());
            }
            Fault::FuelExhausted => {
                fuel_exhausted_sites.insert(fault.site.clone());
            }
            _ => {}
        }
    }
}

/// 在单调谓词 `fails` 下找 `[lo, hi]` 中第一个不满足 `fails` 的最小值（假设 `fails(hi)` 为假）。
fn min_without(
    lo: u64,
    hi: u64,
    mut fails: impl FnMut(u64) -> Result<bool, String>,
) -> Result<u64, String> {
    if lo >= hi || !fails(lo)? {
        return Ok(lo.min(hi));
    }
    let mut low = lo;
    // 指数步进收紧上界：边界远小于上限时避免对整个区间做二分。
    let mut step = 1u64;
    let mut high = loop {
        let probe = low.saturating_add(step).min(hi);
        if !fails(probe)? {
            break probe;
        }
        low = probe;
        if probe == hi {
            return Ok(hi);
        }
        step = step.saturating_mul(2);
    };
    while low + 1 < high {
        let mid = low + (high - low) / 2;
        if fails(mid)? {
            low = mid;
        } else {
            high = mid;
        }
    }
    Ok(high)
}

fn min_budget_without_abandoned(
    machine: &Machine,
    checkpoint: &reference::State,
    lo: u64,
    hi: u64,
    fuel: u64,
) -> Result<u64, String> {
    min_without(lo, hi, |budget| {
        let mut state = checkpoint.clone();
        let mut meter = FrameMeter { budget, fuel };
        let outcome = advance_reference(&mut state, machine, &mut meter, 0)?;
        Ok(matches!(outcome, Err(fault) if fault.kind == Fault::Abandoned))
    })
}

fn min_fuel_without_exhausted(
    machine: &Machine,
    checkpoint: &reference::State,
    lo: u64,
    hi: u64,
    budget: u64,
) -> Result<u64, String> {
    min_without(lo, hi, |fuel| {
        let mut state = checkpoint.clone();
        let mut meter = FrameMeter { budget, fuel };
        let outcome = advance_reference(&mut state, machine, &mut meter, 0)?;
        Ok(matches!(outcome, Err(fault) if fault.kind == Fault::FuelExhausted))
    })
}
